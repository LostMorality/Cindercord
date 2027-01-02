mod tree;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
};

use exports::sunbird::plugin::ui_handler::Event as Pressed;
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
   settings::{
      Kind,
      Spec,
      define,
   },
   stores::{
      Cell,
      find_message,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place as Spot,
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
   DecorationPart,
   DecorationParts,
   DecorationsKind,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   Surface,
};

/// Links previewed per message, as in Equicord.
const MAX_LINKS: usize = 5;
const MAX_HOSTS: usize = 2000;
const MAX_LINKED: usize = 2000;
/// How deep a preview shows the links of the message it previews, as in
/// Equicord.
const MAX_DEPTH: usize = 2;
const PLAIN_CHARS: usize = 300;
const RETRY_MS: u64 = 10_000;
const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const CLEAR_CACHE: &str = "clearMessageCache";
const DM: u64 = 1;
const GROUP_DM: u64 = 3;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Automod {
   #[choice(value = "always", label = "Always use automod embeds")]
   Always,
   #[choice(
      value = "prefer",
      label = "Prefer automod embeds, but use rich embeds if some content can't be shown"
   )]
   Prefer,
   #[choice(value = "never", label = "Never use automod embeds")]
   Never,
}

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
      key = "messageBackgroundColor",
      title = "Message Background Color",
      description = "Background color for messages in rich embeds",
      default = false
   )]
   background: bool,
   #[setting(
      key = "automodEmbeds",
      title = "Automod Embeds",
      description = "Use automod embeds instead of rich embeds (smaller but less info)",
      default = Automod::Never
   )]
   automod:    Automod,
   #[setting(
      key = "listMode",
      title = "List Mode",
      description = "Whether to use ID list as blacklist or whitelist",
      default = ListMode::Blacklist
   )]
   list_mode:  ListMode,
   #[setting(
      key = "idList",
      title = "ID List",
      description = "Guild/channel/user IDs to blacklist or whitelist (separate with comma)",
      default = "",
      multiline
   )]
   id_list:    String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hook {
   Preview,
   Second,
   Third,
   Fourth,
   Fifth,
   MessageCreate,
   MessageUpdate,
   Still,
   /// The box of a message's text came on screen.
   Text,
   Draw,
   /// A picture or a file of a preview.
   Open(u32),
}

impl Hook {
   const PLAIN: [Self; 10] = [
      Self::Preview,
      Self::Second,
      Self::Third,
      Self::Fourth,
      Self::Fifth,
      Self::MessageCreate,
      Self::MessageUpdate,
      Self::Still,
      Self::Text,
      Self::Draw,
   ];
}

impl From<Hook> for u32 {
   fn from(hook: Hook) -> Self {
      match hook {
         Hook::Preview => 0,
         Hook::Second => 1,
         Hook::Third => 2,
         Hook::Fourth => 3,
         Hook::Fifth => 4,
         Hook::MessageCreate => 5,
         Hook::MessageUpdate => 6,
         Hook::Still => 7,
         Hook::Text => 8,
         Hook::Draw => 9,
         Hook::Open(at) => 10 + at,
      }
   }
}

impl TryFrom<u32> for Hook {
   type Error = ();

   fn try_from(tag: u32) -> Result<Self, ()> {
      Ok(match tag.checked_sub(10) {
         Some(at) => Self::Open(at),
         None => Self::PLAIN[tag as usize],
      })
   }
}

/// One place under a message for each link, so every preview has its own bar.
const PLACES: [Hook; MAX_LINKS] =
   [Hook::Preview, Hook::Second, Hook::Third, Hook::Fourth, Hook::Fifth];

impl Hook {
   const fn place(self) -> Option<usize> {
      match self {
         Self::Preview => Some(0),
         Self::Second => Some(1),
         Self::Third => Some(2),
         Self::Fourth => Some(3),
         Self::Fifth => Some(4),
         _ => None,
      }
   }
}

