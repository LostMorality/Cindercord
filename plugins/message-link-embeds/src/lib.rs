use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
};

use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   ui::{
      Decorator,
      Piece,
      Rendered,
      UiError,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   Event,
};

/// Links previewed per message, as in Equicord.
const MAX_LINKS: usize = 5;
const MAX_HOSTS: usize = 2000;
const MAX_LINKED: usize = 2000;
const PREVIEW_CHARS: usize = 300;
const RETRY_MS: u64 = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum ListMode {
   #[choice(value = "blacklist", label = "Blacklist")]
   Blacklist,
   #[choice(value = "whitelist", label = "Whitelist")]
   Whitelist,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "listMode",
      title = "List mode",
      description = "Whether the ID list is a blacklist or a whitelist",
      default = ListMode::Blacklist
   )]
   list_mode: ListMode,
   #[setting(
      key = "idList",
      title = "ID list",
      description = "Server, channel or user IDs to blacklist or whitelist, separated by commas",
      default = ""
   )]
   id_list:   String,
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Preview,
   MessageCreate,
   MessageUpdate,
}

#[derive(sunbird_sdk::FromJson)]
struct Author {
   id:          Option<u64>,
   username:    Option<String>,
   global_name: Option<String>,
}

#[derive(sunbird_sdk::FromJson)]
struct Message {
   id:          Option<u64>,
   author:      Option<Author>,
   #[json(default)]
   content:     String,
   #[json(default)]
   attachments: Vec<Value>,
   #[json(default)]
   embeds:      Vec<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Link {
   /// None for `@me` links.
   guild:   Option<u64>,
   channel: u64,
   message: u64,
}

struct Host {
   author: Option<u64>,
   links:  Vec<Link>,
}

#[derive(Clone)]
struct Preview {
   name: String,
   text: String,
}

enum Linked {
   Pending,
   /// Rate limited or no session yet; asked again after this time.
   RetryAt(u64),
   Missing,
   Found(Preview),
}

#[derive(Default)]
struct State {
   hosts:      HashMap<u64, Host>,
   host_order: VecDeque<u64>,
   /// Hosts already read from the cache or deferred for it.
   asked:      HashSet<u64>,
   linked:     HashMap<u64, Linked>,
   markup:     bool,
}

impl State {
   fn remember_host(&mut self, id: u64, host: Host) {
      if self.hosts.insert(id, host).is_none() {
         self.host_order.push_back(id);
      }
      while self.host_order.len() > MAX_HOSTS {
         if let Some(old) = self.host_order.pop_front() {
            self.hosts.remove(&old);
            self.asked.remove(&old);
         }
      }
   }

   fn needs_fetch(&self, link: &Link, at: u64) -> bool {
      match self.linked.get(&link.message) {
         None => true,
         Some(Linked::RetryAt(when)) => at >= *when,
         Some(_) => false,
      }
   }

