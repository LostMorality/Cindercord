//! Named presets of which plugins are on and how they are set, through the
//! `plugin-store` surface: save the current setup, preview and apply one,
//! rename, delete, and share one as a `PP1.` code or a `.preset.json` file
//! with private settings left out. Also holds the settings backup page
//! (export every plugin's switch, settings, theme and presets to a file, and
//! restore one, Equicord and Vencord backups included).

use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      BTreeSet,
   },
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   appearance::restart,
   files::{
      self,
      FileError,
      save,
      save_as,
   },
   host::{
      now,
      sleep,
   },
   json::{
      Kind as JsonKind,
      Value,
   },
   log::{
      Level,
      write,
   },
   plugins::all,
   regex::{
      Pattern,
      PatternFlags,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      define_page,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Align,
      BoxStyle,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Input,
      InputStyle,
      Justify,
      Label,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      choose,
      copy,
      mount,
      open_dialog,
      open_narrow_dialog,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   NoticesOp,
   PluginStoreKind,
   Slot,
   Surface,
   ToastKind,
   toast_args,
};

const FORMAT: &str = "cordmuffin.pluginPreset";
const VERSION: f64 = 1.0;
const CODE_PREFIX: &str = "PP1.";
const MAX_TEXT: usize = 1_000_000;
const DEFAULT_NAME: &str = "Shared preset";
const NAME_LIMIT: usize = 64;
/// Where which presets were imported is kept, as the host doesn't.
const IMPORTED_KEY: &str = "imported";
const SELF: &str = "plugin-presets";

const TAG_INERT: u32 = 0;
const TAG_NAME: u32 = 1;
const TAG_SAVE: u32 = 2;
const TAG_IMPORT: u32 = 3;
const TAG_CANCEL: u32 = 10;
const TAG_APPLY: u32 = 11;
const TAG_SAVE_FILE: u32 = 12;
const TAG_COPY_CODE: u32 = 13;
const TAG_PASTE: u32 = 14;
const TAG_CHOOSE: u32 = 15;
const TAG_SAVE_IMPORT: u32 = 16;
const TAG_RENAME_TEXT: u32 = 17;
const TAG_RENAME_SAVE: u32 = 18;
const TAG_RESTART: u32 = 19;
const TAG_BACKUP_TEXT: u32 = 20;
const TAG_BACKUP_IMPORT: u32 = 21;
const TAG_BACKUP_EXPORT: u32 = 22;
const TAG_BACKUP_COPY: u32 = 23;
const TAG_RETRY: u32 = 24;
const TAG_PLUGINS: u32 = 25;
/// How long the plugins a preset turns on get to start or fail.
const START_MS: u32 = 1_000;
/// How many more times it is looked at for plugins that failed since. The host
/// calls one that is still starting on, so only a later look can tell.
const LATE_LOOKS: u32 = 5;
/// The settings page's notice the presets go in place of, or the button that
/// opens them.
const MANAGE: &str = "manage";
/// Page and dialog roots get a fresh tag each time they open, so the
/// dismissal of one that was replaced is told apart from the current one.
const TAG_ROOTS: u32 = 100;
const ROOT_SPAN: u32 = 800;
/// Each preset row has four buttons from here on.
const TAG_ROWS: u32 = 1000;

/// A preset as the host keeps it.
#[derive(Clone)]
struct Preset {
   name:     String,
   plugins:  Vec<String>,
   /// Each plugin's values, as JSON text per key.
   settings: BTreeMap<String, Vec<(String, String)>>,
   created:  u64,
   imported: Option<Imported>,
}

/// What an imported preset listed that an import never turns on.
#[derive(Clone, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Imported {
   unofficial: Vec<String>,
   #[json(rename = "betterDiscord", default)]
   better:     Vec<String>,
}

/// A setting left out of a share, and why.
struct Removed {
   plugin:  String,
   setting: String,
   reason:  String,
}

/// A checked import, ready to save.
struct Import {
   name:        String,
   enable:      Vec<String>,
   settings:    BTreeMap<String, Vec<(String, String)>>,
   missing:     Vec<String>,
   unofficial:  Vec<String>,
   better:      Vec<String>,
   ignored:     Vec<Removed>,
   sharer_kept: BTreeMap<String, Vec<String>>,
}

enum Open {
   Apply(String),
   Applied,
   Export {
      name: String,
      code: String,
      file: String,
   },
   Import {
      text:   String,
      input:  Node,
      ready:  Option<Import>,
      report: Node,
      shown:  Option<Node>,
      save:   Node,
   },
   Rename {
      from: String,
      to:   String,
      note: Node,
      save: Node,
   },
}

struct Window {
   tag:     u32,
   root:    Node,
   mounted: Mounted,
}

struct Manager {
   window:  Window,
   list:    Node,
   counts:  Node,
   input:   Node,
   note:    Node,
   save:    Node,
   name:    String,
   /// None when they can't be read.
   presets: Option<Vec<Preset>>,
}

struct Backup {
   window: Window,
   text:   String,
}

#[derive(Default)]
struct State {
   manager:  Option<Manager>,
   backup:   Option<Backup>,
   dialog:   Option<(Window, Open)>,
   nextroot: u32,
   rules:    Option<Rules>,
   plugins:  Option<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn root_tag() -> u32 {
   STATE.with_borrow_mut(|state| {
      state.nextroot = (state.nextroot + 1) % ROOT_SPAN;
      TAG_ROOTS + state.nextroot
   })
}

// ---------------------------------------------------------------------------
// JSON and plugin-store calls
// ---------------------------------------------------------------------------

fn json_string(value: &str) -> String {
   let mut out = String::with_capacity(value.len() + 2);
   out.push('"');
   for c in value.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn json_list<'a>(items: impl IntoIterator<Item = &'a String>) -> String {
   let body = items
      .into_iter()
      .map(|item| json_string(item))
      .collect::<Vec<_>>()
      .join(",");
   format!("[{body}]")
}

fn json_settings(settings: &BTreeMap<String, Vec<(String, String)>>) -> String {
   let body = settings
      .iter()
      .map(|(plugin, values)| {
         let inner = values
            .iter()
            .map(|(key, value)| format!("{}:{value}", json_string(key)))
            .collect::<Vec<_>>()
            .join(",");
         format!("{}:{{{inner}}}", json_string(plugin))
      })
      .collect::<Vec<_>>()
      .join(",");
   format!("{{{body}}}")
}

fn texts(value: Option<Value>) -> Vec<String> {
   value
      .map(|list| {
         list
            .items()
            .into_iter()
            .filter_map(|item| item.text())
            .collect()
      })
      .unwrap_or_default()
}

fn surface_error(err: UiError) -> String {
   match err {
      UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform => {
         "this build has no plugin store".to_owned()
      },
      UiError::Refused => "the plugin store refused it".to_owned(),
      UiError::Invalid => "the plugin store didn't take it".to_owned(),
      UiError::WrongKind | UiError::Failed => "it didn't work, see the log".to_owned(),
   }
}

/// Runs plugin-store `op` with `args`, answering its JSON.
fn store(op: &str, args: &str) -> Result<Value, String> {
   let answer = call(Surface::PluginStore.name(), op, args).map_err(surface_error)?;
   Value::parse(&answer).ok_or_else(|| "the plugin store gave an answer that isn't JSON".to_owned())
}

/// The imported presets, by lowercase name.
fn load_imported() -> BTreeMap<String, Imported> {
   storage::get(IMPORTED_KEY)
      .and_then(|saved| <BTreeMap<String, Imported> as FromJson>::parse(&saved))
      .unwrap_or_default()
}

/// Notes what preset `name` was imported with, or that it wasn't.
fn set_imported(name: &str, imported: Option<Imported>) {
   let mut all = load_imported();
   let key = name.to_ascii_lowercase();
   let changed = match imported {
      Some(imported) => {
         all.insert(key, imported);
         true
      },
      None => all.remove(&key).is_some(),
   };
   if changed && let Err(err) = storage::set(IMPORTED_KEY, &all.to_json()) {
      write(
         Level::Warn,
         &format!("could not note which presets are imported: {}", err.name()),
      );
   }
}

fn load_presets() -> Result<Vec<Preset>, String> {
   let list = store("presets", "{}")?;
   let marks = load_imported();
   Ok(list
      .items()
      .into_iter()
      .filter_map(|item| {
         let name = item.get("name")?.text()?;
         let settings = item
            .get("settings")
            .map(|settings| {
               settings
                  .entries()
                  .into_iter()
                  .map(|(plugin, values)| {
                     let values = values
                        .entries()
                        .into_iter()
                        .map(|(key, value)| (key, value.to_text()))
                        .collect();
                     (plugin, values)
                  })
                  .collect()
            })
            .unwrap_or_default();
         let imported = marks.get(&name.to_ascii_lowercase()).cloned();
         let mut plugins = texts(item.get("plugins"));
         if let Some(imported) = &imported {
            // Left by an earlier version, or by a failed save in `on_preset`.
            plugins.retain(|plugin| !imported.unofficial.contains(plugin));
         }
         Some(Preset {
            name,
            plugins,
            imported,
            settings,
            created: item
               .get("created")
               .and_then(|created| created.unsigned())
               .unwrap_or(0),
         })
      })
      .collect())
}

/// Each installed plugin's name and whether it ships with Cindercord or
/// Equicord (official) rather than being a plain JS plugin from elsewhere.
fn installed() -> Result<BTreeMap<String, bool>, String> {
   Ok(store("list", "{}")?
      .items()
      .into_iter()
      .filter_map(|item| {
         let name = item.get("name")?.text()?;
         let kind = item
            .get("kind")
            .and_then(|kind| kind.text())
            .unwrap_or_default();
         Some((name, kind != "js"))
      })
      .collect())
}

/// Plugin names as people read them, from the plugin list.
fn titles() -> BTreeMap<String, String> {
   all()
      .into_iter()
      .map(|plugin| {
         let title = plugin
            .display_name
            .clone()
            .unwrap_or_else(|| plugin.name.clone());
         (plugin.name, title)
      })
      .collect()
}

fn title_of(titles: &BTreeMap<String, String>, name: &str) -> String {
   titles.get(name).cloned().unwrap_or_else(|| name.to_owned())
}

fn plural(n: usize, word: &str) -> String {
   format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// A typed preset name: no control characters, and only so long.
fn typed_text(value: &str) -> String {
   value
      .chars()
      .filter(|c| !c.is_control())
      .take(NAME_LIMIT)
      .collect()
}

/// `date` the way a US date reads, like `12/24/2026`.
fn short_date(secs: u64) -> String {
   let iso = date(secs);
   let parts = iso
      .split('-')
      .map(|part| part.trim_start_matches('0'))
      .collect::<Vec<_>>();
   match parts[..] {
      [year, month, day] => format!("{month}/{day}/{year}"),
      _ => iso,
   }
}

/// `YYYY-MM-DD` for `secs` since 1970.
fn date(secs: u64) -> String {
   let days = i64::try_from(secs / 86_400).unwrap_or(0);
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z.rem_euclid(146_097);
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + i64::from(month <= 2);
   format!("{year:04}-{month:02}-{day:02}")
}

// ---------------------------------------------------------------------------
// Base64url, as the shared codes use it
// ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn to_base64(bytes: &[u8]) -> String {
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let b = [
         chunk[0],
         *chunk.get(1).unwrap_or(&0),
         *chunk.get(2).unwrap_or(&0),
      ];
      let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
      let take = chunk.len() + 1;
      for i in 0..take {
         out.push(char::from(B64[((n >> (18 - 6 * i)) & 63) as usize]));
      }
   }
   out
}