#[derive(sunbird_sdk::FromJson)]
struct Author {
   id:          Option<u64>,
   username:    Option<String>,
   global_name: Option<String>,
   avatar:      Option<String>,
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
   #[json(default)]
   components:  Vec<Value>,
   #[json(default)]
   sticker_items: Vec<Value>,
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

#[derive(Clone, Copy)]
enum PlaceKind {
   Server,
   /// The person on the other side, when the cache tells.
   Direct(Option<u64>),
   Group,
}

#[derive(Clone)]
struct Place {
   kind: PlaceKind,
   /// The address of its picture, for one that has any.
   icon: Option<String>,
}

#[derive(Clone)]
struct Picture {
   label: &'static str,
   url:   String,
   /// How wide and high it is, where Discord says.
   sides: Option<(u32, u32)>,
}

#[derive(Clone)]
struct File {
   /// As a link in markup.
   name:  String,
   image: bool,
   title: String,
   url:   String,
   bytes: Option<u64>,
   sides: Option<(u32, u32)>,
}

#[derive(Clone)]
struct Sticker {
   name: String,
   /// Its picture, for one that isn't a vector animation.
   url:  Option<String>,
}

/// A linked message, as its preview shows it.
#[derive(Clone)]
struct Preview {
   place:    Place,
   author:   Option<u64>,
   /// The address of the author's picture.
   avatar:   Option<String>,
   name:     String,
   content:  String,
   files:    Vec<File>,
   embeds:   usize,
   /// Its embeds with text, as markup.
   cards:    Vec<String>,
   images:   Vec<Picture>,
   stickers: Vec<Sticker>,
   /// Its embeds that aren't just a picture's or a GIF's address, as JSON.
   own_embeds: Vec<String>,
   /// Some of it only a rich embed shows.
   rich:     bool,
   links:    Vec<Link>,
}

/// Text of a preview with the round picture in front of it.
struct Part {
   text:  String,
   image: Option<String>,
}

/// A preview as it is drawn, its parts one after the other.
struct Shown {
   parts: Vec<Part>,
   /// Drawn with all of the message, not as an automod embed.
   rich:  bool,
   /// What it was made of, for clients that draw it in a box of its own.
   drawn: Option<tree::Drawn>,
}

impl Shown {
   fn text(&self) -> String {
      self.parts.iter().map(|part| part.text.as_str()).collect()
   }
}

enum Linked {
   Pending,
   /// Rate limited or no session yet; asked again after this time.
   RetryAt(u64),
   Missing,
   Found(Box<Preview>),
}

#[derive(Default)]
struct State {
   hosts:      HashMap<u64, Host>,
   host_order: VecDeque<u64>,
   /// Hosts already read from the cache or deferred for it.
   asked:      HashSet<u64>,
   linked:     HashMap<u64, Linked>,
   markup:     bool,
   /// Whether a preview can have a box of its own around it.
   boxes:      bool,
   /// Messages whose text has a box previews can go after.
   seen:       HashSet<u64>,
   /// The client took no nodes there after all.
   refused:    bool,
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

   /// Whether `message` shows under one with `links`, itself or nested.
   fn reaches(&self, links: &[Link], message: u64, depth: usize) -> bool {
      links.iter().any(|link| {
         link.message == message
            || (depth < MAX_DEPTH
               && matches!(self.linked.get(&link.message), Some(Linked::Found(preview))
                  if self.reaches(&preview.links, message, depth + 1)))
      })
   }