   fn hosts_linking(&self, message: u64) -> Vec<u64> {
      self
         .hosts
         .iter()
         .filter(|(_, host)| host.links.iter().any(|link| link.message == message))
         .map(|(id, _)| *id)
         .collect()
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static SUBSCRIPTIONS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
}

fn digits(text: &str) -> Option<u64> {
   if (17..=20).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit()) {
      text.parse().ok()
   } else {
      None
   }
}

/// Message links in `content`, skipping ones wrapped in `<>` as Equicord does.
fn find_links(content: &str) -> Vec<Link> {
   let mut links = Vec::new();
   let mut seen = HashSet::new();
   let mut rest = content;
   let mut offset = 0;
   while let Some(found) = rest.find("discord") {
      let start = offset + found;
      offset = start + "discord".len();
      rest = &content[offset..];
      let Some(scheme) = content[..start].rfind("http") else {
         continue;
      };
      let prefix = &content[scheme..start];
      let host_ok = prefix == "https://"
         || prefix == "http://"
         || ((prefix.starts_with("https://") || prefix.starts_with("http://"))
            && prefix.ends_with('.')
            && prefix
               .trim_start_matches("https://")
               .trim_start_matches("http://")
               .trim_end_matches('.')
               .bytes()
               .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'));
      if !host_ok || content[..scheme].ends_with('<') {
         continue;
      }
      let after = if let Some(tail) = rest.strip_prefix(".com/channels/") {
         tail
      } else if let Some(tail) = rest.strip_prefix("app.com/channels/") {
         tail
      } else {
         continue;
      };
      let mut parts = after.splitn(4, '/');
      let (Some(guild), Some(channel), Some(message)) = (parts.next(), parts.next(), parts.next())
      else {
         continue;
      };
      let message = message
         .split(|ch: char| !ch.is_ascii_digit())
         .next()
         .unwrap_or_default();
      let guild = if guild == "@me" {
         None
      } else {
         match digits(guild) {
            Some(guild) => Some(guild),
            None => continue,
         }
      };
      let (Some(channel), Some(message)) = (digits(channel), digits(message)) else {
         continue;
      };
      if seen.insert(message) {
         links.push(Link {
            guild,
            channel,
            message,
         });
         if links.len() >= MAX_LINKS {
            break;
         }
      }
   }
   links
}

fn listed_ids(list: &str) -> HashSet<u64> {
   list
      .split(',')
      .filter_map(|part| part.trim().parse::<u64>().ok())
      .collect()
}

fn allowed(options: &Options, ids: &HashSet<u64>, link: &Link, author: Option<u64>) -> bool {
   let listed = [link.guild, Some(link.channel), author]
      .into_iter()
      .flatten()
      .any(|id| ids.contains(&id));
   match options.list_mode {
      ListMode::Blacklist => !listed,
      ListMode::Whitelist => listed,
   }
}

fn plural(count: usize, word: &str) -> String {
   if count == 1 {
      format!("1 {word}")
   } else {
      format!("{count} {word}s")
   }
}

fn no_content(attachments: usize, embeds: usize) -> String {
   match (attachments, embeds) {
      (0, 0) => "[no content]".to_owned(),
      (0, embeds) => format!("[no content, {}]", plural(embeds, "embed")),
      (attachments, 0) => format!("[no content, {}]", plural(attachments, "attachment")),
      (attachments, embeds) => format!(
         "[no content, {} and {}]",
         plural(attachments, "attachment"),
         plural(embeds, "embed")
      ),
   }
}

fn escape_markup(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for ch in text.chars() {
      if matches!(ch, '*' | '_' | '`' | '~' | '|' | '\\' | '<' | '>' | '[' | ']' | '#') {
         out.push('\\');
      }
      out.push(ch);
   }
   out
}

fn preview_of(message: &Message) -> Preview {
   let name = message
      .author
      .as_ref()
      .and_then(|author| {
         author
            .global_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .or_else(|| author.username.clone())
      })
      .unwrap_or_else(|| "Unknown user".to_owned());
   Preview {
      name,
      text: preview_text(&message.content, message.attachments.len(), message.embeds.len()),
   }
}

fn preview_text(content: &str, attachments: usize, embeds: usize) -> String {
   let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
   if flat.is_empty() {
      no_content(attachments, embeds)
   } else if flat.chars().count() > PREVIEW_CHARS {
      let cut = flat.chars().take(PREVIEW_CHARS).collect::<String>();
      format!("{}…", cut.trim_end())
   } else {
      flat
   }
}

fn line(link: &Link, preview: &Preview, markup: bool) -> String {
   if markup {
      let place = if link.guild.is_some() {
         format!("<#{}>", link.channel)
      } else {
         "a DM".to_owned()
      };
      format!("↪ **{}** in {place}: {}", escape_markup(&preview.name), preview.text)
   } else {
      format!("↪ {}: {}", preview.name, preview.text)
   }
}

fn redraw(id: Option<u64>) {
   DECORATOR.with_borrow(|decorator| {
      if let Some(decorator) = decorator {
         decorator.invalidate(id);
      }
   });
}

async fn cached_message(id: u64) -> Option<Message> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM messages WHERE k LIKE ? LIMIT 1".to_owned(),
      vec![format!("%:{id:020}")],
   )
   .await
   .map_err(|err| write(Level::Debug, &format!("reading message {id} from the cache: {err}")))
   .ok()?;
   let text = match rows.rows.into_iter().next()?.into_iter().next()? {
      Cell::Text(text) => text,
      Cell::Blob(bytes) => String::from_utf8(bytes).ok()?,
      _ => return None,
   };
   Message::parse(&text)
}

enum Fetched {
   Found(Message),
   Missing,
   Retry,
}

async fn fetch_message(link: &Link) -> Fetched {
   if let Some(message) = cached_message(link.message).await {
      return Fetched::Found(message);
   }
   let path = format!(
      "/channels/{}/messages?limit=1&around={}",
      link.channel, link.message
   );
   let response = match get(path).await {
      Ok(response) => response,
      Err(RequestError::NoSessionYet | RequestError::Network) => return Fetched::Retry,
      Err(err) => {
         write(Level::Warn, &format!("fetching a linked message: {err:?}"));
         return Fetched::Missing;
      },
   };
   match response.status {
      200 => {},
      429 | 500..=599 => return Fetched::Retry,
      _ => return Fetched::Missing,
   }
   let found = Value::parse(&response.body)
      .map(|list| list.items())
      .unwrap_or_default()
      .into_iter()
      .filter_map(Message::from_json)
      .find(|message| message.id == Some(link.message));
   found.map_or(Fetched::Missing, Fetched::Found)
}

async fn load_host(id: u64) {
   let known = STATE.with_borrow(|state| state.hosts.contains_key(&id));
   if known {
      return;
   }
   let host = match cached_message(id).await {
      Some(message) => Host {
         author: message.author.as_ref().and_then(|author| author.id),
         links:  find_links(&message.content),
      },
      None => Host {
         author: None,
         links:  Vec::new(),
      },
   };
   STATE.with_borrow_mut(|state| {
      if !state.hosts.contains_key(&id) {
         state.remember_host(id, host);
      }
   });
}