fn from_base64(code: &str) -> Option<Vec<u8>> {
   let mut out = Vec::with_capacity(code.len() * 3 / 4);
   let mut acc = 0u32;
   let mut bits = 0;
   for byte in code.bytes() {
      let value = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'-' | b'+' => 62,
         b'_' | b'/' => 63,
         b'=' => break,
         _ => return None,
      };
      acc = (acc << 6) | u32::from(value);
      bits += 6;
      if bits >= 8 {
         bits -= 8;
         out.push(((acc >> bits) & 0xFF) as u8);
      }
   }
   Some(out)
}

// ---------------------------------------------------------------------------
// Leaving private settings out of shares
// ---------------------------------------------------------------------------

/// Plugins whose text and number settings are private as a whole.
const PRIVATE_PLUGINS: &[&str] = &[
   "customrpc",
   "statuspresets",
   "rpceditor",
   "richpresence",
   "musicrichpresence",
   "lastfmrichpresence",
   "listenbrainzrpc",
   "fileupload",
   "clipupload",
   "songspotlight",
   "steamstatussync",
   "triviaai",
   "questify",
   "voicemessagetranscriber",
   "messagetranslate",
   "translateplus",
   "translateitall",
   "customstatustimeouts",
   "webhookmanager",
   "encryptcord",
   "settingssync",
   "cloudsync",
];

/// Single settings known to hold keys or account data.
const PRIVATE_SETTINGS: &[(&str, &[&str])] = &[
   ("translate", &["deeplApiKey", "autoTranslate"]),
   ("messageloggerenhanced", &[
      "blacklistedIds",
      "whitelistedIds",
      "ignoreUsers",
      "ignoreChannels",
      "ignoreGuilds",
   ]),
   ("messagelogger", &[
      "ignoreUsers",
      "ignoreChannels",
      "ignoreGuilds",
   ]),
   ("reviewdb", &["user", "token"]),
   ("decor", &["token"]),
   ("themelibrary", &["token", "authToken"]),
];

const KEY_EXEMPT: &str = "hot_?key|keybind|shortcut|modifier";

const KEY_RULES: &[(&str, bool, &str)] = &[
   (
      "pass(word|wd|phrase)?$|secret|token|api_?key|access_?key|private_?key|client_?(id|secret)|credential|auth|bearer|jwt|cookie|session|oauth|webhook|signature|cert(ificate)?$|salt$|seed$",
      true,
      "looks like a password, token or key",
   ),
   ("(^|_)key$", true, "looks like a password, token or key"),
   ("(^id$|^ids$|[a-z0-9_](Id|ID|Ids|IDs)$|_ids?$)", false, "may hold account, channel or server IDs"),
   (
      "users?|channels?|guilds?|servers?|members?|friends?|roles?|accounts?|authors?|owners?|dms?$|whitelist|blacklist|allowlist|blocklist|denylist|ignore",
      true,
      "may list accounts, channels or servers",
   ),
   ("path|dir(ectory)?$|folder|file(name)?s?$|location", true, "may hold a file path"),
   (
      "url|uri$|link|host|endpoint|domain|proxy|^ip$|ip_?address|address|email|phone|instance",
      true,
      "may point at a private server or address",
   ),
   (
      "name$|nick|bio|about|status|note|message|reply|text|template|greeting|caption|title|description|reason|custom|content|words?$|phrases?|keywords?|prefix|suffix|regex|pattern|trigger|response|label|tags?$|emoji|sticker|sound|image|avatar|banner",
      true,
      "free text that may be personal",
   ),
];

const VALUE_RULES: &[(&str, bool, &str)] = &[
   (
      r"[\w-]{23,28}\.[\w-]{6,7}\.[\w-]{27,}",
      false,
      "looks like a Discord token",
   ),
   (r"mfa\.[\w-]{20,}", false, "looks like a Discord token"),
   (
      r"eyJ[\w-]{8,}\.[\w-]{8,}",
      false,
      "looks like a login token",
   ),
   (
      r"\b(sk|pk|rk)[-_][\w-]{16,}|\bgh[pousr]_\w{20,}|\bxox[abprs]-[\w-]{10,}|\bAIza[\w-]{30,}|\bAKIA[0-9A-Z]{16}|\bya29\.[\w-]+",
      false,
      "looks like an API key",
   ),
   (
      r"discord(app)?\.com\/api\/(v\d+\/)?webhooks",
      true,
      "Discord webhook",
   ),
   (r"(^|\D)\d{17,20}(\D|$)", false, "contains a Discord ID"),
   (r"[\w.+-]+@[\w-]+\.[\w.-]+", false, "email address"),
   (
      r#"^[a-z]:[\\/]|\\\\|(^|[\s"'=])\/(home|users|mnt|media|var|opt|root|tmp|private)\/|~[\\/]|%[a-z]+%"#,
      true,
      "file path",
   ),
   (r"\b\d{1,3}(\.\d{1,3}){3}\b", false, "IP address"),
   (r"[a-z][a-z\d+.-]*:\/\/|\bwww\.", true, "web address"),
   (r"[a-f0-9]{24,}", true, "looks like a key"),
];

/// The compiled rules. A rule the regex host can't read is kept as `None`
/// and treated as matching, so a broken rule leaves more out, never less.
struct Rules {
   exempt: Option<Pattern>,
   keys:   Vec<(Option<Pattern>, &'static str)>,
   values: Vec<(Option<Pattern>, &'static str)>,
}

fn compile(source: &str, ignore_case: bool) -> Option<Pattern> {
   let flags = if ignore_case {
      PatternFlags::IGNORE_CASE
   } else {
      PatternFlags::empty()
   };
   Pattern::parse(source, flags)
      .inspect_err(|err| write(Level::Warn, &format!("scrub rule {source}: {err}")))
      .ok()
}

fn with_rules<T>(use_rules: impl FnOnce(&Rules) -> T) -> T {
   STATE.with_borrow_mut(|state| {
      let rules = state.rules.get_or_insert_with(|| {
         Rules {
            exempt: compile(KEY_EXEMPT, true),
            keys:   KEY_RULES
               .iter()
               .map(|(source, icase, reason)| (compile(source, *icase), *reason))
               .collect(),
            values: VALUE_RULES
               .iter()
               .map(|(source, icase, reason)| (compile(source, *icase), *reason))
               .collect(),
         }
      });
      use_rules(rules)
   })
}

fn matches(pattern: Option<&Pattern>, text: &str) -> bool {
   pattern.is_none_or(|pattern| !pattern.find(text).is_empty())
}

fn looks_like_secret(text: &str) -> bool {
   text.split([' ', '\t', '\n', '\r', ',', ';']).any(|word| {
      let len = word.chars().count();
      let tokenish = |extra: &str| {
         word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || extra.contains(c))
      };
      (len >= 32 && tokenish("-+/=.:"))
         || (len >= 16
            && word.chars().any(|c| c.is_ascii_digit())
            && word.chars().any(|c| c.is_ascii_alphabetic())
            && tokenish("-+/=."))
   })
}

fn long_number(text: &str) -> bool {
   let mut run = 0;
   for c in text.chars() {
      run = if c.is_ascii_digit() { run + 1 } else { 0 };
      if run >= 6 {
         return true;
      }
   }
   false
}

fn value_problem(text: &str) -> Option<&'static str> {
   let rule = with_rules(|rules| {
      rules
         .values
         .iter()
         .find(|(pattern, _)| matches(pattern.as_ref(), text))
         .map(|(_, reason)| *reason)
   });
   rule
      .or_else(|| looks_like_secret(text).then_some("looks like a key or token"))
      .or_else(|| long_number(text).then_some("contains a long number (may be an ID)"))
}

fn key_problem(key: &str) -> Option<&'static str> {
   with_rules(|rules| {
      if rules
         .exempt
         .as_ref()
         .is_some_and(|pattern| !pattern.find(key).is_empty())
      {
         return None;
      }
      rules
         .keys
         .iter()
         .find(|(pattern, _)| matches(pattern.as_ref(), key))
         .map(|(_, reason)| *reason)
   })
}

fn safe_text(text: &str) -> bool {
   text.chars().count() <= 40
      && text
         .chars()
         .all(|c| c.is_alphanumeric() || " #.,:;%+-_()'/!?*&=<>[]{}|^~".contains(c))
      && value_problem(text).is_none()
}

fn empty(value: &Value) -> bool {
   match value.kind() {
      JsonKind::Null => true,
      JsonKind::Text => value.text().is_some_and(|text| text.is_empty()),
      JsonKind::Array => value.items().is_empty(),
      JsonKind::Object => value.entries().is_empty(),
      JsonKind::Boolean | JsonKind::Number => false,
   }
}

