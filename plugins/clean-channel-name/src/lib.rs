use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   rewrite_handler::Verdict,
};
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern as PathPattern,
      Request,
      Response,
      Route,
   },
   discord_write::{
      intercept_requests,
      intercept_responses,
   },
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   rewrite::{
      enqueue,
      intercept,
   },
   settings::{
      self,
      Value as SettingValue,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuSide,
      MenuTarget,
      add_menu_action,
   },
};
use sunbird_sdk::{
   Event,
   MenuRow,
   MenusKind,
   SettingsPagesKind,
   Surface,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "ignoredChannels",
      title = "Ignored Channels",
      description = "Comma separated list of channel IDs to leave untouched.",
      default = ""
   )]
   ignored_channels: String,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Gateway,
   Request,
   Response,
   Keep,
   Checked,
   Editing,
   MenuRows,
   MenuPressed,
   MenuTyped,
}

/// Channels an older version kept from its channel menu, as a JSON array of
/// id strings. They move into the setting, where Equicord's menu puts them.
const KEPT: &str = "kept";
/// The channel menu's row.
const KEEP_LABEL: &str = "Keep Original Name";
const IGNORED_KEY: &str = "ignoredChannels";
/// The real names of the channels the plugin cleans, as a JSON object of id
/// to name. Discord caches channels as the plugin handed them, cleaned, so a
/// plugin turned on again after READY learns their real names here.
const ORIGINALS: &str = "originals";

/// Events that must be hooked for the plugin to do its job.
const REQUIRED: [&str; 4] = [
   Event::Ready.name(),
   Event::GuildCreate.name(),
   Event::ChannelCreate.name(),
   Event::ChannelUpdate.name(),
];

/// Thread events, hooked where the running build has them.
const OPTIONAL: [&str; 3] = ["THREAD_CREATE", "THREAD_UPDATE", "THREAD_LIST_SYNC"];

const SMALL_CAPS: [(char, char); 25] = [
   ('ᴀ', 'a'),
   ('ʙ', 'b'),
   ('ᴄ', 'c'),
   ('ᴅ', 'd'),
   ('ᴇ', 'e'),
   ('ꜰ', 'f'),
   ('ɢ', 'g'),
   ('ʜ', 'h'),
   ('ɪ', 'i'),
   ('ᴊ', 'j'),
   ('ᴋ', 'k'),
   ('ʟ', 'l'),
   ('ᴍ', 'm'),
   ('ɴ', 'n'),
   ('ᴏ', 'o'),
   ('ᴘ', 'p'),
   ('ǫ', 'q'),
   ('ʀ', 'r'),
   ('ꜱ', 's'),
   ('ᴛ', 't'),
   ('ᴜ', 'u'),
   ('ᴠ', 'v'),
   ('ᴡ', 'w'),
   ('ʏ', 'y'),
   ('ᴢ', 'z'),
];

const LETTERLIKE: [(char, char); 31] = [
   ('ℂ', 'C'),
   ('ℊ', 'g'),
   ('ℋ', 'H'),
   ('ℌ', 'H'),
   ('ℍ', 'H'),
   ('ℎ', 'h'),
   ('ℐ', 'I'),
   ('ℑ', 'I'),
   ('ℒ', 'L'),
   ('ℓ', 'l'),
   ('ℕ', 'N'),
   ('ℙ', 'P'),
   ('ℚ', 'Q'),
   ('ℛ', 'R'),
   ('ℜ', 'R'),
   ('ℝ', 'R'),
   ('ℤ', 'Z'),
   ('ℨ', 'Z'),
   ('ℬ', 'B'),
   ('ℭ', 'C'),
   ('ℯ', 'e'),
   ('ℰ', 'E'),
   ('ℱ', 'F'),
   ('ℳ', 'M'),
   ('ℴ', 'o'),
   ('ℹ', 'i'),
   ('ⅅ', 'D'),
   ('ⅆ', 'd'),
   ('ⅇ', 'e'),
   ('ⅈ', 'i'),
   ('ⅉ', 'j'),
];