async fn resolve(id: u64) {
   load_host(id).await;
   let at = now();
   let wanted = STATE.with_borrow_mut(|state| {
      let links = state
         .hosts
         .get(&id)
         .map(|host| host.links.clone())
         .unwrap_or_default();
      let wanted = links
         .into_iter()
         .filter(|link| state.needs_fetch(link, at))
         .collect::<Vec<_>>();
      for link in &wanted {
         state.linked.insert(link.message, Linked::Pending);
      }
      wanted
   });
   if wanted.is_empty() {
      redraw(Some(id));
      return;
   }
   for link in wanted {
      let entry = match fetch_message(&link).await {
         Fetched::Found(message) => Linked::Found(preview_of(&message)),
         Fetched::Missing => Linked::Missing,
         Fetched::Retry => Linked::RetryAt(now() + RETRY_MS),
      };
      let hosts = STATE.with_borrow_mut(|state| {
         if state.linked.len() >= MAX_LINKED {
            state
               .linked
               .retain(|_, linked| matches!(linked, Linked::Pending));
         }
         state.linked.insert(link.message, entry);
         state.hosts_linking(link.message)
      });
      for host in hosts {
         redraw(Some(host));
      }
   }
}

fn note_message(payload: &Payload, created: bool) {
   let Some(id) = payload.id() else {
      return;
   };
   let Some(content) = payload.content() else {
      return;
   };
   let links = find_links(&content);
   let author = payload.author();
   let refresh = STATE.with_borrow_mut(|state| {
      if !created
         && !content.trim().is_empty()
         && let Some(Linked::Found(preview)) = state.linked.get_mut(&id)
      {
         preview.text = preview_text(&content, 0, 0);
      }
      let mut refresh = state.hosts_linking(id);
      let previous_author = state.hosts.get(&id).and_then(|host| host.author);
      state.remember_host(id, Host {
         author: author.or(previous_author),
         links,
      });
      state.asked.insert(id);
      refresh.push(id);
      refresh
   });
   for host in refresh {
      redraw(Some(host));
   }
   defer(Hook::Preview.into(), id);
}

struct MessageLinkEmbeds;

#[sunbird_sdk::plugin(
   settings: Options,
   tags: Hook,
   grants: [gateway, discord_read],
   description: "Shows a preview line under messages that link to another message",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for MessageLinkEmbeds {
   async fn init() -> Result<(), String> {
      let (decorator, markup) =
         match decorate(Hook::Preview.into(), Decoration::MessageContentMarkup.name(), 0) {
            Ok(decorator) => (decorator, true),
            Err(UiError::NotFoundInThisBuild) => (
               decorate(Hook::Preview.into(), Decoration::MessageContent.name(), 0)
                  .map_err(|err| format!("no line under messages: {}", err.name()))?,
               false,
            ),
            Err(err) => return Err(format!("no line under messages: {}", err.name())),
         };
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let subscriptions = vec![
         subscribe(Hook::MessageCreate.into(), Event::MessageCreate.name(), all)
            .map_err(|err| format!("MESSAGE_CREATE: {err:?}"))?,
         subscribe(Hook::MessageUpdate.into(), Event::MessageUpdate.name(), all)
            .map_err(|err| format!("MESSAGE_UPDATE: {err:?}"))?,
      ];
      STATE.with_borrow_mut(|state| state.markup = markup);
      DECORATOR.set(Some(decorator));
      SUBSCRIPTIONS.set(subscriptions);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw(None);
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::MessageCreate => note_message(payload, true),
         Hook::MessageUpdate => note_message(payload, false),
         Hook::Preview => {},
      }
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let at = now();
      let options = Options::load();
      let ids = listed_ids(&options.id_list);
      let (lines, ask) = STATE.with_borrow_mut(|state| {
         let Some(host) = state.hosts.get(&id) else {
            return (Vec::new(), state.asked.insert(id));
         };
         let mut lines = Vec::new();
         let mut ask = false;
         for link in &host.links {
            if !allowed(&options, &ids, link, host.author) {
               continue;
            }
            match state.linked.get(&link.message) {
               Some(Linked::Found(preview)) => lines.push(line(link, preview, state.markup)),
               Some(Linked::Pending | Linked::Missing) => {},
               Some(Linked::RetryAt(when)) => ask |= at >= *when,
               None => ask = true,
            }
         }
         (lines, ask)
      });
      if ask {
         defer(Hook::Preview.into(), id);
      }
      if lines.is_empty() {
         return None;
      }
      let count = lines.len();
      let pieces = lines
         .into_iter()
         .enumerate()
         .map(|(index, text)| Piece {
            text:  if index + 1 < count {
               format!("{text}   ")
            } else {
               text
            },
            color: None,
            icons: Vec::new(),
         })
         .collect();
      Some(Rendered { pieces, tint: None })
   }

   async fn deferred(_tag: Hook, id: u64) {
      resolve(id).await;
   }
}
