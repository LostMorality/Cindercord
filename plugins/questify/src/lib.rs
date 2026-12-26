//! Questify, a port of Equicord's: a quest button in the server list, alerts for finished and new
//! quests, and the quests page in the order you want without the quests you don't.

mod alert;
mod page;
mod quest;
mod tiles;

use std::cell::{
   Cell,
   RefCell,
};

use alert::{
   Alert,
   clicked,
   json_string,
   notify_completed,
   notify_new,
};
use page::Action;
use tiles::Picked;
use quest::{
   Quest,
   Status,
   arrange,
   field,
   parse_iso,
   text,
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
      get,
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
      defer,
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
   settings::{
      self,
      Value as Setting,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      hide,
   },
   ui::{
      Choice as DialogChoice,
      choose,
      notify,
      open_url,
   },
};
use sunbird_sdk::{
   MenusKind,
   MenusOp,
   NoticesKind,
   SettingsPagesOp,
   Surface,
};

/// The gateway event Discord sends when a quest's progress changes.
const STATUS_UPDATE: &str = "QUESTS_USER_STATUS_UPDATE";
/// How long after `completed_at` a status update still counts as the quest completing.
const COMPLETED_WITHIN_MS: u64 = 5_000;
const QUESTS_PATH: &str = "/quests/@me";
const TAG_QUESTS: u32 = 0;
const TAG_CLAIMED: u32 = 1;
const TAG_DECISION: u32 = 2;
const TAG_PROFILE: u32 = 3;
/// The page Discord shows its quests on.
const QUEST_HOME: &str = "discord://-/quest-home";
/// The server list button's id and its menu's.
const BUTTON: &str = "quests";
/// The user agreed to turning everything off.
const AGREED: &str = "agreedToDisable";
/// Discord asks for the quests itself when it starts, so the first look waits for that.
const FIRST_LOOK_MS: u32 = 30_000;
const LOOK_MS: u32 = 60_000;
/// The regular look and the lookup of new excluded quests, as deferred work.
const TASK_LOOK: u32 = 0;
const TASK_EXCLUDED: u32 = 1;
/// The surface events that are not the server list button's.
const TAG_PINS: u32 = 1;
const TAG_NOTICES: u32 = 2;
/// How long the original waits between two excluded quests.
const EXCLUDED_WAIT_MS: u32 = 1_000;
/// The Quests row in the DM list.
const QUESTS_ROW: &str = "dm.quests";
/// Discord's own answer when there is nothing to promote.
const NO_CREATIVE: &str = r#"{"creative_type":4,"creative_content":{"ad_content_id":"0"},"starts_at":null,"ends_at":null}"#;
/// The badges for finishing a quest and for having had Orbs.
const QUEST_BADGES: [&str; 2] = ["quest_completed", "orb_profile_badge"];
const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" d="M7.5 21.7a8.95 8.95 0 0 1 9 0 1 1 0 0 0 1-1.73c-.6-.35-1.24-.64-1.9-.87.54-.3 1.05-.65 1.52-1.07a3.98 3.98 0 0 0 5.49-1.8.77.77 0 0 0-.24-.95 3.98 3.98 0 0 0-2.02-.76A4 4 0 0 0 23 10.47a.76.76 0 0 0-.71-.71 4.06 4.06 0 0 0-1.6.22 3.99 3.99 0 0 0 .54-5.35.77.77 0 0 0-.95-.24c-.75.36-1.37.95-1.77 1.67V6a4 4 0 0 0-4.9-3.9.77.77 0 0 0-.6.72 4 4 0 0 0 3.7 4.17c.89 1.3 1.3 2.95 1.3 4.51 0 3.66-2.75 6.5-6 6.5s-6-2.84-6-6.5c0-1.56.41-3.21 1.3-4.51A4 4 0 0 0 11 2.82a.77.77 0 0 0-.6-.72 4.01 4.01 0 0 0-4.9 3.96A4.02 4.02 0 0 0 3.73 4.4a.77.77 0 0 0-.95.24 3.98 3.98 0 0 0 .55 5.35 4 4 0 0 0-1.6-.22.76.76 0 0 0-.72.71l-.01.28a4 4 0 0 0 2.65 3.77c-.75.06-1.45.33-2.02.76-.3.22-.4.62-.24.95a4 4 0 0 0 5.49 1.8c.47.42.98.78 1.53 1.07-.67.23-1.3.52-1.91.87a1 1 0 1 0 1 1.73Z"/></svg>"##;