   fn hosts_showing(&self, message: u64) -> Vec<u64> {
      self
         .hosts
         .iter()
         .filter(|(_, host)| self.reaches(&host.links, message, 0))
         .map(|(id, _)| *id)
         .collect()
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static DECORATORS: RefCell<Vec<Decorator>> = const { RefCell::new(Vec::new()) };
   static TEXTS: RefCell<Option<Listener>> = const { RefCell::new(None) };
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
      (0, 0) => String::new(),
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

fn field(value: &Value, path: &[&str]) -> Option<String> {
   let (last, outer) = path.split_last()?;
   let mut at = value.get(outer.first().unwrap_or(last))?;
   if outer.is_empty() {
      return at.text().filter(|text| !text.trim().is_empty());
   }
   for key in &outer[1..] {
      at = at.get(key)?;
   }
   at.get(last)?.text().filter(|text| !text.trim().is_empty())
}

fn is_tenor(url: &str) -> bool {
   url.starts_with("https://tenor.com/") || url.starts_with("https://www.tenor.com/")
}

/// `label` as a link to `url`, or alone where markup can't hold the address.
fn masked(label: &str, url: &str) -> String {
   let label = label.replace(['[', ']', '\n'], " ");
   if url.contains(')') || url.contains(char::is_whitespace) {
      label
   } else {
      format!("[{label}]({url})")
   }
}

/// An embed's text: its author, title, description and fields.
fn card(embed: &Value) -> Option<String> {
   let mut lines = Vec::new();
   if let Some(author) = field(embed, &["author", "name"]) {
      lines.push(escape_markup(&author));
   }
   if let Some(title) = field(embed, &["title"]) {
      lines.push(match field(embed, &["url"]) {
         Some(url) => format!("**{}**", masked(&title, &url)),
         None => format!("**{title}**"),
      });
   }
   lines.extend(field(embed, &["description"]));
   for item in embed.get("fields").map(|list| list.items()).unwrap_or_default() {
      lines.extend(field(&item, &["name"]).map(|name| format!("**{name}**")));
      lines.extend(field(&item, &["value"]));
   }
   lines.extend(
      field(embed, &["footer", "text"]).map(|text| format!("-# {}", text.replace('\n', " "))),
   );
   (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The sides of the picture `value` describes.
fn sides(value: &Value) -> Option<(u32, u32)> {
   let side = |key: &str| {
      value
         .get(key)
         .and_then(|side| side.unsigned())
         .and_then(|side| u32::try_from(side).ok())
         .filter(|side| *side > 0)
   };
   Some((side("width")?, side("height")?))
}

fn sticker_of(value: &Value) -> Option<Sticker> {
   const LOTTIE: u64 = 3;
   const GIF: u64 = 4;
   let id = value.get("id")?.unsigned()?;
   let format = value.get("format_type").and_then(|format| format.unsigned());
   let end = if format == Some(GIF) { "gif" } else { "png" };
   Some(Sticker {
      name: field(value, &["name"])?,
      url:  (format != Some(LOTTIE))
         .then(|| format!("https://media.discordapp.net/stickers/{id}.{end}?size=320")),
   })
}

fn preview_of(message: &Message, place: Place, nick: Option<String>) -> Preview {
   let name = nick
      .or_else(|| {
         let author = message.author.as_ref()?;
         author
            .global_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .or_else(|| author.username.clone())
      })
      .unwrap_or_else(|| "Unknown user".to_owned());
   let mut images = Vec::new();
   let mut files = Vec::new();
   for attachment in &message.attachments {
      let image = field(attachment, &["content_type"])
         .is_some_and(|kind| kind.starts_with("image/"));
      let url = field(attachment, &["url"]).unwrap_or_default();
      let name = field(attachment, &["title"])
         .or_else(|| field(attachment, &["filename"]))
         .unwrap_or_else(|| "attachment".to_owned());
      if image {
         images.push(Picture {
            label: "Image",
            url: field(attachment, &["proxy_url"]).unwrap_or_else(|| url.clone()),
            sides: sides(attachment),
         });
      }
      files.push(File {
         name: masked(&name, &url),
         image,
         title: name,
         url,
         bytes: attachment.get("size").and_then(|size| size.unsigned()),
         sides: sides(attachment),
      });
   }
   let mut cards = Vec::new();
   let mut own_embeds = Vec::new();
   let mut rich = !message.components.is_empty() || files.iter().any(|file| !file.image);
   for embed in &message.embeds {
      let kind = field(embed, &["type"]).unwrap_or_default();
      let url = field(embed, &["url"]);
      own_embeds.push(embed.to_text());
      match kind.as_str() {
         "image" => {
            images.extend(
               field(embed, &["image", "url"])
                  .or_else(|| field(embed, &["thumbnail", "url"]))
                  .or(url)
                  .map(|url| {
                     Picture {
                        label: "Image",
                        url,
                        sides: embed
                           .get("image")
                           .or_else(|| embed.get("thumbnail"))
                           .and_then(|held| sides(&held)),
                     }
                  }),
            );
         },
         "gifv" if url.as_deref().is_some_and(|url| !is_tenor(url)) => {
            images.extend(url.map(|url| {
               Picture {
                  label: "GIF",
                  url,
                  sides: embed.get("thumbnail").and_then(|held| sides(&held)),
               }
            }));
         },
         _ => {
            rich = true;
            cards.extend(card(embed));
         },
      }
   }
   Preview {
      place,
      author: message.author.as_ref().and_then(|author| author.id),
      avatar: message
         .author
         .as_ref()
         .and_then(|author| Some(avatar_url(author.id?, author.avatar.as_deref()))),
      name,
      content: message.content.trim().to_owned(),
      files,
      embeds: message.embeds.len(),
      cards,
      images,
      stickers: message
         .sticker_items
         .iter()
         .filter_map(sticker_of)
         .collect(),
      own_embeds,
      rich,
      links: find_links(&message.content),
   }
}

/// The picture of person `id`, Discord's own for one without any.
fn avatar_url(id: u64, hash: Option<&str>) -> String {
   match hash {
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=80"),
      None => {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (id >> 22) % 6
         )
      },
   }
}

/// Where the linked message is, like "Server - #general".
fn place_label(place: &Place, channel: u64) -> String {
   match place.kind {
      PlaceKind::Server => format!("Server - <#{channel}>"),
      PlaceKind::Direct(Some(user)) => format!("Direct Message - <@{user}>"),
      PlaceKind::Direct(None) => "Direct Message".to_owned(),
      PlaceKind::Group => format!("Group DM - <#{channel}>"),
   }
}

fn author_line(link: &Link, preview: &Preview) -> String {
   let sent = ((link.message >> 22) + DISCORD_EPOCH_MS) / 1000;
   format!("**{}** <t:{sent}:f>", escape_markup(&preview.name))
}

/// The message with all its text, files and embeds, and the previews of its
/// own links.
fn rich_embed(link: &Link, preview: &Preview, nested: Vec<Shown>) -> Shown {
   let mut parts = vec![
      Part {
         text:  format!("-# {}", place_label(&preview.place, link.channel)),
         image: preview.place.icon.clone(),
      },
      Part {
         text:  author_line(link, preview),
         image: preview.avatar.clone(),
      },
   ];
   let mut lines = Vec::new();
   if !preview.content.is_empty() {
      lines.push(preview.content.clone());
   }
   lines.extend(preview.stickers.iter().map(|sticker| escape_markup(&sticker.name)));
   lines.extend(preview.files.iter().map(|file| file.name.clone()));
   lines.extend(preview.cards.iter().cloned());
   if !lines.is_empty() {
      parts.push(Part {
         text:  lines.join("\n"),
         image: None,
      });
   }
   let drawn = tree::Drawn {
      link:    *link,
      preview: preview.clone(),
      automod: false,
      nested:  nested
         .iter()
         .filter_map(|nested| nested.drawn.clone())
         .collect(),
   };
   Shown {
      parts: on_lines(parts, nested),
      rich:  true,
      drawn: Some(drawn),
   }
}

/// `parts`, then those of `nested`, each starting a line of its own.
fn on_lines(parts: Vec<Part>, nested: Vec<Shown>) -> Vec<Part> {
   let mut all = parts;
   let last = all.len().saturating_sub(1);
   for part in all.iter_mut().take(last) {
      part.text.push('\n');
   }
   for shown in nested {
      if let Some(before) = all.last_mut() {
         before.text.push('\n');
      }
      all.extend(shown.parts);
   }
   all
}

/// The message with only its text and pictures.
fn automod_embed(link: &Link, preview: &Preview) -> Shown {
   let mut parts = vec![Part {
      text:  author_line(link, preview),
      image: preview.avatar.clone(),
   }];
   let mut lines = Vec::new();
   let text = if !preview.content.is_empty() || preview.files.len() <= preview.images.len() {
      preview.content.clone()
   } else {
      no_content(preview.files.len(), preview.embeds)
   };
   if !text.is_empty() {
      lines.push(text);
   }
   // A picture whose address is the text itself is there already.
   lines.extend(
      preview
         .images
         .iter()
         .filter(|image| !preview.content.contains(&image.url))
         .map(|image| masked(image.label, &image.url)),
   );
   if !lines.is_empty() {
      parts.push(Part {
         text:  lines.join("\n"),
         image: None,
      });
   }
   parts.push(Part {
      text:  format!("-# {}", place_label(&preview.place, link.channel)),
      image: preview.place.icon.clone(),
   });
   Shown {
      parts: on_lines(parts, Vec::new()),
      rich:  false,
      drawn: Some(tree::Drawn {
         link:    *link,
         preview: preview.clone(),
         automod: true,
         nested:  Vec::new(),
      }),
   }
}

/// One line without markup, for hosts that draw none under messages.
fn plain_line(preview: &Preview) -> String {
   let flat = preview.content.split_whitespace().collect::<Vec<_>>().join(" ");
   let text = if flat.is_empty() {
      no_content(preview.files.len(), preview.embeds)
   } else if flat.chars().count() > PLAIN_CHARS {
      let cut = flat.chars().take(PLAIN_CHARS).collect::<String>();
      format!("{}…", cut.trim_end())
   } else {
      flat
   };
   format!("↪ {}: {text}", preview.name)
}

/// The messages a preview is inside of, and the settings it follows.
struct Walk<'a> {
   options: &'a Options,
   ids:     &'a HashSet<u64>,
   at:      u64,
   /// Linked messages to ask for before everything can show.
   wanted:  Vec<Link>,
}

impl Walk<'_> {
   /// The previews of `links` in message `id` by `author`, itself inside the
   /// previews of the messages `inside`.
   fn previews(
      &mut self,
      state: &State,
      id: u64,
      author: Option<u64>,
      links: &[Link],
      inside: &[u64],
   ) -> Vec<Shown> {
      let mut out = Vec::new();
      if inside.len() > MAX_DEPTH {
         return out;
      }
      for link in links {
         if inside.contains(&link.message) || !allowed(self.options, self.ids, link, author) {
            continue;
         }
         let Some(Linked::Found(preview)) = state.linked.get(&link.message) else {
            if state.needs_fetch(link, self.at) {
               self.wanted.push(*link);
            }
            continue;
         };
         let automod = match self.options.automod {
            Automod::Always => true,
            Automod::Prefer => !preview.rich,
            Automod::Never => false,
         };
         out.push(if !state.markup {
            Shown {
               parts: vec![Part {
                  text:  plain_line(preview),
                  image: None,
               }],
               rich:  false,
               drawn: None,
            }
         } else if automod {
            automod_embed(link, preview)
         } else {
            let mut around = inside.to_vec();
            around.push(id);
            let nested =
               self.previews(state, link.message, preview.author, &preview.links, &around);
            rich_embed(link, preview, nested)
         });
      }
      out
   }
}

/// The previews under message `id`, and the linked messages still to ask for.
fn previews(state: &State, id: u64) -> (Vec<Shown>, Vec<Link>) {
   let Some(host) = state.hosts.get(&id) else {
      return (Vec::new(), Vec::new());
   };
   if host.links.is_empty() {
      return (Vec::new(), Vec::new());
   }
   let options = Options::load();
   let ids = listed_ids(&options.id_list);
   let mut walk = Walk {
      options: &options,
      ids:     &ids,
      at:      now(),
      wanted:  Vec::new(),
   };
   let out = walk.previews(state, id, host.author, &host.links, &[]);
   (out, walk.wanted)
}

/// Draws the previews under message `id` after its text, or has them drawn as
/// pieces from now on where the client doesn't.
fn draw_tree(id: u64) {
   let drawn = STATE.with_borrow(|state| {
      let (shown, _) = previews(state, id);
      shown
         .into_iter()
         .take(MAX_LINKS)
         .filter_map(|shown| shown.drawn)
         .collect::<Vec<_>>()
   });
   let shown = tree::show(id, &drawn, Options::load().background, |old| {
      STATE.with_borrow_mut(|state| state.seen.remove(&old));
      redraw(Some(old));
   });
   if let Err(err) = shown {
      write(Level::Warn, &format!("previews are drawn as text: {err:?}"));
      STATE.with_borrow_mut(|state| state.refused = true);
      redraw(None);
   }
}

fn redraw(id: Option<u64>) {
   DECORATORS.with_borrow(|decorators| {
      for decorator in decorators {
         decorator.invalidate(id);
      }
   });
}

/// Message `id` as Discord drew it last or its cache holds it.
async fn cached_message(id: u64) -> Option<Message> {
   find_message(id)
      .await
      .and_then(|message| Message::from_json(message.json()))
}

/// The first row `query` finds, each cell as text.
async fn row(query: &str, key: String) -> Option<Vec<String>> {
   let found = sql(query.to_owned(), vec![key])
      .await
      .map_err(|err| write(Level::Debug, &format!("reading the cache: {err}")))
      .ok()?;
   Some(
      found
         .rows
         .into_iter()
         .next()?
         .into_iter()
         .map(|cell| {
            match cell {
               Cell::Text(text) => text,
               Cell::Blob(bytes) => String::from_utf8(bytes).unwrap_or_default(),
               _ => String::new(),
            }
         })
         .collect(),
   )
}

/// Where channel `id` of `guild` is. None for one Discord doesn't know, whose
/// links get no preview.
async fn place_of(id: u64, guild: Option<u64>) -> Option<Place> {
   let cells = row(
      "SELECT CAST(v AS TEXT) FROM channels WHERE k LIKE ? LIMIT 1",
      format!("%:{id:020}"),
   )
   .await?;
   let channel = Value::parse(cells.first()?)?;
   Some(match channel.get("type").and_then(|kind| kind.unsigned()) {
      Some(DM) => {
         let first = |key: &str| channel.get(key)?.items().into_iter().next();
         let person = first("recipient_ids")
            .and_then(|id| id.unsigned())
            .or_else(|| first("recipients")?.get("id")?.unsigned());
         let icon = match person {
            Some(person) => {
               let hash = value_of("SELECT json_extract(CAST(v AS TEXT), '$.avatar') FROM users WHERE k = ? LIMIT 1", person).await;
               Some(avatar_url(person, hash.as_deref()))
            },
            None => None,
         };
         Place {
            kind: PlaceKind::Direct(person),
            icon,
         }
      },
      Some(GROUP_DM) => {
         Place {
            kind: PlaceKind::Group,
            icon: field(&channel, &["icon"])
               .map(|hash| format!("https://cdn.discordapp.com/channel-icons/{id}/{hash}.webp?size=80")),
         }
      },
      _ => {
         Place {
            kind: PlaceKind::Server,
            icon: match guild {
               Some(guild) => {
                  value_of(
                     "SELECT coalesce(json_extract(CAST(v AS TEXT), '$.properties.icon'), \
                      json_extract(CAST(v AS TEXT), '$.icon')) FROM guilds WHERE k = ? LIMIT 1",
                     guild,
                  )
                  .await
                  .map(|hash| {
                     format!("https://cdn.discordapp.com/icons/{guild}/{hash}.webp?size=80")
                  })
               },
               None => None,
            },
         }
      },
   })
}

/// The text `query` finds in the row of `id`, `None` for an empty one.
async fn value_of(query: &str, id: u64) -> Option<String> {
   row(query, format!("{id:020}"))
      .await?
      .into_iter()
      .next()
      .filter(|text| !text.is_empty())
}

/// The author's nickname in the link's server.
async fn nick_of(link: &Link, message: &Message) -> Option<String> {
   let guild = link.guild?;
   let author = message.author.as_ref()?.id?;
   row(
      "SELECT json_extract(CAST(v AS TEXT), '$.nick') FROM members WHERE k = ? LIMIT 1",
      format!("{guild:020}:{author:020}"),
   )
   .await?
   .into_iter()
   .next()
   .filter(|nick| !nick.trim().is_empty())
}

enum Fetched {
   Found(Box<Preview>),
   Missing,
   Retry,
}

async fn fetch_message(link: &Link) -> Fetched {
   let Some(place) = place_of(link.channel, link.guild).await else {
      return Fetched::Retry;
   };
   if let Some(message) = cached_message(link.message).await {
      let nick = nick_of(link, &message).await;
      return Fetched::Found(Box::new(preview_of(&message, place, nick)));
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
   let Some(message) = found else {
      return Fetched::Missing;
   };
   let nick = nick_of(link, &message).await;
   Fetched::Found(Box::new(preview_of(&message, place, nick)))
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
   let wanted = STATE.with_borrow_mut(|state| {
      let (_, mut wanted) = previews(state, id);
      // A message linked both here and inside a preview is asked for once.
      wanted.retain(|link| {
         !matches!(
            state.linked.insert(link.message, Linked::Pending),
            Some(Linked::Pending)
         )
      });
      wanted
   });
   if wanted.is_empty() {
      redraw(Some(id));
      return;
   }
   for link in wanted {
      let entry = match fetch_message(&link).await {
         Fetched::Found(preview) => Linked::Found(preview),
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
         state.hosts_showing(link.message)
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
   let edited = (!created)
      .then(|| payload.message())
      .flatten()
      .and_then(|message| Message::from_json(message.json()))
      .filter(|message| message.author.is_some());
   let refresh = STATE.with_borrow_mut(|state| {
      if !created && let Some(Linked::Found(preview)) = state.linked.get_mut(&id) {
         if let Some(message) = &edited {
            let name = preview.name.clone();
            **preview = preview_of(message, preview.place.clone(), Some(name));
         } else if !content.trim().is_empty() {
            preview.content = content.trim().to_owned();
            preview.links = links.clone();
         }
      }
      let mut refresh = state.hosts_showing(id);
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
   grants: [gateway, discord_read, surfaces],
   description: "Adds a preview to messages that link another message",
   version: "1.2.0",
   min_sunbird: "2027.01.02.0130",
   author: "sunnie, V, RyanCaoDev",
)]
impl Plugin for MessageLinkEmbeds {
   async fn init() -> Result<(), String> {
      let mut specs = Options::specs().to_vec();
      specs.push(Spec {
         key:         CLEAR_CACHE.to_owned(),
         title:       "Clear the linked message cache".to_owned(),
         description: None,
         kind:        Kind::Button(None),
      });
      define(&specs);
      let place = |decoration: Decoration| {
         PLACES
            .into_iter()
            .zip(0..)
            .map(|(hook, order)| decorate(hook.into(), decoration.name(), order))
            .collect::<Result<Vec<_>, _>>()
      };
      let (decorators, markup) = match place(Decoration::MessageContentMarkup) {
         Ok(decorators) => (decorators, true),
         Err(UiError::NotFoundInThisBuild) => (
            place(Decoration::MessageContent)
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
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      if markup && parts.has(DecorationPart::Boxes) {
         let texts = listen(
            Hook::Text.into(),
            Surface::Decorations.name(),
            DecorationsKind::Box.name(),
            r#"{"on":"message-content-*"}"#,
         );
         match texts {
            Ok(texts) => TEXTS.set(Some(texts)),
            Err(err) => {
               write(
                  Level::Info,
                  &format!("previews are drawn as text: {}", err.name()),
               );
            },
         }
      }
      STATE.with_borrow_mut(|state| {
         state.markup = markup;
         state.boxes = parts.has(DecorationPart::ContentPieces);
      });
      DECORATORS.set(decorators);
      SUBSCRIPTIONS.set(subscriptions);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw(None);
   }

   async fn setting_pressed(key: String) {
      if key == CLEAR_CACHE {
         STATE.with_borrow_mut(|state| state.linked.clear());
         redraw(None);
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::MessageCreate => note_message(payload, true),
         Hook::MessageUpdate => note_message(payload, false),
         _ => {},
      }
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      let place = tag.place()?;
      let in_tree = STATE.with_borrow(|state| {
         !state.refused && state.seen.contains(&id) && state.hosts.contains_key(&id)
      });
      if in_tree && place == 0 {
         defer(Hook::Draw.into(), id);
      }
      let (shown, ask) = STATE.with_borrow_mut(|state| {
         if !state.hosts.contains_key(&id) {
            return (None, place == 0 && state.asked.insert(id));
         }
         let (previews, wanted) = previews(state, id);
         (previews.into_iter().nth(place), place == 0 && !wanted.is_empty())
      });
      if ask {
         defer(Hook::Preview.into(), id);
      }
      if in_tree {
         return None;
      }
      let shown = shown?;
      let markup = STATE.with_borrow(|state| state.markup);
      // A rich embed's message gets the darker color of its own on request.
      let (fill, edge) = if shown.rich && Options::load().background {
         ("background-base-lower", "border-subtle")
      } else {
         ("background-surface-high", "background-base-lower")
      };
      let images = shown
         .parts
         .iter()
         .map(|part| part.image.as_deref().into_iter().collect::<Vec<_>>())
         .collect::<Vec<_>>();
      let details = images
         .iter()
         .map(|images| {
            PieceDetail {
               images,
               ..PieceDetail::default()
            }
         })
         .collect::<Vec<_>>();
      // Phones and older hosts draw no box, so there a quote's bar stands for it.
      let boxed = || {
         let detail = Detail {
            pieces: &details,
            background: Some(fill),
            border: Some(edge),
            ..Detail::default()
         };
         STATE.with_borrow(|state| state.boxes)
            && call(
               Surface::Decorations.name(),
               DecorationsOp::Detail.name(),
               &detail.json(),
            )
            .is_ok()
      };
      let piece = |text: String| {
         Piece {
            text,
            color: None,
            icons: Vec::new(),
         }
      };
      let pieces = if markup && boxed() {
         shown
            .parts
            .into_iter()
            .map(|part| piece(part.text))
            .collect()
      } else if markup {
         vec![piece(format!(">>> {}", shown.text()))]
      } else {
         vec![piece(shown.text())]
      };
      Some(Rendered { pieces, tint: None })
   }

   async fn deferred(tag: Hook, id: u64) {
      if tag == Hook::Draw {
         draw_tree(id);
      } else {
         resolve(id).await;
      }
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let ids = Value::parse(&payload)
         .and_then(|said| said.get("ids"))
         .map(|ids| ids.items().iter().filter_map(Value::unsigned).collect::<Vec<_>>())
         .unwrap_or_default();
      for id in ids {
         let new = STATE.with_borrow_mut(|state| {
            state.seen.insert(id)
               && state
                  .hosts
                  .get(&id)
                  .is_some_and(|host| !host.links.is_empty())
         });
         if new {
            redraw(Some(id));
         }
      }
   }

   async fn ui_event(tag: Hook, event: Pressed, _spot: Spot) {
      if let (Hook::Open(at), Pressed::Press) = (tag, event) {
         tree::pressed(at);
      }
   }
}
