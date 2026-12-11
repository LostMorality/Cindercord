//! Questify's alerts: a notification and an alert sound when a quest completes, when new quests
//! show up and when new excluded quests show up, each sound with its own volume and a preview
//! button, plus hiding quests from the quests page.

use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      now,
   },
   json::{
      Kind as JsonKind,
      Value,
   },
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Choice,
      Kind,
      Select,
      Spec,
      SwitchSpec,
      Value as Setting,
   },
   storage,
   surfaces::call,
   ui::notify,
};

/// The gateway event Discord sends when a quest's progress changes.
const STATUS_UPDATE: &str = "QUESTS_USER_STATUS_UPDATE";
/// How long after `completed_at` a status update still counts as the quest completing.
const COMPLETED_WITHIN_MS: u64 = 5_000;
/// The sound select's value for no sound.
const NO_SOUND: &str = "none";

const HIDE: &str = "hide";
const TAG_CLAIMED: u32 = 1;
const CLAIMED_PATH: &str = "/quests/@me/claimed";
/// The setting before the alerts were split, read when a split switch was never set.
const LEGACY_NOTIFY: &str = "notify";

/// One of the three alerts and its settings keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Alert {
   Completed,
   New,
   Excluded,
}

impl Alert {
   const ALL: [Self; 3] = [Self::Completed, Self::New, Self::Excluded];

   const fn notify_key(self) -> &'static str {
      match self {
         Self::Completed => "notifyOnQuestComplete",
         Self::New => "notifyOnNewQuests",
         Self::Excluded => "notifyOnNewExcludedQuests",
      }
   }

   const fn sound_key(self) -> &'static str {
      match self {
         Self::Completed => "questCompletedAlertSound",
         Self::New => "newQuestAlertSound",
         Self::Excluded => "newExcludedQuestAlertSound",
      }
   }

   const fn volume_key(self) -> &'static str {
      match self {
         Self::Completed => "questCompletedAlertVolume",
         Self::New => "newQuestAlertVolume",
         Self::Excluded => "newExcludedQuestAlertVolume",
      }
   }

   const fn preview_key(self) -> &'static str {
      match self {
         Self::Completed => "questCompletedAlertPreview",
         Self::New => "newQuestAlertPreview",
         Self::Excluded => "newExcludedQuestAlertPreview",
      }
   }

   const fn default_notify(self) -> bool {
      !matches!(self, Self::Excluded)
   }

   const fn default_sound(self) -> &'static str {
      match self {
         Self::Completed => "bop_message1",
         Self::New => "discodo",
         Self::Excluded => NO_SOUND,
      }
   }

   fn from_preview_key(key: &str) -> Option<Self> {
      Self::ALL.into_iter().find(|alert| alert.preview_key() == key)
   }

   /// The notification switch, falling back to the old single switch when it was turned off.
   fn notifies(self) -> bool {
      match settings::get(self.notify_key()) {
         Setting::Switch(on) => on,
         _ if self != Self::Excluded && matches!(settings::get(LEGACY_NOTIFY), Setting::Switch(false)) => false,
         _ => self.default_notify(),
      }
   }

   /// The picked sound, or `None` for no sound.
   fn sound(self) -> Option<String> {
      let sound = match settings::get(self.sound_key()) {
         Setting::Text(sound) => sound,
         _ => self.default_sound().to_owned(),
      };
      let sound = sound.trim();
      (!sound.is_empty() && sound != NO_SOUND).then(|| sound.to_owned())
   }

   /// The volume, 0 to 100.
   fn volume(self) -> f64 {
      match settings::get(self.volume_key()) {
         Setting::Number(volume) if volume.is_finite() => volume.clamp(0.0, 100.0),
         Setting::Text(text) => text.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map_or(100.0, |v| v.clamp(0.0, 100.0)),
         _ => 100.0,
      }
   }

   /// Plays the alert's sound, when one is picked, and returns the audio surface's id for it.
   fn play(self) -> Option<u64> {
      let sound = self.sound()?;
      let args = format!("{{\"sound\":{},\"volume\":{}}}", json_string(&sound), self.volume());
      match call("audio", "play", &args) {
         Ok(answer) => Value::parse(&answer).and_then(|answer| answer.get("id")?.unsigned()),
         Err(err) => {
            write(Level::Warn, &format!("alert sound {sound} didn't play: {}", err.name()));
            None
         },
      }
   }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hide {
   None,
   Claimed,
   All,
}