/// Splits one plugin's settings into what is safe to share and what isn't.
/// Only switches, plain numbers and short plain words survive; empty values
/// carry nothing and are dropped without a report.
fn scrub(plugin: &str, values: &[(String, String)]) -> (Vec<(String, String)>, Vec<Removed>) {
   let lower = plugin.to_lowercase().replace(['-', '_', ' '], "");
   let private_plugin = PRIVATE_PLUGINS.contains(&lower.as_str());
   let private_keys = PRIVATE_SETTINGS
      .iter()
      .find(|(name, _)| *name == lower)
      .map_or(&[][..], |(_, keys)| *keys);
   let mut kept = Vec::new();
   let mut removed = Vec::new();
   for (key, raw) in values {
      let Some(value) = Value::parse(raw) else {
         continue;
      };
      let mut drop = |reason: &str| {
         if !empty(&value) {
            removed.push(Removed {
               plugin:  plugin.to_owned(),
               setting: key.clone(),
               reason:  reason.to_owned(),
            });
         }
      };
      if value.kind() == JsonKind::Boolean {
         kept.push((key.clone(), raw.clone()));
         continue;
      }
      if private_plugin {
         drop("this plugin's settings hold account or server details");
         continue;
      }
      if private_keys.contains(&key.as_str()) {
         drop("known private setting for this plugin");
         continue;
      }
      match value.kind() {
         JsonKind::Number => {
            let reason = key_problem(key);
            match value.number() {
               Some(number) if !number.is_finite() => drop("not a valid number"),
               Some(number) if number.abs() >= 1.0e10 => drop("number large enough to be an ID"),
               Some(_)
                  if reason.is_some_and(|reason| {
                     reason.contains("IDs") || reason.contains("accounts")
                  }) =>
               {
                  drop(reason.unwrap_or_default());
               },
               Some(_) => kept.push((key.clone(), raw.clone())),
               None => drop("not a valid number"),
            }
         },
         JsonKind::Text => {
            let text = value.text().unwrap_or_default();
            if text.is_empty() {
               kept.push((key.clone(), raw.clone()));
            } else if let Some(reason) = key_problem(key).or_else(|| value_problem(&text)) {
               drop(reason);
            } else if !safe_text(&text) {
               drop("free text that may be personal");
            } else {
               kept.push((key.clone(), raw.clone()));
            }
         },
         JsonKind::Array => {
            let items = value.items();
            let words = items.iter().map(Value::text).collect::<Option<Vec<_>>>();
            match words {
               Some(words) if words.is_empty() => {},
               Some(words) => {
                  if let Some(reason) = key_problem(key) {
                     drop(reason);
                  } else if words.iter().all(|word| safe_text(word)) {
                     kept.push((key.clone(), raw.clone()));
                  } else {
                     drop("a list that may hold personal details");
                  }
               },
               None => {
                  drop("custom data the plugin stores; it can't be checked for private details")
               },
            }
         },
         _ => drop("custom data the plugin stores; it can't be checked for private details"),
      }
   }
   (kept, removed)
}

fn clean_name(raw: Option<String>) -> String {
   let name = raw
      .unwrap_or_default()
      .chars()
      .filter(|c| !c.is_control())
      .collect::<String>()
      .trim()
      .chars()
      .take(64)
      .collect::<String>();
   if name.is_empty() {
      DEFAULT_NAME.to_owned()
   } else {
      name
   }
}

fn plugin_name_ok(name: &str) -> bool {
   (1..=80).contains(&name.len())
      && name
         .bytes()
         .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// The share of `preset`: the JSON, what is in it, and what was left out.
fn build_export(
   preset: &Preset,
   official: &BTreeMap<String, bool>,
) -> (String, String, Vec<Removed>) {
   let mut removed = Vec::new();
   let mut settings = BTreeMap::new();
   let mut scrubbed: BTreeMap<String, Vec<String>> = BTreeMap::new();
   let mut enabled = Vec::new();
   let marks = preset.imported.clone().unwrap_or_default();
   let mut unofficial = marks.unofficial.into_iter().collect::<BTreeSet<_>>();
   for name in &preset.plugins {
      let values = preset.settings.get(name);
      if !official.get(name).copied().unwrap_or(false) {
         if plugin_name_ok(name) {
            unofficial.insert(name.clone());
         }
         if values.is_some_and(|values| !values.is_empty()) {
            removed.push(Removed {
               plugin:  name.clone(),
               setting: "all settings".to_owned(),
               reason:  "not an official plugin, so only its name is shared".to_owned(),
            });
         }
         continue;
      }
      enabled.push(name.clone());
      let Some(values) = values else {
         continue;
      };
      let (kept, gone) = scrub(name, values);
      if !kept.is_empty() {
         settings.insert(name.clone(), kept);
      }
      if !gone.is_empty() {
         scrubbed.insert(
            name.clone(),
            gone.iter().map(|removed| removed.setting.clone()).collect(),
         );
         removed.extend(gone);
      }
   }
   let mut name = clean_name(Some(preset.name.clone()));
   if let Some(problem) = value_problem(&name) {
      removed.push(Removed {
         plugin:  "Preset name".to_owned(),
         setting: name,
         reason:  format!("{problem}, shared as \"{DEFAULT_NAME}\""),
      });
      name = DEFAULT_NAME.to_owned();
   }
   let scrubbed = scrubbed
      .iter()
      .map(|(plugin, keys)| format!("{}:{}", json_string(plugin), json_list(keys)))
      .collect::<Vec<_>>()
      .join(",");
   let json = format!(
      "{{\"format\":{},\"version\":1,\"name\":{},\"enabled\":{},\"settings\":{},\"unofficial\":{},\
       \"betterDiscord\":{},\"scrubbed\":{{{scrubbed}}}}}",
      json_string(FORMAT),
      json_string(&name),
      json_list(&enabled),
      json_settings(&settings),
      json_list(&unofficial),
      json_list(&marks.better),
   );
   let others = unofficial.len() + marks.better.len();
   let mut about = format!(
      "{} with their settings",
      plural(enabled.len(), "official plugin")
   );
   if others > 0 {
      about.push_str(&format!(
         ", plus {} by name only",
         plural(others, "other plugin")
      ));
   }
   about.push('.');
   (json, about, removed)
}

fn file_name_for(name: &str) -> String {
   let kept = name
      .chars()
      .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
      .collect::<String>();
   let joined = kept.split_whitespace().collect::<Vec<_>>().join("-");
   let short = joined.chars().take(40).collect::<String>();
   if short.is_empty() {
      "preset.preset.json".to_owned()
   } else {
      format!("{short}.preset.json")
   }
}

/// Reads a pasted code or file text and checks it against what is installed.
/// Only official plugins the importer has are turned on, and their settings
/// go through the same scrubber as exports.
fn prepare_import(text: &str) -> Result<Import, String> {
   let trimmed = text.trim();
   if trimmed.is_empty() {
      return Err("Paste a preset code or choose a file first.".to_owned());
   }
   if trimmed.len() > MAX_TEXT {
      return Err("That's far too big to be a preset.".to_owned());
   }
   let raw = if let Some(code) = trimmed.strip_prefix(CODE_PREFIX) {
      let code = code.split_whitespace().collect::<String>();
      from_base64(&code)
         .and_then(|bytes| String::from_utf8(bytes).ok())
         .and_then(|json| Value::parse(&json))
         .ok_or_else(|| {
            "That code is damaged or cut off. Copy the whole code and try again.".to_owned()
         })?
   } else {
      Value::parse(trimmed).ok_or_else(|| {
         if trimmed.starts_with('{') {
            "That file is damaged or cut off. Export it again and try again.".to_owned()
         } else {
            "That isn't a preset code. Codes start with PP1. and files are .json.".to_owned()
         }
      })?
   };
   if raw.kind() != JsonKind::Object
      || raw
         .get("format")
         .and_then(|format| format.text())
         .as_deref()
         != Some(FORMAT)
   {
      return Err("That isn't a PluginPresets preset.".to_owned());
   }
   match raw.get("version").and_then(|version| version.number()) {
      Some(version) if version <= VERSION => {},
      _ => {
         return Err(
            "This preset was made by a newer PluginPresets. Update and try again.".to_owned(),
         );
      },
   }
   let shared_settings = raw.get("settings");
   if shared_settings
      .as_ref()
      .is_some_and(|settings| settings.kind() != JsonKind::Object)
   {
      return Err("The settings in this preset are broken.".to_owned());
   }
   let list = |key: &str| -> Result<Vec<String>, String> {
      let Some(value) = raw.get(key) else {
         return Ok(Vec::new());
      };
      if value.kind() != JsonKind::Array {
         return Err("A plugin list in the preset is broken.".to_owned());
      }
      let mut seen = BTreeSet::new();
      Ok(value
         .items()
         .into_iter()
         .filter_map(|item| item.text())
         .filter(|name| plugin_name_ok(name) && seen.insert(name.clone()))
         .take(2000)
         .collect())
   };
   let shared_enabled = list("enabled")?;
   let shared_unofficial = list("unofficial")?;
   let better = raw
      .get("betterDiscord")
      .map(|list| {
         list
            .items()
            .into_iter()
            .filter_map(|item| item.text())
            .filter(|name| !name.is_empty() && name.len() <= 120 && !name.contains(['/', '\\']))
            .collect::<Vec<_>>()
      })
      .unwrap_or_default();
   let sharer_kept = raw
      .get("scrubbed")
      .map(|scrubbed| {
         scrubbed
            .entries()
            .into_iter()
            .filter(|(plugin, _)| plugin_name_ok(plugin))
            .map(|(plugin, keys)| {
               let keys = keys
                  .items()
                  .into_iter()
                  .filter_map(|key| key.text())
                  .filter(|key| {
                     (1..=80).contains(&key.len())
                        && key
                           .bytes()
                           .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$'))
                  })
                  .collect();
               (plugin, keys)
            })
            .collect()
      })
      .unwrap_or_default();

   let have = installed()?;
   let mut enable = Vec::new();
   let mut missing = Vec::new();
   let mut unofficial = BTreeSet::new();
   for name in shared_enabled {
      match have.get(&name) {
         None => missing.push(name),
         Some(false) => {
            unofficial.insert(name);
         },
         Some(true) => enable.push(name),
      }
   }
   for name in shared_unofficial {
      if have.get(&name) != Some(&true) {
         unofficial.insert(name);
      }
   }
   missing.retain(|name| !unofficial.contains(name));

   let mut ignored = Vec::new();
   let mut settings = BTreeMap::new();
   if let Some(shared_settings) = shared_settings {
      for (name, values) in shared_settings.entries() {
         if !enable.contains(&name) {
            continue;
         }
         if values.kind() != JsonKind::Object {
            ignored.push(Removed {
               plugin:  name,
               setting: "all settings".to_owned(),
               reason:  "broken in the preset".to_owned(),
            });
            continue;
         }
         let values = values
            .entries()
            .into_iter()
            .map(|(key, value)| (key, value.to_text()))
            .collect::<Vec<_>>();
         let (kept, gone) = scrub(&name, &values);
         if !kept.is_empty() {
            settings.insert(name, kept);
         }
         ignored.extend(gone);
      }
   }
   Ok(Import {
      name: clean_name(raw.get("name").and_then(|name| name.text())),
      enable,
      settings,
      missing,
      unofficial: unofficial.into_iter().collect(),
      better,
      ignored,
      sharer_kept,
   })
}

// ---------------------------------------------------------------------------
// UI pieces
// ---------------------------------------------------------------------------

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn column() -> Result<Node, UiError> {
   Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Sm, Align::Stretch)),
   )
}