const MODIFIER_LETTERS: [(char, char); 25] = [
   ('ᵃ', 'a'),
   ('ᵇ', 'b'),
   ('ᶜ', 'c'),
   ('ᵈ', 'd'),
   ('ᵉ', 'e'),
   ('ᶠ', 'f'),
   ('ᵍ', 'g'),
   ('ʰ', 'h'),
   ('ⁱ', 'i'),
   ('ʲ', 'j'),
   ('ᵏ', 'k'),
   ('ˡ', 'l'),
   ('ᵐ', 'm'),
   ('ⁿ', 'n'),
   ('ᵒ', 'o'),
   ('ᵖ', 'p'),
   ('ʳ', 'r'),
   ('ˢ', 's'),
   ('ᵗ', 't'),
   ('ᵘ', 'u'),
   ('ᵛ', 'v'),
   ('ʷ', 'w'),
   ('ˣ', 'x'),
   ('ʸ', 'y'),
   ('ᶻ', 'z'),
];

fn shifted(base: char, offset: u32) -> char {
   char::from_u32(base as u32 + offset).unwrap_or(base)
}

/// NFKC's compatibility folding for the decorative forms channel names use
/// (math alphabets, fullwidth, circled and parenthesized letters and digits,
/// super/subscripts, letterlike symbols, ligatures), then small caps.
fn fold(name: &str) -> String {
   let mut out = String::with_capacity(name.len());
   for c in name.chars() {
      let code = c as u32;
      match code {
         0xA0 | 0x3000 => out.push(' '),
         0xFF01..=0xFF5E => out.push(shifted('!', code - 0xFF01)),
         0x1D400..=0x1D6A3 => {
            let index = (code - 0x1D400) % 52;
            out.push(if index < 26 {
               shifted('A', index)
            } else {
               shifted('a', index - 26)
            });
         },
         0x1D7CE..=0x1D7FF => out.push(shifted('0', (code - 0x1D7CE) % 10)),
         0x24B6..=0x24CF => out.push(shifted('A', code - 0x24B6)),
         0x24D0..=0x24E9 => out.push(shifted('a', code - 0x24D0)),
         0x24EA => out.push('0'),
         0x2460..=0x2473 => out.push_str(&(code - 0x2460 + 1).to_string()),
         0x2474..=0x2487 => out.push_str(&format!("({})", code - 0x2474 + 1)),
         0x2488..=0x249B => out.push_str(&format!("{}.", code - 0x2488 + 1)),
         0x249C..=0x24B5 => {
            out.push('(');
            out.push(shifted('a', code - 0x249C));
            out.push(')');
         },
         0x1F110..=0x1F129 => {
            out.push('(');
            out.push(shifted('A', code - 0x1F110));
            out.push(')');
         },
         0x1F130..=0x1F149 => out.push(shifted('A', code - 0x1F130)),
         0x2070 => out.push('0'),
         0xB9 => out.push('1'),
         0xB2 => out.push('2'),
         0xB3 => out.push('3'),
         0x2074..=0x2079 => out.push(shifted('4', code - 0x2074)),
         0x2080..=0x2089 => out.push(shifted('0', code - 0x2080)),
         0xFB00 => out.push_str("ff"),
         0xFB01 => out.push_str("fi"),
         0xFB02 => out.push_str("fl"),
         0xFB03 => out.push_str("ffi"),
         0xFB04 => out.push_str("ffl"),
         0xFB05 | 0xFB06 => out.push_str("st"),
         _ => {
            let mapped = LETTERLIKE
               .iter()
               .chain(MODIFIER_LETTERS.iter())
               .chain(SMALL_CAPS.iter())
               .find(|(from, _)| *from == c)
               .map_or(c, |(_, to)| *to);
            out.push(mapped);
         },
      }
   }
   out
}