fn hide() -> Hide {
   match settings::get(HIDE) {
      Setting::Text(value) if value == "claimed" => Hide::Claimed,
      Setting::Text(value) if value == "all" => Hide::All,
      _ => Hide::None,
   }
}

/// Quest ids already seen, already counted as completed, and excluded ids already seen.
#[derive(Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Known {
   seen:     Vec<String>,
   ready:    Vec<String>,
   excluded: Option<Vec<String>>,
}

thread_local! {
   static HOOKS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
   static STATUS: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   /// The preview playing from the settings page: its alert and the audio surface's id.
   static PREVIEW: Cell<Option<(Alert, u64)>> = const { Cell::new(None) };
}

fn json_string(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         ch if u32::from(ch) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

fn field(value: &Value, path: &[&str]) -> Option<Value> {
   let (first, rest) = path.split_first()?;
   let next = value.get(first)?;
   if rest.is_empty() {
      Some(next)
   } else {
      field(&next, rest)
   }
}

fn text(value: &Value, path: &[&str]) -> Option<String> {
   field(value, path)?.text().filter(|text| !text.is_empty())
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let yoe = year - era * 400;
   let mp = (month + 9) % 12;
   let doy = (153 * mp + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

/// Milliseconds since the epoch of an ISO 8601 time like
/// `2026-12-11T10:00:00.000000+00:00`.
fn parse_iso(text: &str) -> Option<u64> {
   let num = |range: std::ops::Range<usize>| -> Option<i64> {
      let part = text.get(range)?;
      part.bytes().all(|byte| byte.is_ascii_digit()).then(|| part.parse().ok())?
   };
   let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
   let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
   let mut rest = text.get(19..)?;
   if let Some(fraction) = rest.strip_prefix('.') {
      let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
      rest = &fraction[digits..];
   }
   let offset = match rest.as_bytes().first() {
      None | Some(b'Z' | b'z') => 0,
      Some(sign @ (b'+' | b'-')) => {
         let hours: i64 = rest.get(1..3)?.parse().ok()?;
         let minutes: i64 = rest.get(4..6).or_else(|| rest.get(3..5))?.parse().ok()?;
         let total = (hours * 60 + minutes) * 60;
         if *sign == b'-' { -total } else { total }
      },
      _ => return None,
   };
   let seconds =
      days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
   u64::try_from(seconds).ok()?.checked_mul(1000)
}

/// The quest's name as the original shows it: upper case, without a trailing "QUEST".
fn normalize_name(name: &str) -> String {
   let upper = name.trim().to_uppercase();
   match upper.strip_suffix("QUEST") {
      Some(stripped) => stripped.trim().to_owned(),
      None => upper,
   }
}

fn names_key(me: u64) -> String {
   format!("names:{me}")
}

/// Remembers the names of the quests in a response, so a completion can name its quest.
fn remember_names(quests: &[Value], me: u64) {
   let entries = quests
      .iter()
      .filter_map(|quest| {
         let id = text(quest, &["id"])?;
         let name = text(quest, &["config", "messages", "quest_name"])?;
         Some(format!("{}:{}", json_string(&id), json_string(&name)))
      })
      .collect::<Vec<_>>();
   if !entries.is_empty() {
      let _ = storage::set(&names_key(me), &format!("{{{}}}", entries.join(",")));
   }
}

fn quest_name(id: &str, me: u64) -> Option<String> {
   let names = Value::parse(&storage::get(&names_key(me))?)?;
   names.get(id)?.text()
}

fn known_key(me: u64) -> String {
   format!("known:{me}")
}

fn load_known(me: u64) -> Option<Known> {
   storage::get(&known_key(me)).and_then(|json| Known::parse(&json))
}

fn save_known(me: u64, known: &Known) {
   let _ = storage::set(&known_key(me), &known.to_json());
}

fn notify_completed(name: &str) {
   notify(
      "Quest Completed!",
      Some(&format!("The {} Quest has completed.", normalize_name(name))),
      false,
   );
}

fn notify_new(quests: &[(String, String)], excluded: bool) {
   let (title, body) = match quests {
      [] => return,
      [(id, name)] if excluded => {
         (
            "New Excluded Quest Detected!",
            format!("The excluded {} Quest was detected. ID: {id}", normalize_name(name)),
         )
      },
      [(_, name)] => ("New Quest Detected!", format!("The {} Quest is now available.", normalize_name(name))),
      many if excluded => {
         (
            "New Excluded Quests Detected!",
            format!(
               "{} new excluded Quests were detected. Check the console for their Quest IDs.",
               many.len()
            ),
         )
      },
      many => ("New Quests Detected!", format!("{} new Quests are now available.", many.len())),
   };
   if excluded {
      let ids = quests.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
      write(Level::Info, &format!("new excluded quests: {}", ids.join(", ")));
   }
   notify(title, Some(&body), false);
}

/// The id and name of an `excluded_quests` entry, which is either an id or a quest object.
fn excluded_entry(entry: &Value) -> Option<(String, String)> {
   if entry.kind() == JsonKind::Text {
      let id = entry.text().filter(|id| !id.is_empty())?;
      return Some((id.clone(), id));
   }
   let id = text(entry, &["id"]).or_else(|| text(entry, &["quest_id"]))?;
   let name = text(entry, &["config", "messages", "quest_name"]).unwrap_or_else(|| id.clone());
   Some((id, name))
}

/// Compares a quests response with the last one: new quests and new excluded quests get their
/// alerts, and completions get theirs when the gateway event isn't in this build. The first
/// response only records what is there, as the original stays quiet on first load.
fn announce(quests: &[Value], excluded: Option<&[Value]>, me: u64) {
   // An empty list would forget every quest and announce them all next time.
   if quests.is_empty() {
      return;
   }
   remember_names(quests, me);
   let stored = load_known(me);
   let first = stored.is_none();
   let known = stored.unwrap_or_default();
   let gateway = STATUS.with_borrow(Option::is_some);
   let mut current = Known::default();
   let mut new = Vec::new();
   let mut completed = Vec::new();
   for quest in quests {
      let Some(id) = text(quest, &["id"]) else {
         continue;
      };
      let name = text(quest, &["config", "messages", "quest_name"]).unwrap_or_else(|| id.clone());
      let done = text(quest, &["user_status", "completed_at"]).is_some();
      let claimed = text(quest, &["user_status", "claimed_at"]).is_some();
      if !known.seen.contains(&id) {
         new.push((id.clone(), name.clone()));
      }
      if done {
         if !gateway && !claimed && !known.ready.contains(&id) && known.seen.contains(&id) {
            completed.push(name);
         }
         current.ready.push(id.clone());
      }
      current.seen.push(id);
   }
   // Completions the gateway already counted stay counted while Discord's list catches up.
   for id in &known.ready {
      if !current.ready.contains(id) && current.seen.contains(id) {
         current.ready.push(id.clone());
      }
   }
   let mut new_excluded = Vec::new();
   match excluded {
      Some(entries) => {
         let before = known.excluded.as_deref();
         let mut ids = Vec::with_capacity(entries.len());
         for (id, name) in entries.iter().filter_map(excluded_entry) {
            if before.is_some_and(|before| !before.contains(&id)) {
               new_excluded.push((id.clone(), name));
            }
            ids.push(id);
         }
         current.excluded = Some(ids);
      },
      None => current.excluded = known.excluded,
   }
   save_known(me, &current);
   if first {
      return;
   }
   if !new.is_empty() {
      Alert::New.play();
      if Alert::New.notifies() {
         notify_new(&new, false);
      }
   }
   if !new_excluded.is_empty() {
      Alert::Excluded.play();
      if Alert::Excluded.notifies() {
         notify_new(&new_excluded, true);
      }
   }
   for name in completed {
      if Alert::Completed.notifies() {
         notify_completed(&name);
      }
      Alert::Completed.play();
   }
}

/// A quest's progress changed: when it completed in the last five seconds, isn't claimed, was
/// not counted yet and is a quest we know, it gets the completion alert.
fn status_update(payload: &Payload) {
   let json = payload.json();
   let status = json.get("user_status").unwrap_or(json);
   let Some(id) = text(&status, &["quest_id"]) else {
      return;
   };
   if text(&status, &["claimed_at"]).is_some() {
      return;
   }
   let Some(completed_at) = text(&status, &["completed_at"]).and_then(|at| parse_iso(&at)) else {
      return;
   };
   if now().saturating_sub(completed_at) > COMPLETED_WITHIN_MS {
      return;
   }
   let Some(me) = current_user() else {
      return;
   };
   let Some(mut known) = load_known(me) else {
      return;
   };
   if known.ready.contains(&id) {
      return;
   }
   let Some(name) = quest_name(&id, me) else {
      return;
   };
   known.ready.push(id);
   save_known(me, &known);
   if Alert::Completed.notifies() {
      notify_completed(&name);
   }
   Alert::Completed.play();
}

/// Discord's sound names for the sound selects, with the defaults kept when the list can't load.
fn sound_choices() -> Vec<Choice> {
   let mut names = call("audio", "sounds", "{}")
      .ok()
      .and_then(|answer| Value::parse(&answer))
      .map(|list| list.items().iter().filter_map(Value::text).collect::<Vec<_>>())
      .unwrap_or_default();
   for alert in Alert::ALL {
      let sound = alert.default_sound();
      if sound != NO_SOUND && !names.iter().any(|name| name == sound) {
         names.push(sound.to_owned());
      }
   }
   names.sort();
   names.dedup();
   std::iter::once(Choice {
      value: NO_SOUND.to_owned(),
      label: "None".to_owned(),
   })
   .chain(names.into_iter().map(|name| {
      Choice {
         label: name.replace(['_', '-'], " "),
         value: name,
      }
   }))
   .collect()
}

fn define_settings() {
   let sounds = sound_choices();
   let mut specs = Vec::with_capacity(13);
   let texts = [
      (
         Alert::Completed,
         "Notify on quest completion",
         "Show a notification when a quest completes",
         "Quest completed sound",
         "The sound played when a quest completes",
      ),
      (
         Alert::New,
         "Notify on new quests",
         "Show a notification when new quests show up",
         "New quest sound",
         "The sound played when new quests show up",
      ),
      (
         Alert::Excluded,
         "Notify on new excluded quests",
         "Show a notification when new excluded quests show up",
         "New excluded quest sound",
         "The sound played when new excluded quests show up",
      ),
   ];
   for (alert, notify_title, notify_description, sound_title, sound_description) in texts {
      specs.push(Spec {
         key:         alert.notify_key().to_owned(),
         title:       notify_title.to_owned(),
         description: Some(notify_description.to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: alert.default_notify(),
            holds:   None,
         }),
      });
      specs.push(Spec {
         key:         alert.sound_key().to_owned(),
         title:       sound_title.to_owned(),
         description: Some(sound_description.to_owned()),
         kind:        Kind::Select(Select {
            options: sounds.clone(),
            default: alert.default_sound().to_owned(),
         }),
      });
      specs.push(Spec {
         key:         alert.volume_key().to_owned(),
         title:       "Volume".to_owned(),
         description: Some(format!("How loud the {} plays, 0 to 100", sound_title.to_lowercase())),
         kind:        Kind::Number(100.0),
      });
      specs.push(Spec {
         key:         alert.preview_key().to_owned(),
         title:       "Preview".to_owned(),
         description: Some(format!("Plays the {}, press again to stop it", sound_title.to_lowercase())),
         kind:        Kind::Button(None),
      });
   }
   specs.push(Spec {
      key:         HIDE.to_owned(),
      title:       "Hide".to_owned(),
      description: Some("Quests to leave off the quests page".to_owned()),
      kind:        Kind::Select(Select {
         options: [("none", "None"), ("claimed", "Claimed quests"), ("all", "All quests")]
            .into_iter()
            .map(|(value, label)| {
               Choice {
                  value: value.to_owned(),
                  label: label.to_owned(),
               }
            })
            .collect(),
         default: "none".to_owned(),
      }),
   });
   settings::define(&specs);
}

/// Whether audio id `id` still plays.
fn playing(id: u64) -> bool {
   call("audio", "status", &format!("{{\"id\":{id}}}"))
      .ok()
      .and_then(|answer| Value::parse(&answer))
      .and_then(|status| status.get("ended")?.boolean())
      .is_some_and(|ended| !ended)
}

fn stop_preview() {
   if let Some((_, id)) = PREVIEW.take() {
      let _ = call("audio", "stop", &format!("{{\"id\":{id}}}"));
   }
}

/// A preview button: plays that alert's sound, or stops it when it is the one still playing.
fn preview(alert: Alert) {
   let again = PREVIEW.get().is_some_and(|(playing_alert, id)| playing_alert == alert && playing(id));
   stop_preview();
   if again {
      return;
   }
   if alert.sound().is_none() {
      notify("No sound picked", Some("Pick a sound to preview it"), false);
      return;
   }
   if let Some(id) = alert.play() {
      PREVIEW.set(Some((alert, id)));
   }
}

struct Questify;

#[sunbird_sdk::plugin(
   grants: [discord_write, gateway, surfaces],
   description: "Notifies you of finished and new quests with alert sounds, and hides the ones you don't want",
   version: "0.2.1",
   author: "Glitxh, based on Equicord's Questify by Etorix",
)]
impl Plugin for Questify {
   async fn init() -> Result<(), String> {
      define_settings();
      let hook = intercept_responses(0, &Route {
         method:   Some(Method::Get),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/quests/@me".to_owned(),
            suffix: Some("/@me".to_owned()),
         }),
      });
      let claimed = intercept_responses(TAG_CLAIMED, &Route {
         method:   Some(Method::Get),
         endpoint: Endpoint::Path(Pattern {
            prefix: CLAIMED_PATH.to_owned(),
            suffix: Some("/claimed".to_owned()),
         }),
      });
      HOOKS.set(vec![hook, claimed]);
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      match subscribe(0, STATUS_UPDATE, all) {
         Ok(subscription) => STATUS.set(Some(subscription)),
         Err(err) => {
            write(
               Level::Info,
               &format!("{STATUS_UPDATE} unavailable ({}), completions come from the quests list", err.name()),
            );
         },
      }
      Ok(())
   }

   async fn setting_pressed(key: String) {
      if let Some(alert) = Alert::from_preview_key(&key) {
         preview(alert);
      }
   }

   async fn setting_changed(key: String, _value: Setting) {
      if PREVIEW.get().is_some_and(|(alert, _)| alert.sound_key() == key || alert.volume_key() == key) {
         stop_preview();
      }
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      status_update(payload);
   }

   async fn discord_rewrite_response(
      tag: u32,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if !(200..300).contains(&status) {
         return None;
      }
      let json = body.json()?;
      if tag == TAG_CLAIMED {
         if hide() == Hide::None {
            return None;
         }
         if json.get("quests").is_some() {
            json.set("quests", "[]");
            return None;
         }
         return (json.kind() == JsonKind::Array).then(|| {
            Response {
               status,
               body: "[]".to_owned(),
            }
         });
      }
      let quests = json.get("quests")?.items();
      let excluded = json.get("excluded_quests").map(|list| list.items());
      if let Some(me) = current_user() {
         announce(&quests, excluded.as_deref(), me);
      }
      let kept = match hide() {
         Hide::None => return None,
         Hide::Claimed => {
            quests
               .iter()
               .filter(|quest| text(quest, &["user_status", "claimed_at"]).is_none())
               .map(Value::to_text)
               .collect::<Vec<_>>()
         },
         Hide::All => Vec::new(),
      };
      json.set("quests", &format!("[{}]", kept.join(",")));
      None
   }
}
