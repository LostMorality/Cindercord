//! Puts your favorite emojis first in the message box's `:` autocomplete, and
//! adds emoji aliases: short names of your own that find an emoji there.
//!
//! Favorites come from Discord's synced frecency settings (the same list the
//! emoji picker's star edits), read once at start and again whenever another
//! client changes them. Custom emojis are matched by name through the cached
//! servers' emoji lists.

use std::{
   cell::RefCell,
   collections::BTreeSet,
};

use exports::sunbird::plugin::messages_handler;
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
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   stores::{
      self,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Place,
   ui::{
      Completion,
      Completions,
      add_completions,
   },
};
use sunbird_sdk::{
   ComposerKind,
   Event,
   Surface,
};

const AUTOCOMPLETE_TAG: u32 = 0;
const GATEWAY_TAG: u32 = 1;
const FETCH_TAG: u32 = 2;
/// How long to wait for Discord's session when the plugin starts before it.
const SESSION_WAIT_MS: u32 = 2_000;
const SESSION_TRIES: u32 = 90;

/// `FrecencyUserSettings`, settings type 2.
const FRECENCY: u64 = 2;
/// `FrecencyUserSettings.favorite_emojis` and its `emojis` list.
const FAVORITE_EMOJIS_FIELD: u64 = 5;
const EMOJIS_FIELD: u64 = 1;
/// The most alias rows the host takes from one plugin.
const MAX_ALIASES: usize = 1024;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "aliases",
      title = "Emoji aliases",
      description = "One per line as alias = emoji, like lol = :joy: or gg = <:name:id>. Typing :alias offers the emoji, listed first",
      default = "",
      multiline
   )]
   aliases: String,
}

#[derive(Default)]
struct State {
   /// The favorites as Discord saves them: custom emoji ids and emoji names.
   saved:     Vec<String>,
   /// Favorite custom emojis' names, lowercased, as autocomplete rows show them.
   favorites: BTreeSet<String>,
   /// Favorite emojis (not custom ones) by name, lowercased.
   unicode:   BTreeSet<String>,
   /// Each alias, lowercased, with its emoji, in the order written.
   aliases:   Vec<(String, String)>,
   _rows:     Option<Completions>,
   _send:     Option<SendHook>,
   _listener: Option<Listener>,
   _gateway:  Vec<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn base64(text: &str) -> Option<Vec<u8>> {
   let mut out = Vec::with_capacity(text.len() * 3 / 4);
   let (mut bits, mut count) = (0u32, 0u32);
   for byte in text.bytes() {
      let value = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'+' | b'-' => 62,
         b'/' | b'_' => 63,
         b'=' | b'\n' | b'\r' => continue,
         _ => return None,
      };
      bits = (bits << 6) | u32::from(value);
      count += 6;
      if count >= 8 {
         count -= 8;
         out.push((bits >> count) as u8);
         bits &= (1 << count) - 1;
      }
   }
   Some(out)
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
   let mut value = 0u64;
   for shift in (0..64).step_by(7) {
      let byte = *bytes.get(*at)?;
      *at += 1;
      value |= u64::from(byte & 0x7f) << shift;
      if byte & 0x80 == 0 {
         return Some(value);
      }
   }
   None
}

/// The length-delimited values of field `wanted` in the protobuf `bytes`, or
/// `None` when it doesn't parse.
fn fields(bytes: &[u8], wanted: u64) -> Option<Vec<&[u8]>> {
   let mut found = Vec::new();
   let mut at = 0;
   while at < bytes.len() {
      let key = varint(bytes, &mut at)?;
      let (field, wire) = (key >> 3, key & 7);
      match wire {
         0 => {
            varint(bytes, &mut at)?;
         },
         1 => at = at.checked_add(8)?,
         2 => {
            let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
            let end = at.checked_add(len)?;
            let value = bytes.get(at..end)?;
            if field == wanted {
               found.push(value);
            }
            at = end;
         },
         5 => at = at.checked_add(4)?,
         _ => return None,
      }
   }
   (at == bytes.len()).then_some(found)
}