/// The JS expressions Equicord runs, in order, through the host's regex engine.
struct Cleaner {
   emoji:  Pattern,
   pipe:   Pattern,
   other:  Pattern,
   dashes: Pattern,
   edges:  Pattern,
}

impl Cleaner {
   fn new() -> Result<Self, String> {
      let flags = PatternFlags::GLOBAL | PatternFlags::UNICODE;
      Ok(Self {
         emoji:  Pattern::parse(r"[^ -~]?\p{Extended_Pictographic}[^ -~]?", flags)?,
         pipe:   Pattern::parse(r"-?\|-?", flags)?,
         other:  Pattern::parse(r"-?[^\p{Letter} -~]-?", flags)?,
         dashes: Pattern::parse(r"-+", flags)?,
         edges:  Pattern::parse(r"(^-|-$)", flags)?,
      })
   }

   fn clean(&self, name: &str, kind: i64) -> String {
      let separator = if matches!(kind, 2 | 4) { " " } else { "-" };
      let text = fold(name);
      let text = self.emoji.replace(&text, "");
      let text = self.pipe.replace(&text, separator);
      let text = self.other.replace(&text, separator);
      let text = self.dashes.replace(&text, "-");
      let text = self.edges.replace(&text, "");
      if text.is_empty() {
         name.to_owned()
      } else {
         text
      }
   }
}

/// A channel whose name the plugin would change.
struct Entry {
   /// The channel object as Discord sent it, with its `guild_id`.
   json:  String,
   name:  String,
   clean: String,
   kind:  i64,
   /// Whether Discord was last handed the cleaned name.
   shown: bool,
}

#[derive(Default)]
struct State {
   cleaner:       Option<Cleaner>,
   channels:      HashMap<u64, Entry>,
   listed:        HashSet<u64>,
   /// The real names of the channels in [`ORIGINALS`].
   originals:     HashMap<u64, String>,
   /// Whether [`Self::originals`] changed since it was saved.
   unsaved:       bool,
   subscriptions: Vec<Subscription>,
   interceptors:  Vec<Interceptor>,
   actions:       Vec<Action>,
   menus:         Vec<Listener>,
   editing:       Option<Listener>,
}

impl State {
   fn ignored(&self, id: u64) -> bool {
      self.listed.contains(&id)
   }

   /// Records `channel` and cleans its name in place unless it is ignored.
   fn visit(&mut self, channel: &Value, guild: Option<u64>) {
      if channel.kind() != Kind::Object {
         return;
      }
      let Some(id) = channel.get("id").and_then(|id| id.unsigned()) else {
         return;
      };
      let Some(name) = channel.get("name").and_then(|name| name.text()) else {
         return;
      };
      let kind = channel
         .get("type")
         .and_then(|kind| kind.integer())
         .unwrap_or(0);
      let Some(cleaner) = &self.cleaner else {
         return;
      };
      let clean = cleaner.clean(&name, kind);
      if clean == name {
         self.channels.remove(&id);
         self.unsaved |= self.originals.remove(&id).is_some();
         return;
      }
      if self.originals.get(&id) != Some(&name) {
         self.originals.insert(id, name.clone());
         self.unsaved = true;
      }
      let mut json = channel.to_text();
      if let Some(guild) = guild
         && channel.get("guild_id").is_none()
         && let Some(copy) = Value::parse(&json)
         && copy.set("guild_id", &quote(&guild.to_string()))
      {
         json = copy.to_text();
      }
      let shown = !self.ignored(id) && channel.set("name", &quote(&clean));
      self.channels.insert(id, Entry {
         json,
         name,
         clean,
         kind,
         shown,
      });
   }

   fn visit_list(&mut self, list: Option<Value>, guild: Option<u64>) {
      for channel in list.map(|list| list.items()).unwrap_or_default() {
         self.visit(&channel, guild);
      }
   }