fn row() -> Result<Node, UiError> {
   Node::create(
      TAG_INERT,
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  true,
      }),
   )
}

fn text(value: impl Into<String>, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      TAG_INERT,
      &Component::Text(Text {
         value: value.into(),
         style,
         color: None,
      }),
   )
}

fn button_of(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled,
   })
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(tag, &button_of(label, style, false))
}

fn input(tag: u32, initial: &str, placeholder: &str, multiline: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Input(Input {
         initial: initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style: InputStyle::Plain,
         multiline,
      }),
   )
}

fn add(parent: &Node, child: Result<Node, UiError>) -> Result<(), UiError> {
   parent.insert(&child?, None);
   Ok(())
}

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          8,
   align:        Align::Stretch,
   justify:      Justify::Start,
   wrap:         false,
   fill:         true,
   width:        None,
   min_width:    None,
   max_width:    None,
   height:       None,
   padding:      (0, 0),
   margin:       (0, 0),
   background:   None,
   border:       None,
   border_width: 0,
   radius:       0,
   opacity:      1.0,
   hover:        None,
   pressable:    false,
};

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(TAG_INERT, style)
}

fn words(value: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_INERT, &label(value, size, weight, color))
}

fn label(value: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: value.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn good(text: &str) {
   tell(text, ToastKind::Success);
}

fn bad(text: &str) {
   tell(text, ToastKind::Critical);
}

fn tell(text: &str, kind: ToastKind) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

/// What a notice is about, by the theme's name for its colors.
#[derive(Clone, Copy)]
enum Look {
   Info,
   Positive,
   Warning,
   Critical,
}

fn notice(look: Look, value: &str) -> Result<Node, UiError> {
   let name = match look {
      Look::Info => "info",
      Look::Positive => "positive",
      Look::Warning => "warning",
      Look::Critical => "critical",
   };
   let notice = boxed(&BoxStyle {
      padding: (8, 8),
      margin: (8, 8),
      background: Some(format!("background-feedback-mod-{name}")),
      border: Some(format!("background-feedback-{name}")),
      border_width: 1,
      radius: 8,
      ..COLUMN
   })?;
   notice.insert(&words(value, 14, 500, "text-default")?, None);
   Ok(notice)
}

/// What names stand for, which colors them: a quarter of the status color.
#[derive(Clone, Copy)]
enum Tone {
   Plain,
   On,
   Off,
   Warn,
}

impl Tone {
   const fn background(self) -> &'static str {
      match self {
         Self::Plain => "background-mod-normal",
         Self::On => "#23a55a40",
         Self::Off => "#f23f4340",
         Self::Warn => "#f0b23240",
      }
   }
}

/// A heading and a chip per name, when there are names.
fn names(parent: &Node, heading: &str, items: &[String], tone: Tone) -> Result<(), UiError> {
   if items.is_empty() {
      return Ok(());
   }
   let group = boxed(&BoxStyle {
      gap: 6,
      margin: (10, 10),
      ..COLUMN
   })?;
   add(
      &group,
      words(
         &format!("{heading} ({})", items.len()),
         16,
         500,
         "text-default",
      ),
   )?;
   let chips = boxed(&BoxStyle {
      row: true,
      gap: 4,
      align: Align::Center,
      wrap: true,
      ..COLUMN
   })?;
   for item in items {
      let chip = boxed(&BoxStyle {
         fill: false,
         padding: (8, 2),
         background: Some(tone.background().to_owned()),
         radius: 10,
         ..COLUMN
      })?;
      add(&chip, words(item, 12, 400, "text-default"))?;
      chips.insert(&chip, None);
   }
   group.insert(&chips, None);
   parent.insert(&group, None);
   Ok(())
}

/// What was left out, by plugin.
fn removed_list<'a>(
   parent: &Node,
   items: impl IntoIterator<Item = (String, &'a Removed)>,
) -> Result<(), UiError> {
   let mut groups = Vec::<(String, Vec<&Removed>)>::new();
   for (plugin, removed) in items {
      match groups.iter_mut().find(|(known, _)| *known == plugin) {
         Some((_, group)) => group.push(removed),
         None => groups.push((plugin, vec![removed])),
      }
   }
   if groups.is_empty() {
      return Ok(());
   }
   let list = boxed(&BoxStyle {
      gap: 6,
      padding: (10, 8),
      background: Some("background-base-lower".to_owned()),
      radius: 6,
      ..COLUMN
   })?;
   for (plugin, rows) in groups {
      let group = boxed(&BoxStyle { gap: 2, ..COLUMN })?;
      add(&group, words(&plugin, 13, 700, "text-default"))?;
      for removed in rows {
         let line = format!("  • {}: {}", removed.setting, removed.reason);
         add(&group, words(&line, 13, 400, "text-default"))?;
      }
      list.insert(&group, None);
   }
   parent.insert(&list, None);
   Ok(())
}

/// A heading and a line per item, when there are items.
fn section(parent: &Node, heading: &str, items: &[String]) -> Result<(), UiError> {
   if items.is_empty() {
      return Ok(());
   }
   add(
      parent,
      text(format!("{heading} ({})", items.len()), TextStyle::Label),
   )?;
   for item in items {
      add(parent, text(format!("• {item}"), TextStyle::Body))?;
   }
   Ok(())
}

fn scrollroot(tag: u32) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Scroll(Scroll {
         max_height: Some(520),
         columns:    1,
      }),
   )
}

fn close_dialog() {
   let old = STATE.with_borrow_mut(|state| state.dialog.take());
   drop(old);
}

fn show_dialog(
   title: &str,
   subtitle: Option<String>,
   root: Node,
   footer: &Node,
   open: Open,
) -> Result<(), UiError> {
   close_dialog();
   let tag = root_tag();
   let shell = scrollroot(tag)?;
   shell.insert(&root, None);
   let dialog = Dialog {
      title: title.to_owned(),
      subtitle,
      size: DialogSize::Medium,
   };
   let mounted = match open {
      Open::Rename { .. } => open_narrow_dialog(&dialog, &shell, Some(footer)),
      _ => open_dialog(&dialog, &shell, Some(footer)),
   }?;
   STATE.with_borrow_mut(|state| {
      state.dialog = Some((
         Window {
            tag,
            root: shell,
            mounted,
         },
         open,
      ));
   });
   Ok(())
}

fn footer(buttons: &[&Node]) -> Result<Node, UiError> {
   let footer = row()?;
   for button in buttons {
      footer.insert(button, None);
   }
   Ok(footer)
}

// ---------------------------------------------------------------------------
// The manager page
// ---------------------------------------------------------------------------

/// The button that saves under `name`. While the presets can't be read, nobody
/// knows whether that replaces one, so it is off.
fn save_button(name: &str, presets: Option<&[Preset]>) -> Component {
   button_of(
      save_label(name, presets.unwrap_or_default()),
      ButtonStyle::Primary,
      presets.is_none() || name.trim().is_empty(),
   )
}

fn save_label(name: &str, presets: &[Preset]) -> &'static str {
   if presets
      .iter()
      .any(|preset| preset.name.eq_ignore_ascii_case(name.trim()))
   {
      "Replace"
   } else {
      "Save Current"
   }
}

fn fill_list(list: &Node, presets: Option<&[Preset]>) -> Result<(), UiError> {
   let Some(presets) = presets else {
      add(
         list,
         words(
            "Your saved presets couldn't be read. They haven't been changed.",
            14,
            400,
            "text-default",
         ),
      )?;
      let line = row()?;
      add(&line, button(TAG_RETRY, "Try Again", ButtonStyle::Secondary))?;
      list.insert(&line, None);
      return Ok(());
   };
   if presets.is_empty() {
      add(
         list,
         text(
            "No presets yet. Name one above and press Save Current.",
            TextStyle::Muted,
         ),
      )?;
      return Ok(());
   }
   for (index, preset) in presets.iter().enumerate() {
      let base = TAG_ROWS + u32::try_from(index).unwrap_or(0) * 4;
      let card = boxed(&BoxStyle {
         row: true,
         gap: 12,
         align: Align::Center,
         justify: Justify::Between,
         wrap: true,
         padding: (12, 10),
         background: Some("background-base-lower".to_owned()),
         border: Some("border-subtle".to_owned()),
         border_width: 1,
         radius: 8,
         ..COLUMN
      })?;
      let about = boxed(&BoxStyle {
         gap: 0,
         fill: false,
         min_width: Some(160),
         ..COLUMN
      })?;
      add(&about, words(&preset.name, 16, 600, "text-strong"))?;
      let tuned = preset
         .settings
         .values()
         .filter(|values| !values.is_empty())
         .count();
      let extra = match &preset.imported {
         Some(imported) => {
            match imported.unofficial.len() + imported.better.len() {
               0 => "imported".to_owned(),
               n => format!("imported, {n} unofficial never turned on"),
            }
         },
         None => format!("saved {}", short_date(preset.created)),
      };
      let meta = format!(
         "{} on · {tuned} with settings · {extra}",
         plural(preset.plugins.len(), "plugin")
      );
      add(&about, words(&meta, 12, 400, "text-muted"))?;
      card.insert(&about, None);
      let actions = boxed(&BoxStyle {
         row: true,
         gap: 6,
         align: Align::Center,
         wrap: true,
         fill: false,
         ..COLUMN
      })?;
      add(
         &actions,
         button(base, "Preview & Apply", ButtonStyle::Primary),
      )?;
      add(&actions, button(base + 1, "Export", ButtonStyle::Secondary))?;
      add(&actions, button(base + 2, "Rename", ButtonStyle::Secondary))?;
      add(&actions, button(base + 3, "Delete", ButtonStyle::Danger))?;
      card.insert(&actions, None);
      list.insert(&card, None);
   }
   Ok(())
}