/// The favorites in a base64 frecency settings proto: `None` when it doesn't
/// parse, an empty inner `None` when it has no favorites field.
fn favorites_in(proto: &str) -> Option<Option<Vec<String>>> {
   let bytes = base64(proto)?;
   let Some(favorites) = fields(&bytes, FAVORITE_EMOJIS_FIELD)?.pop() else {
      return Some(None);
   };
   let names = fields(favorites, EMOJIS_FIELD)?
      .into_iter()
      .filter_map(|name| String::from_utf8(name.to_vec()).ok())
      .collect();
   Some(Some(names))
}

/// An autocomplete row's label as a bare lowercase emoji name: no colons and
/// no `~2` Discord adds to tell same-named emojis apart.
fn bare(label: &str) -> String {
   let name = label.trim().trim_matches(':');
   let name = match name.rsplit_once('~') {
      Some((name, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => name,
      _ => name,
   };
   name.to_lowercase()
}

/// `alias = emoji` lines, each alias one word.
fn parse_aliases(text: &str) -> Vec<(String, String)> {
   let mut seen = BTreeSet::new();
   text
      .lines()
      .filter_map(|line| {
         let (alias, emoji) = line.split_once('=')?;
         let alias = alias.trim().trim_matches(':').to_lowercase();
         let emoji = emoji.trim();
         let word = !alias.is_empty()
            && alias.len() <= 64
            && alias.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
         (word && !emoji.is_empty() && emoji.len() <= 256 && seen.insert(alias.clone()))
            .then(|| (alias, emoji.to_owned()))
      })
      .take(MAX_ALIASES)
      .collect()
}

fn apply_aliases(options: &Options) {
   let aliases = parse_aliases(&options.aliases);
   let rows = aliases
      .iter()
      .map(|(alias, emoji)| {
         Completion {
            name:   alias.clone(),
            insert: emoji.clone(),
         }
      })
      .collect::<Vec<_>>();
   let rows = if rows.is_empty() {
      None
   } else {
      match add_completions(&rows) {
         Ok(rows) => Some(rows),
         Err(err) => {
            write(Level::Warn, &format!("alias rows: {}", err.name()));
            None
         },
      }
   };
   STATE.with_borrow_mut(|state| {
      state._rows = None;
      state._rows = rows;
      state.aliases = aliases;
   });
}

/// Turns the saved favorites into the names autocomplete rows show: emoji
/// names as they are, custom emoji ids through the cached servers.
async fn resolve() {
   let saved = STATE.with_borrow(|state| state.saved.clone());
   let ids: BTreeSet<u64> = saved.iter().filter_map(|entry| entry.parse().ok()).collect();
   let unicode: BTreeSet<String> = saved
      .iter()
      .filter(|entry| entry.parse::<u64>().is_err())
      .map(|entry| bare(entry))
      .collect();
   let mut names = BTreeSet::new();
   if !ids.is_empty() {
      let query = "SELECT json_extract(e.value, '$.id'), json_extract(e.value, '$.name') \
                   FROM guilds, json_each(json_extract(CAST(guilds.v AS TEXT), '$.emojis')) AS e";
      match sql(query.to_owned(), Vec::new()).await {
         Ok(rows) => {
            for row in rows.rows {
               let mut cells = row.into_iter();
               let id = match cells.next() {
                  Some(stores::Cell::Integer(id)) => u64::try_from(id).ok(),
                  Some(stores::Cell::Text(id)) => id.parse().ok(),
                  _ => None,
               };
               if let (Some(id), Some(stores::Cell::Text(name))) = (id, cells.next())
                  && ids.contains(&id)
               {
                  names.insert(name.to_lowercase());
               }
            }
         },
         Err(err) => write(Level::Warn, &format!("reading server emojis: {err}")),
      }
   }
   STATE.with_borrow_mut(|state| {
      state.favorites = names;
      state.unicode = unicode;
   });
}

/// Reads the favorites from Discord's saved frecency settings. False when
/// Discord has no session to ask with yet.
async fn fetch() -> bool {
   let response = match get(format!("/users/@me/settings-proto/{FRECENCY}")).await {
      Ok(response) if (200..300).contains(&response.status) => response,
      Ok(response) => {
         write(Level::Warn, &format!("reading favorites: HTTP {}", response.status));
         return true;
      },
      Err(RequestError::NoSessionYet) => return false,
      Err(err) => {
         write(Level::Warn, &format!("reading favorites: {err:?}"));
         return true;
      },
   };
   let Some(proto) = Value::parse(&response.body).and_then(|body| body.get("settings")?.text()) else {
      return true;
   };
   match favorites_in(&proto) {
      Some(found) => STATE.with_borrow_mut(|state| state.saved = found.unwrap_or_default()),
      None => write(Level::Warn, "reading favorites: the settings did not parse"),
   }
   resolve().await;
   true
}

/// Fetches once Discord has signed in, when the plugin starts before that.
async fn fetch_when_ready() {
   for _ in 0..SESSION_TRIES {
      if fetch().await {
         return;
      }
      sleep(SESSION_WAIT_MS).await;
   }
   write(Level::Warn, "reading favorites: no session to read them with");
}

/// Discord's emoji names (and so aliases): letters, digits and `_`, 2 to 32.
fn emoji_name(name: &str) -> bool {
   (2..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `text` with each `:alias:`, and each custom emoji Discord picked for an
/// alias's name, swapped for the alias's emoji.
fn with_aliases(text: &str, aliases: &[(String, String)]) -> String {
   let target = |name: &str| {
      let name = name.to_lowercase();
      aliases
         .iter()
         .find(|(alias, _)| *alias == name)
         .map(|(_, emoji)| emoji.as_str())
   };
   let mut out = String::with_capacity(text.len());
   let mut rest = text;
   while let Some(at) = rest.find([':', '<']) {
      out.push_str(&rest[..at]);
      let tail = &rest[at..];
      let custom = tail
         .strip_prefix("<a:")
         .or_else(|| tail.strip_prefix("<:"))
         .and_then(|inner| {
            let (name, after) = inner.split_once(':')?;
            let (id, _) = after.split_once('>')?;
            (emoji_name(name) && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
               .then(|| (name, tail.len() - after.len() + id.len() + 1))
         });
      if let Some((name, len)) = custom {
         match target(name) {
            Some(emoji) if !emoji.eq_ignore_ascii_case(&tail[..len]) => out.push_str(emoji),
            _ => out.push_str(&tail[..len]),
         }
         rest = &tail[len..];
         continue;
      }
      if let Some(inner) = tail.strip_prefix(':')
         && let Some((name, _)) = inner.split_once(':')
         && emoji_name(name)
      {
         out.push_str(target(name).unwrap_or(&tail[..name.len() + 2]));
         rest = &inner[name.len() + 1..];
         continue;
      }
      let step = tail.chars().next().map_or(1, char::len_utf8);
      out.push_str(&tail[..step]);
      rest = &tail[step..];
   }
   out.push_str(rest);
   out
}

/// The order of `items` with aliases matching `query` and favorites first,
/// as ids, when it differs from the order given.
fn sorted(query: &str, items: &[Value]) -> Option<Vec<String>> {
   STATE.with_borrow(|state| {
      let mut buckets: [Vec<String>; 3] = Default::default();
      for item in items {
         let id = match item.get("id")? {
            id if id.text().is_some() => id.text()?,
            id => id.unsigned()?.to_string(),
         };
         let label = item.get("name").and_then(|name| name.text()).unwrap_or_default();
         let name = bare(&label);
         // Discord marks same-named custom emojis `~1`, `~2`; an emoji keeps its bare name.
         let plain = label.trim().trim_matches(':').to_lowercase() == name;
         let alias = state
            .aliases
            .iter()
            .find(|(alias, _)| alias.starts_with(query) && *alias == name);
         let favorite = state.favorites.contains(&name) || plain && state.unicode.contains(&name);
         let bucket = match alias {
            Some((alias, _)) if alias == query => 0,
            Some(_) => 1,
            None if favorite => 0,
            None => 2,
         };
         buckets[bucket].push(id);
      }
      let moved = buckets[0].len() + buckets[1].len();
      let order: Vec<String> = buckets.into_iter().flatten().collect();
      let unchanged = moved == 0
         || order.iter().zip(items).all(|(id, item)| {
            item.get("id").is_some_and(|given| given.text().as_deref() == Some(id.as_str()) || given.unsigned().map(|n| n.to_string()).as_deref() == Some(id.as_str()))
         });
      (!unchanged).then_some(order)
   })
}

struct FavoriteEmojiFirst;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [surfaces, discord_read, gateway, messages],
   description: "Puts your favorite emojis first in emoji autocomplete, and adds emoji aliases (Desktop)",
   version: "1.0.1",
   author: "Cindercord",
)]
impl Plugin for FavoriteEmojiFirst {
   async fn init() -> Result<(), String> {
      let listener = listen(
         AUTOCOMPLETE_TAG,
         Surface::Composer.name(),
         ComposerKind::Autocomplete.name(),
         "null",
      )
      .map_err(|err| format!("{}: needs the composer surface", err.name()))?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [Event::Ready, Event::UserSettingsProtoUpdate, Event::GuildEmojisUpdate]
         .into_iter()
         .filter_map(|event| subscribe(GATEWAY_TAG, event.name(), all).ok())
         .collect();
      STATE.with_borrow_mut(|state| {
         state._listener = Some(listener);
         state._gateway = hooks;
         state._send = Some(hook_send(0));
      });
      apply_aliases(&Options::load());
      defer(FETCH_TAG, 0);
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == FETCH_TAG {
         fetch_when_ready().await;
      }
   }

   fn send(_tag: u32, text: String, _place: Place) -> messages_handler::Verdict {
      let replaced = STATE.with_borrow(|state| {
         (!state.aliases.is_empty() && text.contains(':')).then(|| {
            // Text inside backticks is code, so it keeps its `:alias:` as typed.
            text
               .split('`')
               .enumerate()
               .map(|(at, part)| {
                  if at % 2 == 0 {
                     with_aliases(part, &state.aliases)
                  } else {
                     part.to_owned()
                  }
               })
               .collect::<Vec<_>>()
               .join("`")
         })
      });
      match replaced {
         Some(replaced) if replaced != text => messages_handler::Verdict::Replace(replaced),
         _ => messages_handler::Verdict::Keep,
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      apply_aliases(&options);
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let json = payload.json();
      match payload.event().as_str() {
         "READY" => {
            fetch().await;
         },
         "USER_SETTINGS_PROTO_UPDATE" => {
            let Some(settings) = json.get("settings") else {
               return;
            };
            if settings.get("type").and_then(|kind| kind.unsigned()) != Some(FRECENCY) {
               return;
            }
            let Some(proto) = settings.get("proto").and_then(|proto| proto.text()) else {
               return;
            };
            // A partial update without the favorites field leaves them as they were.
            if let Some(Some(found)) = favorites_in(&proto) {
               STATE.with_borrow_mut(|state| state.saved = found);
               resolve().await;
            }
         },
         "GUILD_EMOJIS_UPDATE" => resolve().await,
         _ => {},
      }
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let request = Value::parse(&payload)?;
      if request.get("prefix")?.text()? != ":" {
         return None;
      }
      let query = bare(&request.get("query")?.text()?);
      if query.is_empty() {
         return None;
      }
      let items = request.get("items")?.items();
      let order = sorted(&query, &items)?;
      let ids = order.iter().map(|id| format!("{{\"id\":{}}}", id.to_json())).collect::<Vec<_>>();
      Some(format!("{{\"items\":[{}]}}", ids.join(",")))
   }
}