   fn visit_guild(&mut self, guild: &Value) {
      let id = guild.get("id").and_then(|id| id.unsigned());
      self.visit_list(guild.get("channels"), id);
      self.visit_list(guild.get("threads"), id);
   }

   fn visit_payload(&mut self, event: &str, json: &Value) {
      match event {
         "READY" => {
            for guild in json
               .get("guilds")
               .map(|list| list.items())
               .unwrap_or_default()
            {
               self.visit_guild(&guild);
            }
            self.visit_list(json.get("private_channels"), None);
         },
         "GUILD_CREATE" => self.visit_guild(json),
         "THREAD_LIST_SYNC" => {
            let guild = json.get("guild_id").and_then(|id| id.unsigned());
            self.visit_list(json.get("threads"), guild);
         },
         _ => {
            let guild = json.get("guild_id").and_then(|id| id.unsigned());
            self.visit(json, guild);
         },
      }
   }

   /// Hands Discord the name `id` should show now, if that changed.
   fn refresh(&mut self, id: u64) {
      let want = !self.ignored(id);
      let Some(entry) = self.channels.get_mut(&id) else {
         return;
      };
      if entry.shown == want {
         return;
      }
      let Some(copy) = Value::parse(&entry.json) else {
         return;
      };
      let name = if want { &entry.clean } else { &entry.name };
      if !copy.set("name", &quote(name)) {
         return;
      }
      let event = if matches!(entry.kind, 10..=12) {
         "THREAD_UPDATE"
      } else {
         "CHANNEL_UPDATE"
      };
      match enqueue(event, &copy.to_text()) {
         Ok(()) => entry.shown = want,
         Err(err) => {
            write(
               Level::Warn,
               &format!("redrawing channel {id}: {}", err.name()),
            )
         },
      }
   }

   /// The real name of `id` while Discord shows it cleaned, for the box in
   /// its channel settings.
   fn original(&self, id: u64) -> Option<String> {
      let entry = self.channels.get(&id)?;
      entry.shown.then(|| entry.name.clone())
   }

   /// Records a channel the cache already held when the plugin started, so a
   /// plugin turned on after READY still cleans it. `key` is the cache's
   /// `guild:channel` key, both padded.
   fn seed(&mut self, key: &str, raw: &str) {
      let mut parts = key.split(':').map(|part| part.trim_start_matches('0').parse::<u64>().ok());
      let guild = parts.next().flatten().filter(|&guild| guild != 0);
      let Some(Some(id)) = parts.next() else {
         return;
      };
      if self.channels.contains_key(&id) {
         return;
      }
      let Some(channel) = Value::parse(raw) else {
         return;
      };
      if channel.get("id").is_none() && !channel.set("id", &quote(&id.to_string())) {
         return;
      }
      // The cache holds the name as Discord was last handed it, so a cleaned
      // one stands for the real name saved when it was cleaned.
      if let (Some(cached), Some(original), Some(cleaner)) = (
         channel.get("name").and_then(|name| name.text()),
         self.originals.get(&id),
         &self.cleaner,
      ) {
         let kind = channel.get("type").and_then(|kind| kind.integer()).unwrap_or(0);
         if cached != *original
            && cleaner.clean(original, kind) == cached
            && !channel.set("name", &quote(original))
         {
            return;
         }
      }
      self.visit(&channel, guild);
      if let Some(entry) = self.channels.get_mut(&id) {
         entry.shown = false;
      }
      self.refresh(id);
   }

   fn save_originals(&mut self) {
      if !self.unsaved {
         return;
      }
      self.unsaved = false;
      let mut ids: Vec<&u64> = self.originals.keys().collect();
      ids.sort_unstable();
      let fields: Vec<String> = ids
         .into_iter()
         .map(|id| format!("{}:{}", quote(&id.to_string()), quote(&self.originals[id])))
         .collect();
      if let Err(err) = storage::set(ORIGINALS, &format!("{{{}}}", fields.join(","))) {
         write(Level::Warn, &format!("saving real channel names: {err:?}"));
      }
   }