/// How many plugins are on now, and what saving keeps.
fn counts() -> Label {
   let managed = all()
      .into_iter()
      .filter(|plugin| plugin.supported && plugin.name != SELF)
      .collect::<Vec<_>>();
   let on = managed.iter().filter(|plugin| plugin.enabled).count();
   let line = format!(
      "{on} of {} plugins are on right now. Saving a preset keeps which plugins are on and all \
       their settings on this computer, secrets included. Exports leave private settings out.",
      managed.len()
   );
   label(&line, 14, 400, "text-default")
}

fn note(value: &str) -> Component {
   Component::Text(Text {
      value: value.to_owned(),
      style: TextStyle::Muted,
      color: None,
   })
}

/// Said under the name while saving would replace a preset.
fn replaces(label: &str) -> Component {
   note(if label == "Replace" {
      "A preset with this name exists. Saving replaces it with what's on now."
   } else {
      ""
   })
}

/// Draws the presets on the settings page, or with `page` on one of their own,
/// where the client has no place for them on the settings page.
fn open_manager(page: bool) -> Result<(), UiError> {
   let presets = load_presets()
      .inspect_err(|err| write(Level::Warn, &format!("reading the presets: {err}")))
      .ok();
   let tag = root_tag();
   let root = boxed_root(tag)?;
   let counts = Node::create_label(TAG_INERT, &counts())?;
   root.insert(&counts, None);
   let top = row()?;
   let name = input(TAG_NAME, "", "Preset name, e.g. minimal", false)?;
   top.insert(&name, None);
   let save = Node::create(
      TAG_SAVE,
      &button_of("Save Current", ButtonStyle::Primary, true),
   )?;
   top.insert(&save, None);
   add(&top, button(TAG_IMPORT, "Import", ButtonStyle::Secondary))?;
   root.insert(&top, None);
   // Holds the warning while there is one, so the gaps stay the same.
   let warning = Node::create(TAG_INERT, &replaces(""))?;
   root.insert(&warning, None);
   let list = column()?;
   fill_list(&list, presets.as_deref())?;
   root.insert(&list, None);
   let old = STATE.with_borrow_mut(|state| state.manager.take());
   drop(old);
   let mounted = if page {
      open_page("PluginPresets", &root)?
   } else {
      mount(&format!("{}:{MANAGE}", Slot::SettingsPage.name()), &root)?
   };
   STATE.with_borrow_mut(|state| {
      state.manager = Some(Manager {
         window: Window { tag, root, mounted },
         list,
         counts,
         input: name,
         note: warning,
         save,
         name: String::new(),
         presets,
      });
   });
   Ok(())
}

fn boxed_root(tag: u32) -> Result<Node, UiError> {
   Node::create_box(tag, &BoxStyle { gap: 12, ..COLUMN })
}

/// Reloads the presets and redraws the list, when the page is open.
fn refresh_manager() {
   let presets = load_presets()
      .inspect_err(|err| write(Level::Warn, &format!("reading the presets: {err}")))
      .ok();
   STATE.with_borrow_mut(|state| {
      let Some(manager) = state.manager.as_mut() else {
         return;
      };
      let list = match column() {
         Ok(list) => list,
         Err(_) => return,
      };
      if fill_list(&list, presets.as_deref()).is_err() {
         return;
      }
      manager.window.root.insert(&list, Some(&manager.list));
      manager.window.root.remove(&manager.list);
      manager.list = list;
      let label = save_label(&manager.name, presets.as_deref().unwrap_or_default());
      let _ = manager.note.update(&replaces(label));
      let _ = manager.counts.update_label(&counts());
      let _ = manager.save.update(&save_button(&manager.name, presets.as_deref()));
      manager.presets = presets;
   });
}

fn typed_name(typed: String) {
   let name = typed_text(&typed);
   STATE.with_borrow_mut(|state| {
      let Some(manager) = state.manager.as_mut() else {
         return;
      };
      if name != typed {
         manager.input.set_input(&name);
      }
      let label = save_label(&name, manager.presets.as_deref().unwrap_or_default());
      let _ = manager.note.update(&replaces(label));
      let _ = manager.save.update(&save_button(&name, manager.presets.as_deref()));
      manager.name = name;
   });
}

fn save_current() {
   let Some((name, readable)) = STATE.with_borrow(|state| {
      state
         .manager
         .as_ref()
         .map(|manager| (manager.name.trim().to_owned(), manager.presets.is_some()))
   }) else {
      return;
   };
   if name.is_empty() {
      return;
   }
   // Enter in the name gets here too, whatever the button looks like.
   if !readable {
      bad("Couldn't save: your saved presets couldn't be read.");
      return;
   }
   match store(
      "save-preset",
      &format!("{{\"name\":{}}}", json_string(&name)),
   ) {
      Ok(_) => {
         set_imported(&name, None);
         good(&format!("Saved \"{name}\"."));
         STATE.with_borrow_mut(|state| {
            if let Some(manager) = state.manager.as_mut() {
               manager.name.clear();
               manager.input.set_input("");
            }
         });
         refresh_manager();
      },
      Err(err) => bad(&format!("Couldn't save: {err}")),
   }
}

fn preset_at(index: usize) -> Option<Preset> {
   STATE.with_borrow(|state| state.manager.as_ref()?.presets.as_ref()?.get(index).cloned())
}

// ---------------------------------------------------------------------------
// Apply
// ---------------------------------------------------------------------------

fn preset_args(
   name: &str,
   plugins: &[String],
   settings: &BTreeMap<String, Vec<(String, String)>>,
) -> String {
   format!(
      "{{\"name\":{},\"plugins\":{},\"settings\":{}}}",
      json_string(name),
      json_list(plugins),
      json_settings(settings)
   )
}

/// Runs the host's `op` on `preset`. Returns its answer and which unofficial
/// plugins of an import stay on and which stay off.
///
/// One the import listed stays on only if it is right now, so the host's preset
/// names those while `op` runs and none of them after.
fn on_preset(op: &str, preset: &Preset) -> Result<(Value, Vec<String>, Vec<String>), String> {
   let args = format!("{{\"name\":{}}}", json_string(&preset.name));
   let Some(imported) = &preset.imported else {
      return Ok((store(op, &args)?, Vec::new(), Vec::new()));
   };
   let on = all()
      .into_iter()
      .filter(|plugin| plugin.enabled)
      .map(|plugin| plugin.name)
      .collect::<BTreeSet<_>>();
   let (kept, blocked) = imported
      .unofficial
      .iter()
      .cloned()
      .partition::<Vec<_>, _>(|plugin| on.contains(plugin));
   let save = |plugins: &[String]| {
      store(
         "save-preset",
         &preset_args(&preset.name, plugins, &preset.settings),
      )
   };
   save(&[preset.plugins.as_slice(), kept.as_slice()].concat())?;
   let answer = store(op, &args);
   if !kept.is_empty()
      && let Err(err) = save(&preset.plugins)
   {
      write(Level::Warn, &format!("tidying an imported preset: {err}"));
   }
   Ok((answer?, kept, blocked))
}

/// Whether each plugin waits for a restart when it is turned on or off. Empty
/// from a host that doesn't tell.
fn restart_flags() -> BTreeMap<String, bool> {
   store("list", "{}")
      .map(|plugins| plugins.items())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|plugin| {
         Some((
            plugin.get("name")?.text()?,
            plugin.get("restart")?.boolean()?,
         ))
      })
      .collect()
}

/// What of `plan` only counts after a restart: the plugins it switches, then
/// the ones it only changes such a setting of.
fn restarts(titles: &BTreeMap<String, String>, plan: &Value) -> Vec<String> {
   let flags = restart_flags();
   let switched = [plan.get("turn_on"), plan.get("turn_off")]
      .into_iter()
      .flat_map(texts)
      .filter(|plugin| flags.get(plugin) == Some(&true))
      .collect::<Vec<_>>();
   let settings = plan
      .get("settings")
      .map(|settings| settings.entries())
      .unwrap_or_default()
      .into_iter()
      .filter(|(plugin, _)| !switched.contains(plugin))
      .filter_map(|(plugin, keys)| {
         let changed = texts(Some(keys));
         let args = format!("{{\"plugin\":{}}}", json_string(&plugin));
         let waits = store("options", &args)
            .map(|options| options.items())
            .unwrap_or_default()
            .iter()
            .any(|option| {
               option.get("restart").and_then(|flag| flag.boolean()) == Some(true)
                  && option
                     .get("key")
                     .and_then(|key| key.text())
                     .is_some_and(|key| changed.contains(&key))
            });
         waits.then(|| format!("{} (settings)", title_of(titles, &plugin)))
      });
   switched
      .iter()
      .map(|plugin| title_of(titles, plugin))
      .chain(settings)
      .collect()
}

fn preview(preset: &Preset) -> Result<(), String> {
   let name = preset.name.as_str();
   let marks = preset.imported.clone().unwrap_or_default();
   let (plan, kept, blocked) = on_preset("plan-preset", preset)?;
   let titles = titles();
   let named = |list: Vec<String>| {
      list
         .iter()
         .map(|name| title_of(&titles, name))
         .collect::<Vec<_>>()
   };
   let turn_on = named(texts(plan.get("turn_on")));
   let turn_off = named(texts(plan.get("turn_off")));
   let missing = texts(plan.get("missing"));
   let changes = plan
      .get("settings")
      .map(|settings| {
         settings
            .entries()
            .into_iter()
            .map(|(plugin, keys)| {
               format!(
                  "{} ({})",
                  title_of(&titles, &plugin),
                  texts(Some(keys)).len()
               )
            })
            .collect::<Vec<_>>()
      })
      .unwrap_or_default();
   let body = column()?;
   let nothing = turn_on.is_empty() && turn_off.is_empty() && changes.is_empty();
   if nothing {
      add(
         &body,
         notice(Look::Info, "Your plugins already match this preset."),
      )?;
   }
   names(&body, "Turns on", &turn_on, Tone::On)?;
   names(&body, "Turns off", &turn_off, Tone::Off)?;
   names(&body, "Changes settings in", &changes, Tone::Plain)?;
   names(&body, "Not installed, skipped", &missing, Tone::Warn)?;
   if blocked.len() + kept.len() + marks.better.len() > 0 {
      add(
         &body,
         notice(
            Look::Warning,
            "The preset also had plugins on that aren't official plugins. An import never turns \
             them on. If you already have one of them on, it stays on; install and turn the \
             others on yourself only if you trust them.",
         ),
      )?;
   }
   names(
      &body,
      "Not official, already on, stays on",
      &named(kept),
      Tone::Plain,
   )?;
   names(
      &body,
      "Not official, stays off",
      &named(blocked),
      Tone::Warn,
   )?;
   names(
      &body,
      "BetterDiscord plugins, stay off",
      &marks.better,
      Tone::Warn,
   )?;
   let restart = restarts(&titles, &plan);
   if !restart.is_empty() {
      add(
         &body,
         notice(
            Look::Warning,
            &format!(
               "{} only take effect after Discord restarts. You can apply now and restart when it \
                suits you.",
               plural(restart.len(), "change")
            ),
         ),
      )?;
      names(&body, "Need a restart", &restart, Tone::Warn)?;
   }
   let cancel = button(TAG_CANCEL, "Cancel", ButtonStyle::Secondary)?;
   let apply = Node::create(
      TAG_APPLY,
      &button_of("Apply", ButtonStyle::Primary, nothing),
   )?;
   let footer = footer(&[&cancel, &apply])?;
   show_dialog(
      &format!("Apply \"{name}\"?"),
      Some(
         if preset.imported.is_some() {
            "This preset was imported. It turns on the official plugins it lists and turns \
             everything else off, including plugins from elsewhere. It never turns on a plugin \
             that isn't official."
         } else {
            "Turns on exactly the plugins in this preset and turns the rest off."
         }
         .to_owned(),
      ),
      body,
      &footer,
      Open::Apply(name.to_owned()),
   )?;
   Ok(())
}