/// Quest ids already seen, already counted as completed, and excluded ids already seen.
#[derive(Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Known {
   seen:     Vec<String>,
   ready:    Vec<String>,
   excluded: Option<Vec<String>>,
}

/// The ids of the quests the user ignores.
#[derive(Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Ignored {
   ids: Vec<String>,
}

/// A quest Discord leaves out of the list, by the region or platform. It comes as an id or as a
/// whole quest.
struct Excluded {
   id:    String,
   name:  String,
   quest: Option<Quest>,
}

thread_local! {
   static HOOKS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
   static STATUS: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   static PRESSES: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static CLICKS: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// The preview playing from the settings page: its alert and the audio surface's id.
   static PREVIEW: Cell<Option<(Alert, u64)>> = const { Cell::new(None) };
   /// The quests as Discord last sent them.
   static QUESTS: RefCell<Vec<Quest>> = const { RefCell::new(Vec::new()) };
   /// When the quests were last asked for, by Discord or by the plugin.
   static LOOKED: Cell<u64> = const { Cell::new(0) };
   /// New excluded quests that came as an id alone, with the named ones they came with.
   static UNNAMED: RefCell<Vec<(String, Option<String>)>> = const { RefCell::new(Vec::new()) };
   /// Hides the Quests row while everything is off.
   static ROW: RefCell<Option<Held>> = const { RefCell::new(None) };
   /// What the button was last given.
   static BUTTON_NOW: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn names_key(me: u64) -> String {
   format!("names:{me}")
}

/// Remembers the names of the quests in a response, so a completion can name its quest.
fn remember_names(quests: &[Quest], me: u64) {
   let entries = quests
      .iter()
      .map(|quest| format!("{}:{}", json_string(&quest.id), json_string(&quest.name)))
      .collect::<Vec<_>>();
   let _ = storage::set(&names_key(me), &format!("{{{}}}", entries.join(",")));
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

fn ignored_key(me: u64) -> String {
   format!("ignored:{me}")
}

fn load_ignored() -> Vec<String> {
   current_user()
      .and_then(|me| Ignored::parse(&storage::get(&ignored_key(me))?))
      .unwrap_or_default()
      .ids
}

fn save_ignored(ids: Vec<String>) {
   if let Some(me) = current_user() {
      let _ = storage::set(&ignored_key(me), &Ignored { ids }.to_json());
   }
}

impl Excluded {
   fn parse(entry: &Value) -> Option<Self> {
      if entry.kind() == JsonKind::Text {
         let id = entry.text().filter(|id| !id.is_empty())?;
         return Some(Self {
            name: id.clone(),
            id,
            quest: None,
         });
      }
      if entry.get("config").is_some()
         && let Some(quest) = Quest::parse(entry)
      {
         return Some(Self {
            id:    quest.id.clone(),
            name:  quest.name.clone(),
            quest: Some(quest),
         });
      }
      let id = text(entry, &["id"]).or_else(|| text(entry, &["quest_id"]))?;
      Some(Self {
         name: id.clone(),
         id,
         quest: None,
      })
   }
}

/// What a quest has to pass to count on the button and to be announced.
struct Rules {
   hide:    quest::Filter,
   quiet:   quest::Filter,
   groups:  [quest::Group; 4],
   ignored: Vec<String>,
   now:     u64,
}

impl Rules {
   fn load() -> Self {
      Self {
         hide:    page::hide_filter(),
         quiet:   page::quiet_filter(),
         groups:  page::groups(),
         ignored: load_ignored(),
         now:     now(),
      }
   }

   /// Whether the quest is left off the quests page.
   fn hides(&self, quest: &Quest) -> bool {
      let status = quest.status(&self.ignored, self.now);
      self
         .groups
         .iter()
         .any(|group| group.hidden && group.status == status)
         || self.hide.matches(quest)
   }

   /// Whether the quest is open, not ignored and wanted on the button.
   fn counts(&self, quest: &Quest) -> bool {
      quest.status(&self.ignored, self.now) == Status::Unclaimed
         && !self.hides(quest)
         && !self.quiet.matches(quest)
   }

   /// Whether a new quest gets no alert.
   fn silences(&self, quest: &Quest) -> bool {
      self.ignored.contains(&quest.id) || self.hides(quest) || self.quiet.matches(quest)
   }

   /// Whether "Mark All Ignored" takes the quest.
   fn ignorable(&self, quest: &Quest) -> bool {
      quest.status(&self.ignored, self.now) == Status::Unclaimed && !self.hides(quest)
   }
}

/// Compares a quests response with the last one: new quests and new excluded quests get their
/// alerts, and completions get theirs when the gateway event isn't in this build. The first
/// response only records what is there, as the original stays quiet on first load.
fn announce(quests: &[Quest], excluded: Option<&[Excluded]>, me: u64, rules: &Rules) {
   // An empty list would forget every quest and announce them all next time.
   if quests.is_empty() {
      return;
   }
   remember_names(quests, me);
   let stored = load_known(me);
   let quiet = stored.is_none() || page::everything_disabled();
   let known = stored.unwrap_or_default();
   let gateway = STATUS.with_borrow(Option::is_some);
   let mut current = Known::default();
   let mut new = Vec::new();
   let mut completed = Vec::new();
   for quest in quests {
      let seen = known.seen.contains(&quest.id);
      if !seen && !rules.silences(quest) {
         new.push((quest.id.clone(), quest.name.clone()));
      }
      if quest.completed {
         if !gateway && !quest.claimed && seen && !known.ready.contains(&quest.id) {
            completed.push(quest);
         }
         current.ready.push(quest.id.clone());
      }
      current.seen.push(quest.id.clone());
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
         if let Some(before) = &known.excluded {
            new_excluded.extend(
               entries
                  .iter()
                  .filter(|entry| {
                     !before.contains(&entry.id)
                        && !entry.quest.as_ref().is_some_and(|quest| rules.silences(quest))
                  })
                  .map(|entry| {
                     let name = entry.quest.is_some().then(|| entry.name.clone());
                     (entry.id.clone(), name)
                  }),
            );
         }
         current.excluded = Some(entries.iter().map(|entry| entry.id.clone()).collect());
      },
      None => current.excluded = known.excluded,
   }
   save_known(me, &current);
   if quiet {
      return;
   }
   if !new.is_empty() {
      Alert::New.play();
      if Alert::New.notifies() {
         notify_new(&new, false);
      }
   }
   if !new_excluded.is_empty() && (Alert::Excluded.notifies() || Alert::Excluded.sound().is_some())
   {
      let named = new_excluded
         .iter()
         .map(|(id, name)| Some((id.clone(), name.clone()?)))
         .collect::<Option<Vec<_>>>();
      if let Some(named) = named {
         announce_excluded(&named);
      } else {
         UNNAMED.with_borrow_mut(|unnamed| unnamed.append(&mut new_excluded));
         defer(TASK_EXCLUDED, 0);
      }
   }
   for quest in completed {
      if Alert::Completed.notifies() {
         notify_completed(&quest.id, &quest.name);
      }
      Alert::Completed.play();
   }
}

fn announce_excluded(quests: &[(String, String)]) {
   if quests.is_empty() {
      return;
   }
   Alert::Excluded.play();
   if Alert::Excluded.notifies() {
      notify_new(quests, true);
   }
}

/// One quest by its id, for those Discord only gives the id of.
async fn quest_by_id(id: &str) -> Option<Quest> {
   if !id.bytes().all(|byte| byte.is_ascii_digit()) {
      return None;
   }
   let answer = match get(format!("/quests/{id}")).await {
      Ok(answer) if (200..300).contains(&answer.status) => answer,
      Ok(answer) => {
         write(
            Level::Warn,
            &format!("no quest {id}: status {}", answer.status),
         );
         return None;
      },
      Err(err) => {
         write(Level::Warn, &format!("no quest {id}: {err:?}"));
         return None;
      },
   };
   let json = Value::parse(&answer.body)?;
   if json.get("config").is_some() {
      return Quest::parse(&json);
   }
   // The answer is the quest's config alone.
   let whole = format!("{{\"id\":{},\"config\":{}}}", json_string(id), answer.body);
   Quest::parse(&Value::parse(&whole)?)
}

/// Looks up the new excluded quests that have no name yet and announces those
/// the filters let through.
async fn name_excluded() {
   let mut named = Vec::new();
   let mut asked = false;
   for (id, name) in UNNAMED.take() {
      if let Some(name) = name {
         named.push((id, name));
         continue;
      }
      if asked {
         sleep(EXCLUDED_WAIT_MS).await;
      }
      asked = true;
      if let Some(quest) = quest_by_id(&id).await
         && !Rules::load().silences(&quest)
      {
         named.push((id, quest.name));
      }
   }
   if !page::everything_disabled() {
      announce_excluded(&named);
   }
}

/// Takes the Quests row out of the DM list while everything is off.
fn refresh_row() {
   let row = if page::everything_disabled() {
      if ROW.with_borrow(Option::is_some) {
         return;
      }
      match hide(QUESTS_ROW) {
         Ok(held) => Some(held),
         Err(err) => {
            write(
               Level::Info,
               &format!("the Quests row stays: {}", err.name()),
            );
            None
         },
      }
   } else {
      None
   };
   ROW.set(row);
}

/// Takes in a quests response: alerts, the button, and the quests as the page should get them,
/// `None` when they stay as they are.
fn take_in(json: &Value) -> Option<String> {
   let items = json.get("quests")?.items();
   let parsed = items.iter().filter_map(Quest::parse).collect::<Vec<_>>();
   let excluded = json
      .get("excluded_quests")
      .map(|list| list.items().iter().filter_map(Excluded::parse).collect::<Vec<_>>());
   LOOKED.set(now());
   if !parsed.is_empty() {
      let mut ignored = load_ignored();
      let before = ignored.len();
      ignored.retain(|id| {
         parsed.iter().any(|quest| quest.id == *id)
            || excluded
               .iter()
               .flatten()
               .any(|entry| entry.id == *id)
      });
      if ignored.len() != before {
         save_ignored(ignored);
      }
   }
   let rules = Rules::load();
   if let Some(me) = current_user() {
      announce(&parsed, excluded.as_deref(), me, &rules);
   }
   let page = if page::everything_disabled() {
      (!items.is_empty()).then(|| "[]".to_owned())
   } else if parsed.len() == items.len() {
      let order = arrange(&parsed, &rules.groups, &rules.hide, &rules.ignored, rules.now);
      reordered(&items, &order)
   } else {
      write(Level::Warn, "a quest without an id, the page stays as it is");
      None
   };
   QUESTS.set(parsed);
   refresh_button();
   page
}

/// The items in their new order as JSON, `None` when nothing moved.
fn reordered(items: &[Value], order: &[usize]) -> Option<String> {
   if order.len() == items.len() && order.iter().enumerate().all(|(at, &from)| at == from) {
      return None;
   }
   let kept = order
      .iter()
      .filter_map(|&index| Some(items.get(index)?.to_text()))
      .collect::<Vec<_>>();
   Some(format!("[{}]", kept.join(",")))
}

/// The claimed quests in the order picked for them.
fn claimed(items: &[Value]) -> Option<String> {
   if page::everything_disabled() {
      return (!items.is_empty()).then(|| "[]".to_owned());
   }
   let parsed = items.iter().filter_map(Quest::parse).collect::<Vec<_>>();
   if parsed.len() != items.len() {
      return None;
   }
   let groups = page::groups().map(|group| {
      quest::Group {
         hidden: false,
         ..group
      }
   });
   let order = arrange(&parsed, &groups, &quest::Filter::default(), &[], now());
   reordered(items, &order)
}

/// Asks Discord for the quests, as it only does so on start and on the quests page.
async fn fetch() {
   LOOKED.set(now());
   match get(QUESTS_PATH.to_owned()).await {
      Ok(answer) if (200..300).contains(&answer.status) => {
         match Value::parse(&answer.body) {
            Some(json) => drop(take_in(&json)),
            None => write(Level::Warn, "the quests answer isn't JSON"),
         }
      },
      Ok(answer) => write(Level::Warn, &format!("no quests: status {}", answer.status)),
      Err(err) => write(Level::Warn, &format!("no quests: {err:?}")),
   }
}

fn refresh_tiles() {
   let rules = Rules::load();
   QUESTS.with_borrow(|quests| tiles::refresh(quests, &rules));
}

/// Shows, changes or takes away the server list button and what is on the quest tiles.
fn refresh_button() {
   refresh_tiles();
   let rules = Rules::load();
   let count =
      QUESTS.with_borrow(|quests| quests.iter().filter(|quest| rules.counts(quest)).count());
   let args = if current_user().is_none() || page::everything_disabled() || !page::button_shows(count)
   {
      format!("{{\"id\":\"{BUTTON}\",\"remove\":true}}")
   } else {
      let (pill, badge) = page::indicators();
      let badge = if badge && count > 0 {
         let (color, dark) = page::badge_color();
         format!("{{\"text\":\"{count}\",\"color\":{color},\"dark\":{dark}}}")
      } else {
         "null".to_owned()
      };
      format!(
         "{{\"id\":\"{BUTTON}\",\"label\":\"Quests\",\"icon\":{},\"unread\":{},\"badge\":{badge}}}",
         json_string(ICON),
         pill && count > 0,
      )
   };
   if BUTTON_NOW.with_borrow(|now| now.as_deref() == Some(args.as_str())) {
      return;
   }
   match call(Surface::Menus.name(), MenusOp::ServerButton.name(), &args) {
      Ok(_) => BUTTON_NOW.set(Some(args)),
      Err(err) => write(Level::Warn, &format!("no quest button: {}", err.name())),
   }
}

fn open_menu() {
   let rules = Rules::load();
   let ignorable = QUESTS.with_borrow(|quests| quests.iter().any(|quest| rules.ignorable(quest)));
   let row = |id: &str, label: &str, enabled: bool| {
      format!("{{\"id\":\"{id}\",\"label\":\"{label}\",\"disabled\":{}}}", !enabled)
   };
   let rows = [
      row("ignore-all", "Mark All Ignored", ignorable),
      row("reset-ignored", "Reset Ignored List", !rules.ignored.is_empty()),
      row("fetch", "Fetch Quests", true),
   ]
   .join(",");
   let args = format!("{{\"id\":\"{BUTTON}\",\"rows\":[{rows}]}}");
   if let Err(err) = call(Surface::Menus.name(), MenusOp::ServerMenu.name(), &args) {
      write(Level::Warn, &format!("no quest menu: {}", err.name()));
   }
}

/// Opens the quests page, at `quest` with one.
fn open_quests(quest: Option<&str>) {
   let link = quest.map_or_else(|| QUEST_HOME.to_owned(), |quest| format!("{QUEST_HOME}#{quest}"));
   if let Err(err) = open_url(&link) {
      write(Level::Warn, &format!("the quests page didn't open: {err:?}"));
   }
}

fn press(button: &str) {
   match page::action(button) {
      Action::OpenQuests => {
         open_quests(None);
      },
      Action::ContextMenu => open_menu(),
      Action::PluginSettings => {
         let opened = call(
            Surface::SettingsPages.name(),
            SettingsPagesOp::Open.name(),
            "{\"own\":true}",
         );
         if let Err(err) = opened {
            write(Level::Warn, &format!("the settings didn't open: {}", err.name()));
         }
      },
      Action::Nothing => {},
   }
}

async fn pick(row: &str) {
   match row {
      "ignore-all" => {
         let rules = Rules::load();
         let more = QUESTS.with_borrow(|quests| {
            quests
               .iter()
               .filter(|quest| rules.ignorable(quest))
               .map(|quest| quest.id.clone())
               .collect::<Vec<_>>()
         });
         let mut ids = rules.ignored;
         ids.extend(more);
         save_ignored(ids);
         refresh_button();
      },
      "reset-ignored" => {
         save_ignored(Vec::new());
         refresh_button();
      },
      "fetch" => fetch().await,
      _ => {},
   }
}

/// Marks the quest a status update is about, so the button follows without a new list.
fn mark(status: &Value, id: &str) {
   let completed = text(status, &["completed_at"]).is_some();
   let claimed_at = text(status, &["claimed_at"]);
   QUESTS.with_borrow_mut(|quests| {
      if let Some(quest) = quests.iter_mut().find(|quest| quest.id == id) {
         quest.completed |= completed;
         quest.claimed |= claimed_at.is_some();
      }
   });
   refresh_button();
}

/// A quest's progress changed: when it completed in the last five seconds, isn't claimed, was
/// not counted yet and is a quest we know, it gets the completion alert.
fn status_update(payload: &Payload) {
   let json = payload.json();
   let status = json.get("user_status").unwrap_or(json);
   let Some(id) = text(&status, &["quest_id"]) else {
      return;
   };
   mark(&status, &id);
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
   known.ready.push(id.clone());
   save_known(me, &known);
   if page::everything_disabled() {
      return;
   }
   if Alert::Completed.notifies() {
      notify_completed(&id, &name);
   }
   Alert::Completed.play();
}

/// Asks before everything goes off, and turns the switch back when the user would rather not.
async fn confirm_disabling() {
   if storage::get(AGREED).is_some() {
      return;
   }
   let option = |label: &str, danger: bool| {
      DialogChoice {
         label: label.to_owned(),
         icon: None,
         danger,
      }
   };
   let picked = choose(
      Some("Are you sure?".to_owned()),
      Some("This will completely disable Quest functionality.".to_owned()),
      vec![option("Continue", true), option("Cancel", false)],
   )
   .await;
   if picked == Some(0) {
      let _ = storage::set(AGREED, "true");
   } else {
      settings::set(page::DISABLE_EVERYTHING, &Setting::Switch(false));
   }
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

fn path(prefix: &str, suffix: &str) -> Route {
   Route {
      method:   Some(Method::Get),
      endpoint: Endpoint::Path(Pattern {
         prefix: prefix.to_owned(),
         suffix: (!suffix.is_empty()).then(|| suffix.to_owned()),
      }),
   }
}

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write, gateway, surfaces],
   description: "Enhance specific Quest features, disable annoyances, or completely remove Quests.",
   version: "1.1.0",
   min_sunbird: "2026.12.20.1823",
   author: "Glitxh, based on Equicord's Questify by Etorix",
)]
impl Plugin for Questify {
   async fn init() -> Result<(), String> {
      page::define();
      if page::everything_disabled() {
         let _ = storage::set(AGREED, "true");
      }
      HOOKS.set(vec![
         intercept_responses(TAG_QUESTS, &path(QUESTS_PATH, "/@me")),
         intercept_responses(TAG_CLAIMED, &path("/quests/@me/claimed", "/claimed")),
         intercept_responses(TAG_DECISION, &path("/quests/decision", "/decision")),
         intercept_responses(TAG_PROFILE, &path("/users/", "/profile")),
      ]);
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
               &format!(
                  "{STATUS_UPDATE} unavailable ({}), completions come from the quests list",
                  err.name()
               ),
            );
         },
      }
      match listen(0, Surface::Menus.name(), MenusKind::ServerButton.name(), "null") {
         Ok(listener) => {
            PRESSES.set(Some(listener));
            refresh_button();
         },
         Err(err) => {
            write(Level::Info, &format!("no quest button here: {}", err.name()));
            refresh_tiles();
         },
      }
      match listen(TAG_NOTICES, Surface::Notices.name(), NoticesKind::Pressed.name(), "null") {
         Ok(listener) => CLICKS.set(Some(listener)),
         Err(err) => write(Level::Info, &format!("no clicks on alerts here: {}", err.name())),
      }
      refresh_row();
      defer(TASK_LOOK, 0);
      Ok(())
   }

   async fn deferred(tag: u32, looks: u64) {
      if tag == TASK_EXCLUDED {
         name_excluded().await;
         return;
      }
      sleep(if looks == 0 { FIRST_LOOK_MS } else { LOOK_MS }).await;
      if current_user().is_some() {
         let due = page::fetch_interval().is_some_and(|seconds| {
            let last = LOOKED.get();
            last == 0 || now().saturating_sub(last) >= seconds * 1000
         });
         if due {
            fetch().await;
         }
         // A quest may have run out since.
         refresh_button();
      }
      defer(TASK_LOOK, 1);
   }

   async fn account_switched(_user: u64) {
      QUESTS.set(Vec::new());
      UNNAMED.set(Vec::new());
      LOOKED.set(0);
      refresh_button();
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      match tag {
         TAG_PINS => {
            let mut ignored = load_ignored();
            match QUESTS.with_borrow(|quests| tiles::pressed(&payload, quests, &ignored)) {
               Some(Picked::Ignore(quest)) => {
                  if !ignored.contains(&quest) {
                     ignored.push(quest);
                  }
               },
               Some(Picked::Unignore(quest)) => ignored.retain(|id| *id != quest),
               None => return,
            }
            save_ignored(ignored);
            refresh_button();
            return;
         },
         TAG_NOTICES => {
            let id = Value::parse(&payload).and_then(|json| json.get("id")?.unsigned());
            if let Some(quest) = id.and_then(clicked) {
               open_quests(Some(&quest));
            }
            return;
         },
         _ => {},
      }
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      if let Some(button) = text(&json, &["button"]) {
         press(&button);
      } else if let Some(row) = text(&json, &["row"]) {
         pick(&row).await;
      }
   }

   async fn setting_pressed(key: String) {
      if let Some(alert) = Alert::from_preview_key(&key) {
         preview(alert);
      }
   }

   async fn setting_changed(key: String, _value: Setting) {
      if PREVIEW
         .get()
         .is_some_and(|(alert, _)| alert.sound_key() == key || alert.volume_key() == key)
      {
         stop_preview();
      }
      if key == page::DISABLE_EVERYTHING {
         if page::everything_disabled() {
            confirm_disabling().await;
         } else {
            storage::delete(AGREED);
         }
         refresh_row();
      }
      page::reorder(&key);
      refresh_button();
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
      match tag {
         TAG_QUESTS => {
            let json = body.json()?;
            if let Some(quests) = take_in(&json) {
               json.set("quests", &quests);
            }
         },
         TAG_CLAIMED => {
            let json = body.json()?;
            if json.kind() == JsonKind::Array {
               return Some(Response {
                  status,
                  body: claimed(&json.items())?,
               });
            }
            let quests = claimed(&json.get("quests")?.items())?;
            json.set("quests", &quests);
         },
         TAG_DECISION
            if page::everything_disabled()
               || page::feature_disabled(page::ACCOUNT_PANEL_PROMO) =>
         {
            let json = body.json()?;
            field(&json, &["quest", "id"])?;
            json.set("quest", "null");
            json.set("creative", NO_CREATIVE);
            json.set("ad_identifiers", "null");
            json.set("ad_context", "null");
         },
         TAG_PROFILE if !page::everything_disabled() && page::feature_disabled(page::BADGES) => {
            let json = body.json()?;
            let badges = json.get("badges")?.items();
            let kept = badges
               .iter()
               .filter(|badge| {
                  !text(badge, &["id"]).is_some_and(|id| QUEST_BADGES.contains(&id.as_str()))
               })
               .map(Value::to_text)
               .collect::<Vec<_>>();
            if kept.len() < badges.len() {
               json.set("badges", &format!("[{}]", kept.join(",")));
            }
         },
         _ => {},
      }
      None
   }
}