   fn refresh_all(&mut self) {
      let ids: Vec<u64> = self.channels.keys().copied().collect();
      for id in ids {
         self.refresh(id);
      }
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

async fn seed_from_cache() {
   let rows = match sql(
      "SELECT k, CAST(v AS TEXT) FROM channels".to_owned(),
      Vec::new(),
   )
   .await
   {
      Ok(rows) => rows,
      Err(err) => {
         write(Level::Info, &format!("cached channels not read: {err}"));
         return;
      },
   };
   STATE.with_borrow_mut(|state| {
      for row in &rows.rows {
         if let [Cell::Text(key), Cell::Text(raw), ..] = row.as_slice() {
            state.seed(key, raw);
         }
      }
      state.save_originals();
   });
}

fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn parse_listed(raw: &str) -> HashSet<u64> {
   raw.split(',')
      .filter_map(|id| id.trim().parse().ok())
      .collect()
}

/// `raw`'s ids with `id` taken out when `ignored`, else added at the end, as
/// Equicord's "Keep Original Name" checkbox writes the setting.
fn toggled(raw: &str, id: u64, ignored: bool) -> String {
   let id = id.to_string();
   let mut list: Vec<&str> = raw.split(',').map(str::trim).filter(|part| !part.is_empty()).collect();
   if ignored {
      list.retain(|part| *part != id);
   } else {
      list.push(&id);
   }
   list.join(",")
}

/// Moves the ids an older version kept into the setting, returning it.
fn migrate_kept(raw: String) -> String {
   let Some(kept) = storage::get(KEPT).and_then(|text| Value::parse(&text)) else {
      return raw;
   };
   let listed = parse_listed(&raw);
   let mut merged = raw.clone();
   for id in kept.items().iter().filter_map(Value::unsigned) {
      if !listed.contains(&id) && !parse_listed(&merged).contains(&id) {
         merged = toggled(&merged, id, false);
      }
   }
   if merged != raw && !settings::set(IGNORED_KEY, &SettingValue::Text(merged.clone())) {
      write(Level::Warn, "moving kept channels into Ignored channels failed");
      return raw;
   }
   storage::delete(KEPT);
   merged
}

fn load_originals() -> HashMap<u64, String> {
   storage::get(ORIGINALS)
      .and_then(|text| Value::parse(&text))
      .map(|object| {
         object
            .entries()
            .into_iter()
            .filter_map(|(id, name)| Some((id.parse().ok()?, name.text()?)))
            .collect()
      })
      .unwrap_or_default()
}

/// The channel a `/channels/{id}` path names, without sub-paths.
fn channel_of(path: &str) -> Option<u64> {
   let rest = path.strip_prefix("/channels/")?;
   let rest = rest.split('?').next()?;
   rest.trim_end_matches('/').parse().ok()
}

fn path_route(method: Option<Method>, prefix: &str, suffix: Option<&str>) -> Route {
   Route {
      method,
      endpoint: Endpoint::Path(PathPattern {
         prefix: prefix.to_owned(),
         suffix: suffix.map(str::to_owned),
      }),
   }
}

/// The channel menu's row where the host draws no checkbox, with a checkmark
/// while the channel keeps its name.
fn menu_row(checked: bool) -> MenuAction {
   MenuAction {
      row:         Choice {
         label:  KEEP_LABEL.to_owned(),
         icon:   checked.then(|| Icon::Mana("CheckmarkLarge".to_owned())),
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   }
}

/// Listens for the channel menu's rows and presses. `None` where the host has
/// no such menu.
fn listen_menu() -> Option<Vec<Listener>> {
   let on = |hook: Hook, kind: MenusKind, target: &str| {
      let only = format!(r#"{{"target":"{target}"}}"#);
      listen(hook.into(), Surface::Menus.name(), kind.name(), &only).ok()
   };
   let mut held = vec![
      on(Hook::MenuRows, MenusKind::Rows, "channel")?,
      on(Hook::MenuPressed, MenusKind::Pressed, "channel")?,
   ];
   // The host tells a channel's type only while something listens on one.
   held.extend(on(Hook::MenuTyped, MenusKind::Rows, "gdm"));
   Some(held)
}

/// The checkbox for the channel a `menus` payload is on, `None` on DMs.
fn checkbox(payload: &str) -> Option<String> {
   let context = Value::parse(payload)?.get("context")?;
   let id = context.get("channel_id")?.unsigned()?;
   let kind = context.get("type").and_then(|kind| kind.unsigned());
   if matches!(kind, Some(1 | 3)) {
      return None;
   }
   let checked = STATE.with_borrow(|state| state.ignored(id));
   Some(format!(
      r#"[{{"id":"keep","label":"{KEEP_LABEL}","checked":{checked},"group":["mark-read"]}}]"#
   ))
}

/// Flips channel `id` in the setting, as Equicord's checkbox does.
fn toggle_kept(id: u64) {
   let raw = Options::load().ignored_channels;
   let ignored = parse_listed(&raw).contains(&id);
   let list = toggled(&raw, id, ignored);
   if !settings::set(IGNORED_KEY, &SettingValue::Text(list.clone())) {
      write(
         Level::Warn,
         &format!("saving Ignored channels for {id} failed"),
      );
      return;
   }
   STATE.with_borrow_mut(|state| {
      state.listed = parse_listed(&list);
      state.refresh(id);
   });
}

struct CleanChannelName;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [rewrite, discord_write, surfaces],
   description: "Removes emoji and decoration from channel names",
   version: "1.0.3",
   min_sunbird: "2026.12.24.0100",
   author: "Cindercord",
)]
impl Plugin for CleanChannelName {
   async fn init() -> Result<(), String> {
      let cleaner = Cleaner::new()?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut subscriptions = Vec::new();
      for event in REQUIRED {
         let subscription = intercept(Hook::Gateway.into(), event, all)
            .map_err(|err| format!("{event} is not hooked: {}", err.name()))?;
         subscriptions.push(subscription);
      }
      for event in OPTIONAL {
         match intercept(Hook::Gateway.into(), event, all) {
            Ok(subscription) => subscriptions.push(subscription),
            Err(err) => {
               write(
                  Level::Info,
                  &format!("{event} is not hooked: {}", err.name()),
               )
            },
         }
      }
      let interceptors = vec![
         intercept_requests(
            Hook::Request.into(),
            &path_route(Some(Method::Patch), "/channels/", None),
         ),
         intercept_responses(
            Hook::Response.into(),
            &path_route(Some(Method::Patch), "/channels/", None),
         ),
         intercept_responses(
            Hook::Response.into(),
            &path_route(Some(Method::Get), "/channels/", None),
         ),
         intercept_responses(
            Hook::Response.into(),
            &path_route(Some(Method::Get), "/guilds/", Some("/channels")),
         ),
      ];
      let mut actions = Vec::new();
      let menus = listen_menu().unwrap_or_default();
      if menus.is_empty() {
         for (hook, checked) in [(Hook::Keep, false), (Hook::Checked, true)] {
            match add_menu_action(hook.into(), MenuTarget::Channel, &menu_row(checked)) {
               Ok(action) => {
                  let _ = action.place(MenuSide::With, MenuRow::MarkRead.name());
                  actions.push(action);
               },
               Err(err) => write(Level::Info, &format!("no channel menu row: {}", err.name())),
            }
         }
      }
      // Equicord shows the real name while the channel is being edited.
      // Without the hook, saving still keeps it (see `discord_request`).
      let editing = listen(
         Hook::Editing.into(),
         Surface::SettingsPages.name(),
         SettingsPagesKind::ChannelName.name(),
         "null",
      )
      .inspect_err(|err| {
         write(
            Level::Info,
            &format!(
               "channel settings show the cleaned name here: {}",
               err.name()
            ),
         );
      })
      .ok();
      let listed = parse_listed(&migrate_kept(Options::load().ignored_channels));
      STATE.with_borrow_mut(|state| {
         state.cleaner = Some(cleaner);
         state.originals = load_originals();
         state.listed = listed;
         state.subscriptions = subscriptions;
         state.interceptors = interceptors;
         state.actions = actions;
         state.menus = menus;
         state.editing = editing;
      });
      seed_from_cache().await;
      Ok(())
   }

   fn surface_filter(tag: Hook, _area: String, kind: String, payload: String) -> Option<String> {
      if tag == Hook::MenuRows {
         return checkbox(&payload);
      }
      if tag != Hook::Editing || kind != SettingsPagesKind::ChannelName.name() {
         return None;
      }
      let id = Value::parse(&payload)?.get("channel")?.unsigned()?;
      let original = STATE.with_borrow(|state| state.original(id))?;
      Some(format!("{{\"name\":{}}}", quote(&original)))
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag == Hook::MenuPressed
         && let Some(id) = Value::parse(&payload)
            .and_then(|payload| payload.get("context")?.get("channel_id")?.unsigned())
      {
         toggle_kept(id);
      }
   }

   fn rewrite(_tag: Hook, payload: &Payload) -> Verdict {
      let event = payload.event();
      let json = payload.json();
      STATE.with_borrow_mut(|state| {
         state.visit_payload(&event, &json);
         state.save_originals();
      });
      Verdict::Keep
   }

   /// Channel settings save the name they were opened with, so a cleaned name
   /// would rename the channel. Put the real one back.
   fn discord_request(_tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      let Some(id) = channel_of(&request.path) else {
         return RequestVerdict::Keep;
      };
      let Some(json) = body.json() else {
         return RequestVerdict::Keep;
      };
      let Some(sent) = json.get("name").and_then(|name| name.text()) else {
         return RequestVerdict::Keep;
      };
      let original = STATE.with_borrow(|state| {
         let entry = state.channels.get(&id)?;
         (entry.shown && sent == entry.clean).then(|| entry.name.clone())
      });
      if let Some(original) = original
         && !json.set("name", &quote(&original))
      {
         write(
            Level::Warn,
            &format!("could not restore the name of channel {id}"),
         );
      }
      RequestVerdict::Keep
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if !(200..300).contains(&status) {
         return None;
      }
      let list = request.path.starts_with("/guilds/");
      if !list && channel_of(&request.path).is_none() {
         return None;
      }
      let json = body.json()?;
      STATE.with_borrow_mut(|state| {
         if list {
            if json.kind() == Kind::Array {
               state.visit_list(Some(json), None);
            }
         } else {
            let guild = json.get("guild_id").and_then(|id| id.unsigned());
            state.visit(&json, guild);
         }
         state.save_originals();
      });
      None
   }

   fn menu_action_visible(tag: Hook, target: MenuTarget, id: u64) -> bool {
      if target != MenuTarget::Channel {
         return false;
      }
      // Equicord's checkbox is on every channel's menu, cleaned or not.
      STATE.with_borrow(|state| {
         match tag {
            Hook::Keep => !state.ignored(id),
            Hook::Checked => state.ignored(id),
            _ => false,
         }
      })
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, target: MenuTarget, id: u64) {
      if target == MenuTarget::Channel && matches!(tag, Hook::Keep | Hook::Checked) {
         toggle_kept(id);
      }
   }

   async fn setting_changed(_key: OptionsKey, settings: Options) {
      let listed = parse_listed(&settings.ignored_channels);
      STATE.with_borrow_mut(|state| {
         state.listed = listed;
         state.refresh_all();
      });
   }
}