struct Running {
   on:     bool,
   failed: bool,
}

fn states() -> BTreeMap<String, Running> {
   store("list", "{}")
      .map(|plugins| plugins.items())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|plugin| {
         let on = plugin.get("enabled").and_then(|on| on.boolean())?;
         let failed = plugin.get("state").and_then(|state| state.text()).as_deref() == Some("failed");
         Some((plugin.get("name")?.text()?, Running { on, failed }))
      })
      .collect()
}

fn no_start(title: &str) -> String {
   format!("{title} failed to start")
}

/// What of an applied `plan` didn't work, one line each.
fn failures(titles: &BTreeMap<String, String>, plan: &Value) -> Vec<String> {
   let now = states();
   let mut failures = Vec::new();
   for name in texts(plan.get("turn_off")) {
      if now.get(&name).is_some_and(|plugin| plugin.on) {
         failures.push(format!("{} couldn't be turned off", title_of(titles, &name)));
      }
   }
   for name in texts(plan.get("turn_on")) {
      let title = title_of(titles, &name);
      match now.get(&name) {
         Some(Running { on: false, .. }) => failures.push(format!("{title} failed to start, so it was left off")),
         Some(Running { failed: true, .. }) => failures.push(no_start(&title)),
         _ => {},
      }
   }
   failures
}

async fn apply(name: &str) {
   close_dialog();
   let applied = load_presets().and_then(|presets| {
      let preset = presets
         .iter()
         .find(|preset| preset.name == name)
         .ok_or_else(|| "it is gone".to_owned())?;
      on_preset("apply-preset", preset)
   });
   let plan = match applied {
      Ok((plan, ..)) => plan,
      Err(err) => {
         bad(&format!("Couldn't apply the preset: {err}"));
         return;
      },
   };
   if plan.kind() == JsonKind::Null {
      tell(
         &format!("Applying \"{name}\", this takes a moment"),
         ToastKind::Message,
      );
      return;
   }
   sleep(START_MS).await;
   let titles = titles();
   let mut failed = failures(&titles, &plan);
   let restart = restarts(&titles, &plan);
   if let Err(err) = show_applied(name, &failed, &restart) {
      write(Level::Warn, &format!("what was applied: {}", err.name()));
      good(&format!("Applied \"{name}\"."));
   }
   let mut report = applied_tag();
   for _ in 0..LATE_LOOKS {
      sleep(START_MS).await;
      let now = states();
      let late = texts(plan.get("turn_on"))
         .iter()
         .filter(|plugin| now.get(*plugin).is_some_and(|now| now.on && now.failed))
         .map(|plugin| no_start(&title_of(&titles, plugin)))
         .filter(|line| !failed.contains(line))
         .collect::<Vec<_>>();
      if late.is_empty() {
         continue;
      }
      failed.extend(late.iter().cloned());
      // Once the user closed the report, a toast has to do.
      if report.is_some()
         && applied_tag() == report
         && show_applied(name, &failed, &restart).is_ok()
      {
         report = applied_tag();
      } else {
         for line in late {
            bad(&line);
         }
      }
   }
}

/// The root of the open dialog, when it is one of [`show_applied`]'s.
fn applied_tag() -> Option<u32> {
   STATE.with_borrow(|state| {
      match state.dialog.as_ref()? {
         (window, Open::Applied) => Some(window.tag),
         _ => None,
      }
   })
}

/// Says how applying a preset went, and what needs a restart.
fn show_applied(name: &str, failed: &[String], restart: &[String]) -> Result<(), UiError> {
   let body = column()?;
   if failed.is_empty() && restart.is_empty() {
      // A host that doesn't tell which plugins need one can't say none do.
      let text = if restart_flags().is_empty() {
         "Everything is switched over."
      } else {
         "Everything is switched over. No restart needed."
      };
      add(&body, notice(Look::Positive, text))?;
   }
   if !failed.is_empty() {
      let lines = failed
         .iter()
         .map(|line| format!("• {line}"))
         .collect::<Vec<_>>()
         .join("\n");
      add(&body, notice(Look::Critical, &lines))?;
   }
   let close = |label: &str| button(TAG_CANCEL, label, ButtonStyle::Secondary);
   let footer = if restart.is_empty() {
      footer(&[&close("Done")?])?
   } else {
      let these = match restart.len() {
         1 => "this".to_owned(),
         n => format!("these {n}"),
      };
      add(
         &body,
         notice(
            Look::Warning,
            &format!("Discord needs a restart for {these} to take effect."),
         ),
      )?;
      names(&body, "Waiting for a restart", restart, Tone::Warn)?;
      let now = button(TAG_RESTART, "Restart Now", ButtonStyle::Primary)?;
      footer(&[&close("Later")?, &now])?
   };
   show_dialog(
      &format!("Applied \"{name}\""),
      None,
      body,
      &footer,
      Open::Applied,
   )
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

fn export(preset: &Preset) -> Result<(), String> {
   let (json, about, removed) = build_export(preset, &installed()?);
   let code = format!("{CODE_PREFIX}{}", to_base64(json.as_bytes()));
   let file = Value::parse(&json).map_or_else(|| json.clone(), |value| value.to_pretty_text());
   let body = column()?;
   if removed.is_empty() {
      add(
         &body,
         notice(
            Look::Positive,
            "Nothing private found, so nothing was left out.",
         ),
      )?;
   } else {
      add(
         &body,
         notice(
            Look::Info,
            &format!(
               "Left out so nothing private is shared ({}). Whoever imports this keeps their own \
                values for these.",
               plural(removed.len(), "item")
            ),
         ),
      )?;
      removed_list(
         &body,
         removed
            .iter()
            .map(|removed| (removed.plugin.clone(), removed)),
      )?;
   }
   add(&body, words("Preset code", 16, 500, "text-default"))?;
   let shown = if code.len() > 600 {
      format!(
         "{}… ({} characters, use Copy Code)",
         &code[..600],
         code.len()
      )
   } else {
      code.clone()
   };
   add(&body, text(shown, TextStyle::Code))?;
   let save_file = button(TAG_SAVE_FILE, "Save .json File", ButtonStyle::Secondary)?;
   let copy_code = button(TAG_COPY_CODE, "Copy Code", ButtonStyle::Primary)?;
   let close = button(TAG_CANCEL, "Close", ButtonStyle::Secondary)?;
   let footer = footer(&[&close, &save_file, &copy_code])?;
   show_dialog(
      &format!("Export \"{}\"", preset.name),
      Some(about),
      body,
      &footer,
      Open::Export {
         name: preset.name.clone(),
         code,
         file,
      },
   )?;
   Ok(())
}

async fn save_export() {
   let Some((name, file)) = STATE.with_borrow(|state| {
      match state.dialog.as_ref() {
         Some((_, Open::Export { name, file, .. })) => Some((name.clone(), file.clone())),
         _ => None,
      }
   }) else {
      return;
   };
   let (name, file) = (file_name_for(&name), file.into_bytes());
   let saved = match save_as(name.clone()).await {
      Ok(Some(picked)) => {
         picked
            .write(file)
            .await
            .map_err(|err| err.name().to_owned())
      },
      Ok(None) => Ok(()),
      Err(FileError::AlreadyExists) => Err("there is a file with that name".to_owned()),
      Err(FileError::NotOnThisPlatform) => {
         match save(name, file).await {
            Ok(path) => {
               good(&format!("Saved to {path}"));
               Ok(())
            },
            Err(err) => Err(err),
         }
      },
      Err(err) => Err(err.name().to_owned()),
   };
   if let Err(err) = saved {
      bad(&format!("Couldn't save the file: {err}"));
   }
}

fn copy_export() {
   let code = STATE.with_borrow(|state| {
      match state.dialog.as_ref() {
         Some((_, Open::Export { code, .. })) => Some(code.clone()),
         _ => None,
      }
   });
   if let Some(code) = code {
      copy(&code);
      good("Preset code copied.");
   }
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

/// The footer's button: it checks the text first, then saves what it read.
fn import_button(checked: bool, empty: bool) -> Component {
   button_of(
      if checked { "Save Preset" } else { "Check" },
      ButtonStyle::Primary,
      !checked && empty,
   )
}

fn open_import() -> Result<(), UiError> {
   let body = column()?;
   let paste = input(TAG_PASTE, "", "PP1....", true)?;
   body.insert(&paste, None);
   let pick = row()?;
   add(
      &pick,
      button(TAG_CHOOSE, "Choose File", ButtonStyle::Secondary),
   )?;
   body.insert(&pick, None);
   let report = column()?;
   body.insert(&report, None);
   let cancel = button(TAG_CANCEL, "Cancel", ButtonStyle::Secondary)?;
   let save = Node::create(TAG_SAVE_IMPORT, &import_button(false, true))?;
   let footer = footer(&[&cancel, &save])?;
   show_dialog(
      "Import a Preset",
      Some(
         "Paste a preset code or choose a .json file. Importing only saves it; you can look it \
          over before applying."
            .to_owned(),
      ),
      body,
      &footer,
      Open::Import {
         text: String::new(),
         input: paste,
         ready: None,
         report,
         shown: None,
         save,
      },
   )
}

fn pasted(value: String) {
   STATE.with_borrow_mut(|state| {
      if let Some((
         _,
         Open::Import {
            text,
            ready,
            report,
            shown,
            save,
            ..
         },
      )) = state.dialog.as_mut()
      {
         if *text == value {
            return;
         }
         *text = value;
         *ready = None;
         if let Some(old) = shown.take() {
            report.remove(&old);
         }
         let _ = save.update(&import_button(false, text.trim().is_empty()));
      }
   });
}

async fn choose_file() {
   let picked = files::open("Import a Preset".to_owned(), vec!["json".to_owned()]).await;
   let content = match picked {
      Ok(Some(file)) => String::from_utf8(file.bytes).map_err(|_| "it isn't text".to_owned()),
      Ok(None) => return,
      Err(err) => Err(err),
   };
   let content = match content {
      Ok(content) => content.trim_start_matches('\u{feff}').to_owned(),
      Err(err) => {
         show_report(problem(&format!("Couldn't read that file: {err}")), None);
         return;
      },
   };
   STATE.with_borrow(|state| {
      // A text box is no place for a file far too big to be a preset.
      if let Some((_, Open::Import { input, .. })) = &state.dialog
         && content.len() <= MAX_TEXT
      {
         input.set_input(&content);
      }
   });
   pasted(content);
   check_import();
}

fn report_lines(import: &Import) -> Result<Node, UiError> {
   let report = column()?;
   add(
      &report,
      text(format!("\"{}\"", import.name), TextStyle::Heading),
   )?;
   let titles = titles();
   let on = import
      .enable
      .iter()
      .map(|name| title_of(&titles, name))
      .collect::<Vec<_>>();
   names(&report, "Official plugins it has on", &on, Tone::On)?;
   if import.unofficial.len() + import.better.len() > 0 {
      add(
         &report,
         notice(
            Look::Warning,
            "These aren't official plugins. They will NOT be turned on, even though the preset \
             has them on (one you already have on stays on). Only install and turn them on \
             yourself if you trust where they come from.",
         ),
      )?;
   }
   names(
      &report,
      "Not official, never turned on",
      &import.unofficial,
      Tone::Warn,
   )?;
   names(
      &report,
      "BetterDiscord plugins, never turned on",
      &import.better,
      Tone::Warn,
   )?;
   if !on.is_empty() {
      add(
         &report,
         text(
            "Applying it later turns off every other plugin you have on, plugins from elsewhere \
             included.",
            TextStyle::Muted,
         ),
      )?;
   }
   names(
      &report,
      "You don't have these, skipped",
      &import.missing,
      Tone::Warn,
   )?;
   let kept = import
      .sharer_kept
      .iter()
      .filter(|(_, keys)| !keys.is_empty())
      .map(|(plugin, keys)| format!("{} ({})", title_of(&titles, plugin), keys.len()))
      .collect::<Vec<_>>();
   names(
      &report,
      "Private settings removed by the sharer (you keep yours)",
      &kept,
      Tone::Plain,
   )?;
   if !import.ignored.is_empty() {
      add(
         &report,
         notice(
            Look::Info,
            &format!(
               "Skipped {} that can't be checked as safe. You keep your own values for these.",
               plural(import.ignored.len(), "setting")
            ),
         ),
      )?;
      removed_list(
         &report,
         import
            .ignored
            .iter()
            .map(|removed| (title_of(&titles, &removed.plugin), removed)),
      )?;
   }
   Ok(report)
}

fn check_import() {
   let Some(pasted) = STATE.with_borrow(|state| {
      match state.dialog.as_ref() {
         Some((_, Open::Import { text, .. })) => Some(text.clone()),
         _ => None,
      }
   }) else {
      return;
   };
   let (lines, ready) = match prepare_import(&pasted) {
      Ok(import) => (report_lines(&import), Some(import)),
      Err(err) => (problem(&err), None),
   };
   show_report(lines, ready);
}

fn problem(err: &str) -> Result<Node, UiError> {
   let report = column()?;
   add(&report, notice(Look::Critical, err))?;
   Ok(report)
}

/// Shows `lines` under the text, and keeps what it was read as.
fn show_report(lines: Result<Node, UiError>, ready: Option<Import>) {
   let Ok(lines) = lines else {
      bad("Couldn't show the preview");
      return;
   };
   STATE.with_borrow_mut(|state| {
      let Some((
         _,
         Open::Import {
            text,
            ready: slot,
            report,
            shown,
            save,
            ..
         },
      )) = state.dialog.as_mut()
      else {
         return;
      };
      let _ = save.update(&import_button(ready.is_some(), text.trim().is_empty()));
      if let Some(old) = shown.take() {
         report.remove(&old);
      }
      report.insert(&lines, None);
      *shown = Some(lines);
      *slot = ready;
   });
}

/// A name for `wanted` that no preset has yet.
fn free_name(wanted: &str, presets: &[Preset]) -> String {
   let taken = |name: &str| {
      presets
         .iter()
         .any(|preset| preset.name.eq_ignore_ascii_case(name))
   };
   if !taken(wanted) {
      return wanted.to_owned();
   }
   (2..)
      .map(|n| format!("{} ({n})", wanted.chars().take(57).collect::<String>()))
      .find(|name| !taken(name))
      .unwrap_or_else(|| wanted.to_owned())
}

fn save_import() {
   let import = STATE.with_borrow_mut(|state| {
      match state.dialog.as_mut() {
         Some((_, Open::Import { ready, .. })) => ready.take(),
         _ => None,
      }
   });
   let Some(import) = import else {
      check_import();
      return;
   };
   // Without the names in use, it could replace a preset.
   let saved = load_presets().and_then(|presets| {
      let name = free_name(&import.name, &presets);
      let args = preset_args(&name, &import.enable, &import.settings);
      store("save-preset", &args).map(|_| name)
   });
   match saved {
      Ok(name) => {
         set_imported(
            &name,
            Some(Imported {
               unofficial: import.unofficial,
               better:     import.better,
            }),
         );
         close_dialog();
         good(&format!("Imported \"{name}\"."));
         refresh_manager();
      },
      Err(err) => {
         bad(&format!("Couldn't import: {err}"));
         STATE.with_borrow_mut(|state| {
            if let Some((_, Open::Import { ready, .. })) = state.dialog.as_mut() {
               *ready = Some(import);
            }
         });
      },
   }
}

// ---------------------------------------------------------------------------
// Rename and delete
// ---------------------------------------------------------------------------

fn open_rename(from: &str) -> Result<(), UiError> {
   let body = column()?;
   add(&body, input(TAG_RENAME_TEXT, from, "Preset name", false))?;
   let note = text("", TextStyle::Muted)?;
   body.insert(&note, None);
   let cancel = button(TAG_CANCEL, "Cancel", ButtonStyle::Secondary)?;
   let save = button(TAG_RENAME_SAVE, "Save", ButtonStyle::Primary)?;
   let footer = footer(&[&cancel, &save])?;
   show_dialog("Rename Preset", None, body, &footer, Open::Rename {
      from: from.to_owned(),
      to: from.to_owned(),
      note,
      save,
   })
}

fn typed_rename(value: String) {
   let presets = STATE.with_borrow(|state| {
      state
         .manager
         .as_ref()
         .and_then(|manager| manager.presets.clone())
         .unwrap_or_default()
   });
   STATE.with_borrow_mut(|state| {
      let Some((
         _,
         Open::Rename {
            from,
            to,
            note,
            save,
         },
      )) = state.dialog.as_mut()
      else {
         return;
      };
      let trimmed = value.trim();
      let clash = presets.iter().any(|preset| {
         preset.name.eq_ignore_ascii_case(trimmed) && !preset.name.eq_ignore_ascii_case(from)
      });
      let problem = if trimmed.is_empty() {
         ""
      } else if clash {
         "Another preset already has this name."
      } else if trimmed.chars().count() > NAME_LIMIT {
         "That name is too long."
      } else {
         ""
      };
      let _ = note.update(&Component::Text(Text {
         value: problem.to_owned(),
         style: TextStyle::Muted,
         color: None,
      }));
      let _ = save.update(&button_of(
         "Save",
         ButtonStyle::Primary,
         trimmed.is_empty() || !problem.is_empty(),
      ));
      *to = value;
   });
}

fn rename() {
   let Some((from, to)) = STATE.with_borrow(|state| {
      match state.dialog.as_ref() {
         Some((_, Open::Rename { from, to, .. })) => Some((from.clone(), to.trim().to_owned())),
         _ => None,
      }
   }) else {
      return;
   };
   if to.is_empty() {
      return;
   }
   if to == from {
      close_dialog();
      return;
   }
   match store(
      "rename-preset",
      &format!(
         "{{\"name\":{},\"to\":{}}}",
         json_string(&from),
         json_string(&to)
      ),
   ) {
      Ok(_) => {
         close_dialog();
         if !to.eq_ignore_ascii_case(&from) {
            let marks = load_imported().remove(&from.to_ascii_lowercase());
            set_imported(&from, None);
            set_imported(&to, marks);
         }
         refresh_manager();
      },
      Err(err) => bad(&format!("Couldn't rename: {err}")),
   }
}

async fn delete(name: String) {
   let picked = choose(
      Some(format!("Delete \"{name}\"?")),
      Some("This only removes the saved preset. Your plugins stay as they are.".to_owned()),
      vec![
         Choice {
            label:  "Delete".to_owned(),
            icon:   None,
            danger: true,
         },
         Choice {
            label:  "Cancel".to_owned(),
            icon:   None,
            danger: false,
         },
      ],
   )
   .await;
   if picked != Some(0) {
      return;
   }
   match store(
      "delete-preset",
      &format!("{{\"name\":{}}}", json_string(&name)),
   ) {
      Ok(_) => {
         set_imported(&name, None);
         refresh_manager();
      },
      Err(err) => bad(&format!("Couldn't delete: {err}")),
   }
}

// ---------------------------------------------------------------------------
// Backup and restore
// ---------------------------------------------------------------------------

fn open_backup() -> Result<(), UiError> {
   let tag = root_tag();
   let root = Node::create(tag, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   add(
      &root,
      text(
         "Export your Cindercord settings as a JSON file to move them to another PC, or to get \
          them back after reinstalling.",
         TextStyle::Muted,
      ),
   )?;
   add(
      &root,
      text(
         "Importing a backup overwrites your current settings. Export a backup first if you want \
          to keep what you have now.",
         TextStyle::Body,
      ),
   )?;
   section(&root, "What's included in a backup", &[
      "Which plugins are on".to_owned(),
      "Plugin settings".to_owned(),
      "The theme that's on".to_owned(),
      "Plugin presets".to_owned(),
   ])?;
   add(&root, Node::create(TAG_INERT, &Component::Divider))?;
   add(&root, text("Import Settings", TextStyle::Heading))?;
   add(
      &root,
      text(
         "Paste the text of a Cindercord, Equicord or Vencord settings backup. Plugins you don't \
          have are listed and skipped.",
         TextStyle::Muted,
      ),
   )?;
   add(&root, input(TAG_BACKUP_TEXT, "", "{ \"format\": … }", true))?;
   let imports = row()?;
   add(
      &imports,
      button(
         TAG_BACKUP_IMPORT,
         "Import All Settings",
         ButtonStyle::Secondary,
      ),
   )?;
   root.insert(&imports, None);
   add(&root, Node::create(TAG_INERT, &Component::Divider))?;
   add(&root, text("Export Settings", TextStyle::Heading))?;
   add(
      &root,
      text(
         "Save your current settings as a backup file in Downloads, or copy it.",
         TextStyle::Muted,
      ),
   )?;
   let exports = row()?;
   add(
      &exports,
      button(
         TAG_BACKUP_EXPORT,
         "Export All Settings",
         ButtonStyle::Primary,
      ),
   )?;
   add(
      &exports,
      button(TAG_BACKUP_COPY, "Copy to Clipboard", ButtonStyle::Secondary),
   )?;
   root.insert(&exports, None);
   let old = STATE.with_borrow_mut(|state| state.backup.take());
   drop(old);
   let mounted = open_page("Backup & Restore", &root)?;
   STATE.with_borrow_mut(|state| {
      state.backup = Some(Backup {
         window: Window { tag, root, mounted },
         text:   String::new(),
      });
   });
   Ok(())
}

fn export_json() -> Result<String, String> {
   store("export-settings", "{}")?
      .get("json")
      .and_then(|json| json.text())
      .ok_or_else(|| "the plugin store sent no backup".to_owned())
}

async fn export_backup(to_clipboard: bool) {
   let json = match export_json() {
      Ok(json) => json,
      Err(err) => {
         bad(&format!("Couldn't export: {err}"));
         return;
      },
   };
   if to_clipboard {
      copy(&json);
      good("Settings backup copied.");
      return;
   }
   let name = format!("cindercord-settings-backup-{}.json", date(now() / 1000));
   match save(name, json.into_bytes()).await {
      Ok(path) => good(&format!("Saved to {path}")),
      Err(err) => bad(&format!("Couldn't save the backup: {err}")),
   }
}

async fn import_backup() {
   let Some(pasted) = STATE.with_borrow(|state| {
      state
         .backup
         .as_ref()
         .map(|backup| backup.text.trim().to_owned())
   }) else {
      return;
   };
   if pasted.is_empty() {
      bad("Paste the text of a backup file first");
      return;
   }
   if Value::parse(&pasted).is_none_or(|value| value.kind() != JsonKind::Object) {
      bad("That isn't a settings backup. Paste the whole file.");
      return;
   }
   let picked = choose(
      Some("Import these settings?".to_owned()),
      Some("This replaces your current plugin switches and settings with the backup's.".to_owned()),
      vec![
         Choice {
            label:  "Import".to_owned(),
            icon:   None,
            danger: true,
         },
         Choice {
            label:  "Cancel".to_owned(),
            icon:   None,
            danger: false,
         },
      ],
   )
   .await;
   if picked != Some(0) {
      return;
   }
   match store(
      "import-settings",
      &format!("{{\"json\":{}}}", json_string(&pasted)),
   ) {
      Ok(answer) => {
         let restored = answer.get("plugins").map_or(0, |plugins| {
            plugins
               .items()
               .len()
               .max(plugins.unsigned().unwrap_or(0) as usize)
         });
         let missing = texts(answer.get("missing"));
         if answer.kind() == JsonKind::Null {
            tell(
               "Importing settings, this takes a moment",
               ToastKind::Message,
            );
         } else {
            let mut told = format!("Imported settings for {restored} plugins");
            if !missing.is_empty() {
               told.push_str(&format!(". Not installed, skipped: {}", missing.join(", ")));
            }
            if answer.get("presetsFailed").and_then(|failed| failed.boolean()) == Some(true) {
               bad(&format!("{told}. Some presets in it couldn't be saved"));
            } else {
               good(&told);
            }
         }
         refresh_manager();
      },
      Err(err) => bad(&format!("Couldn't import: {err}")),
   }
}

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------

fn define_settings(embedded: bool) {
   define_page(&[
      Field {
         key:         MANAGE.to_owned(),
         title:       "Manage presets".to_owned(),
         description: Some(
            "Save, apply, rename, delete, export and import presets of which plugins are on and \
             how they are set"
               .to_owned(),
         ),
         kind:        if embedded {
            FieldKind::Notice(false)
         } else {
            FieldKind::Basic(Kind::Button(None))
         },
      },
      Field {
         key:         "backup".to_owned(),
         title:       "Backup & Restore".to_owned(),
         description: Some("Export all your settings to a file, or restore a backup".to_owned()),
         kind:        FieldKind::Basic(Kind::Button(None)),
      },
   ]);
}

/// Forgets a page or dialog the user closed.
fn dismissed(tag: u32) {
   let gone = STATE.with_borrow_mut(|state| {
      let mut gone = Vec::new();
      if state
         .manager
         .as_ref()
         .is_some_and(|manager| manager.window.tag == tag)
      {
         gone.push(state.manager.take().map(|manager| manager.window.mounted));
      }
      if state
         .backup
         .as_ref()
         .is_some_and(|backup| backup.window.tag == tag)
      {
         gone.push(state.backup.take().map(|backup| backup.window.mounted));
      }
      if state
         .dialog
         .as_ref()
         .is_some_and(|(window, _)| window.tag == tag)
      {
         gone.push(state.dialog.take().map(|(window, _)| window.mounted));
      }
      gone
   });
   drop(gone);
}

async fn row_action(tag: u32) {
   let index = ((tag - TAG_ROWS) / 4) as usize;
   let Some(preset) = preset_at(index) else {
      return;
   };
   let result = match (tag - TAG_ROWS) % 4 {
      0 => preview(&preset),
      1 => export(&preset),
      2 => open_rename(&preset.name).map_err(surface_error),
      _ => {
         delete(preset.name).await;
         Ok(())
      },
   };
   if let Err(err) = result {
      bad(&format!("Couldn't do that: {err}"));
   }
}

struct PluginPresets;

#[sunbird_sdk::plugin(
   grants: [surfaces, plugins, files],
   platform: "desktop",
   description: "Save which plugins are on, with their settings, as named presets. Switch between them, share them with private settings left out, and back up all your settings",
   version: "1.0.3",
   min_sunbird: "2026.12.24.0100",
   author: "Cindercord",
)]
impl Plugin for PluginPresets {
   async fn init() -> Result<(), String> {
      let embedded = match open_manager(false) {
         Ok(()) => true,
         Err(err) => {
            write(
               Level::Info,
               &format!("no presets on the settings page: {}", err.name()),
            );
            false
         },
      };
      define_settings(embedded);
      // Keeps how many plugins are on up to date.
      match listen(
         TAG_PLUGINS,
         Surface::PluginStore.name(),
         PluginStoreKind::PluginsChanged.name(),
         "null",
      ) {
         Ok(listener) => STATE.with_borrow_mut(|state| state.plugins = Some(listener)),
         Err(err) => write(Level::Info, &format!("no plugin changes: {}", err.name())),
      }
      Ok(())
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, _payload: String) {
      STATE.with_borrow(|state| {
         if let Some(manager) = &state.manager {
            let _ = manager.counts.update_label(&counts());
         }
      });
   }

   async fn setting_pressed(key: String) {
      let result = match key.as_str() {
         MANAGE => open_manager(true).map_err(surface_error),
         "backup" => open_backup().map_err(surface_error),
         _ => Ok(()),
      };
      if let Err(err) = result {
         bad(&format!("Couldn't open it: {err}"));
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (_, Event::Dismissed) => dismissed(tag),
         (TAG_NAME, Event::Input(name)) => typed_name(name),
         (TAG_NAME, Event::Submit(name)) => {
            typed_name(name);
            save_current();
         },
         (TAG_SAVE, Event::Press) => save_current(),
         (TAG_IMPORT, Event::Press) => {
            if let Err(err) = open_import() {
               bad(&format!("Couldn't open import: {}", surface_error(err)));
            }
         },
         (TAG_RETRY, Event::Press) => refresh_manager(),
         (TAG_RESTART, Event::Press) => {
            if let Err(err) = restart() {
               write(Level::Warn, &format!("restarting: {err:?}"));
               bad("Couldn't restart Discord");
            }
         },
         (TAG_CANCEL, Event::Press) => close_dialog(),
         (TAG_APPLY, Event::Press) => {
            let name = STATE.with_borrow(|state| {
               match state.dialog.as_ref() {
                  Some((_, Open::Apply(name))) => Some(name.clone()),
                  _ => None,
               }
            });
            if let Some(name) = name {
               apply(&name).await;
            }
         },
         (TAG_SAVE_FILE, Event::Press) => save_export().await,
         (TAG_COPY_CODE, Event::Press) => copy_export(),
         (TAG_PASTE, Event::Input(value) | Event::Submit(value)) => pasted(value),
         (TAG_CHOOSE, Event::Press) => choose_file().await,
         (TAG_SAVE_IMPORT, Event::Press) => save_import(),
         (TAG_RENAME_TEXT, Event::Input(value)) => typed_rename(value),
         (TAG_RENAME_TEXT, Event::Submit(value)) => {
            typed_rename(value);
            rename();
         },
         (TAG_RENAME_SAVE, Event::Press) => rename(),
         (TAG_BACKUP_TEXT, Event::Input(value) | Event::Submit(value)) => {
            STATE.with_borrow_mut(|state| {
               if let Some(backup) = state.backup.as_mut() {
                  backup.text = value;
               }
            });
         },
         (TAG_BACKUP_IMPORT, Event::Press) => import_backup().await,
         (TAG_BACKUP_EXPORT, Event::Press) => export_backup(false).await,
         (TAG_BACKUP_COPY, Event::Press) => export_backup(true).await,
         (tag, Event::Press) if tag >= TAG_ROWS => row_action(tag).await,
         _ => {},
      }
   }
}
