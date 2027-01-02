//! Equicord's GameIdler: show any detectable PC game as being played without
//! launching it. The picked games go out as Playing activities in the
//! client's presence updates, and rotation switches between them on a timer.
//!
//! The original also feeds Discord's running-game store and sends game-time
//! reports of its own, so the hours count toward Game Time and badges. Those
//! are reports of games nobody played, which this port leaves out: the games
//! only show on your profile, and Add Games, Add to Variety and the setting
//! for reports of real games are missing. The report has what is left.

mod browser;
mod report;

use std::cell::{
   Cell,
   RefCell,
};

use browser::Browser;
use exports::sunbird::plugin::{
   gateway_send_handler::Verdict as FrameVerdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   discord::get,
   discord_write::command,
   gateway_send::{
      SendHook,
      intercept,
   },
   host::{
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Value as Setting,
   },
   storage,
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      mount,
      notify as show_notification,
      toast,
   },
};
use sunbird_sdk::{
   NoticesOp,
   Slot,
   Surface,
   ToastKind,
   toast_args,
};

const PRESENCE_OP: u32 = 3;
/// The details of the status Cindercord sets for a moment to have Discord send
/// its presence again, for `publish_presence`.
const REFRESH: &str = "presence-refresh";
const FAVORITES_KEY: &str = "favorites";
/// The rotation's game as versions up to 1.0.1 kept it, now the Games setting.
const CURRENT_KEY: &str = "rotationGame";
const GAMES: &str = "games";
const ROTATION: &str = "rotation";
const ABOUT: &str = "about";
const MAX_GAMES: usize = 10;
/// Discord's toasts cut text off after about two lines, so longer ones go to a
/// notification that shows all of it.
const TOAST_FITS: usize = 50;
const LOAD_RETRY_MS: u32 = 60_000;
const MAX_LOAD_RETRY_MS: u32 = 15 * 60_000;

const TAG_PAGE: u32 = 0;
const TAG_FRAME: u32 = 3;
const TAG_ROTATE: u32 = 5;
const TAG_RETRY: u32 = 6;
const TAG_BROWSE: u32 = 7;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Rotation {
   #[choice(value = "off", label = "Off")]
   Off,
   #[choice(value = "favorites", label = "My favorites")]
   Favorites,
   #[choice(value = "random", label = "Random game")]
   Random,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "about",
      title = "Game Browser",
      description = "Its button is at the top of the window."
   )]
   _about:         (),
   #[setting(
      key = "games",
      title = "Games",
      description = "Games to show as running. Use application IDs or exact game names from \
                     Discord's detectable list, separated by commas. Rotation replaces this with \
                     one game at a time.",
      default = ""
   )]
   games:          String,
   #[setting(
      key = "rotation",
      title = "Rotation",
      description = "Switch games automatically. My favorites goes through the games you starred, \
                     one by one. Random game picks a new one each time.",
      default = Rotation::Off
   )]
   rotation:       Rotation,
   #[setting(key = "marks:rotateMinutes", title = "", description = "5,10,15,30,60")]
   _marks:         (),
   #[setting(
      key = "rotateMinutes",
      title = "Rotate Minutes",
      description = "Minutes to idle each game before switching to the next one.",
      min = 5.0,
      max = 60.0,
      step = 5.0,
      default = 15.0
   )]
   rotate_minutes: f64,
}

#[derive(Clone)]
struct App {
   id:      String,
   name:    String,
   aliases: Vec<String>,
   themes:  Vec<String>,
   icon:    Option<String>,
   cover:   Option<String>,
}

#[derive(Default)]
struct State {
   frames:     Option<SendHook>,
   apps:       Option<Vec<App>>,
   /// The places of `apps` as the browser shows them.
   order:      Vec<usize>,
   /// The activities going out, with the time each game started.
   activities: Vec<(String, u64)>,
   browser:    Option<Browser>,
   about:      Option<(Node, Mounted)>,
   header:     Option<(Node, Mounted)>,
   /// The games asked for last, so a rewrite of the same ones changes nothing.
   applied:    Option<String>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static REVISION: Cell<u64> = const { Cell::new(0) };
   static WARNED: Cell<bool> = const { Cell::new(false) };
   static ROTATIONS: Cell<u64> = const { Cell::new(0) };
   /// How often the game list failed to load since it last did.
   static FAILURES: Cell<u32> = const { Cell::new(0) };
}

fn notify(text: &str, kind: ToastKind) {
   if text.chars().count() > TOAST_FITS {
      show_notification("GameIdler", Some(text), false);
      return;
   }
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

fn save_text(key: &str, value: String) {
   settings::set(key, &Setting::Text(value));
}

fn favorites() -> Vec<String> {
   storage::get(FAVORITES_KEY)
      .and_then(|json| Value::parse(&json))
      .map(|list| list.items().into_iter().filter_map(|id| id.text()).collect())
      .unwrap_or_default()
}

fn set_favorites(ids: &[String]) {
   let list = ids.iter().map(|id| id.to_json()).collect::<Vec<_>>().join(",");
   let _ = storage::set(FAVORITES_KEY, &format!("[{list}]"));
}

/// The entries of a Games setting.
fn entries(games: &str) -> impl Iterator<Item = &str> {
   games
      .split(',')
      .map(str::trim)
      .filter(|entry| !entry.is_empty())
}

fn is_idling(app: &App, games: &str) -> bool {
   entries(games)
      .any(|entry| entry == app.id || entry.to_lowercase() == app.name.to_lowercase())
}

async fn load_apps() -> Result<(), String> {
   if STATE.with_borrow(|state| state.apps.is_some()) {
      return Ok(());
   }
   let response = get("/applications/detectable".to_owned())
      .await
      .map_err(|err| format!("couldn't load Discord's game list: {err:?}"))?;
   if response.status != 200 {
      return Err(format!("couldn't load Discord's game list (HTTP {})", response.status));
   }
   let list = Value::parse(&response.body).ok_or("Discord's game list didn't parse")?;
   let apps = list
      .items()
      .into_iter()
      .filter_map(|app| {
         let texts = |key: &str| {
            app.get(key)
               .map(|list| list.items().into_iter().filter_map(|text| text.text()).collect())
               .unwrap_or_default()
         };
         let hash = |key: &str| {
            app.get(key)
               .and_then(|hash| hash.text())
               .filter(|hash| !hash.is_empty())
         };
         Some(App {
            id:      app.get("id")?.text()?,
            name:    app.get("name")?.text()?,
            aliases: texts("aliases"),
            themes:  texts("themes"),
            icon:    hash("icon_hash"),
            cover:   hash("cover_image_hash"),
         })
      })
      .collect::<Vec<_>>();
   let mut order = (0..apps.len()).collect::<Vec<_>>();
   order.sort_by_cached_key(|index| (apps[*index].cover.is_none(), apps[*index].name.to_lowercase()));
   STATE.with_borrow_mut(|state| {
      state.apps = Some(apps);
      state.order = order;
   });
   Ok(())
}

fn resolve(apps: &[App], entry: &str) -> Option<App> {
   if (17..=20).contains(&entry.len()) && entry.bytes().all(|b| b.is_ascii_digit()) {
      return apps.iter().find(|app| app.id == entry).cloned();
   }
   let lower = entry.to_lowercase();
   apps.iter().find(|app| app.name.to_lowercase() == lower).cloned()
}

fn activity(app: &App, start: u64) -> String {
   format!(
      "{{\"type\":0,\"name\":{},\"application_id\":{},\"timestamps\":{{\"start\":{start}}}}}",
      app.name.to_json(),
      app.id.to_json()
   )
}

async fn apply() {
   let revision = REVISION.get();
   let games = Options::load().games;
   let entries = entries(&games).map(str::to_owned).collect::<Vec<_>>();
   if !entries.is_empty()
      && let Err(err) = load_apps().await
   {
      if revision != REVISION.get() {
         return;
      }
      write(Level::Error, &err);
      // One notice per outage, and retries further and further apart.
      let failures = FAILURES.get();
      if failures == 0 {
         notify(
            "GameIdler couldn't load Discord's game list. It'll keep trying in the background.",
            ToastKind::Critical,
         );
      }
      FAILURES.set(failures + 1);
      defer(TAG_RETRY, revision);
      return;
   }
   FAILURES.set(0);
   if revision != REVISION.get() {
      return;
   }
   let at = now();
   let mut changed = false;
   let missing = STATE.with_borrow_mut(|state| {
      let apps = state.apps.as_deref().unwrap_or_default();
      let mut missing = Vec::new();
      let mut next: Vec<(App, u64)> = Vec::new();
      for entry in &entries {
         match resolve(apps, entry) {
            Some(app) if next.iter().all(|(seen, _)| seen.id != app.id) => {
               let start = state
                  .activities
                  .iter()
                  .find(|(json, _)| json.contains(&format!("\"application_id\":{}", app.id.to_json())))
                  .map_or(at, |(_, start)| *start);
               next.push((app, start));
            },
            Some(_) => {},
            None => missing.push(entry.clone()),
         }
      }
      next.truncate(MAX_GAMES);
      let activities =
         next.iter().map(|(app, start)| (activity(app, *start), *start)).collect::<Vec<_>>();
      changed = state.activities != activities;
      state.activities = activities;
      missing
   });
   for entry in missing {
      notify(
         &format!("Can't idle \"{entry}\": it isn't a game Discord can detect."),
         ToastKind::Critical,
      );
   }
   if changed {
      publish().await;
   }
}

/// Has Discord send its presence now, which `gateway_send` adds the games to.
async fn publish() {
   let app = STATE.with_borrow(|state| {
      state
         .activities
         .first()
         .and_then(|(json, _)| Value::parse(json))
         .and_then(|value| value.get("application_id"))
         .and_then(|app| app.text())
         .unwrap_or_default()
   });
   let args = format!("{{\"application_id\":{}}}", app.to_json());
   if let Err(err) = command("publish_presence".to_owned(), args).await
      && !WARNED.replace(true)
   {
      write(Level::Warn, &format!("publish_presence: {err}"));
      notify("Shows with your next presence update", ToastKind::Message);
   }
}

/// Takes up the games in the settings, unless they are the ones already asked
/// for.
async fn restart() {
   let key = entries(&Options::load().games)
      .collect::<Vec<_>>()
      .join(",")
      .to_lowercase();
   if STATE.with_borrow_mut(|state| state.applied.replace(key.clone()).as_ref() == Some(&key)) {
      return;
   }
   FAILURES.set(0);
   REVISION.set(REVISION.get() + 1);
   apply().await;
}

/// Adds every idled game to an outgoing presence update that doesn't
/// already carry it.
fn with_games(data: &str) -> Option<String> {
   let ours = STATE.with_borrow(|state| {
      state.activities.iter().map(|(json, _)| json.clone()).collect::<Vec<_>>()
   });
   if ours.is_empty() && !data.contains(REFRESH) {
      return None;
   }
   let value = Value::parse(data)?;
   let mut items = value.get("activities").map(|list| list.items()).unwrap_or_default();
   let all = items.len();
   items.retain(|item| {
      item
         .get("details")
         .and_then(|details| details.text())
         .as_deref()
         != Some(REFRESH)
   });
   let mut changed = items.len() != all;
   for json in ours {
      let Some(game) = Value::parse(&json) else {
         continue;
      };
      let app = game.get("application_id").and_then(|a| a.text());
      if items.iter().any(|item| item.get("application_id").and_then(|a| a.text()) == app) {
         continue;
      }
      items.push(game);
      changed = true;
   }
   if !changed {
      return None;
   }
   let list = items.iter().map(Value::to_text).collect::<Vec<_>>().join(",");
   value.set("activities", &format!("[{list}]")).then(|| value.to_text())
}

fn rotate_minutes(options: &Options) -> u64 {
   let minutes = if options.rotate_minutes.is_finite() { options.rotate_minutes } else { 15.0 };
   minutes.clamp(5.0, 60.0) as u64
}

/// Moves rotation to its next game, unless it was changed meanwhile.
async fn rotate(announce: bool) {
   let run = ROTATIONS.get();
   let options = Options::load();
   let current = options.games.trim().to_owned();
   let starred = favorites();
   if options.rotation == Rotation::Off {
      return;
   }
   if options.rotation == Rotation::Random || !starred.is_empty() {
      if let Err(err) = load_apps().await {
         write(Level::Error, &format!("switching games: {err}"));
         return;
      }
      if run != ROTATIONS.get() {
         return;
      }
   }
   let next = STATE.with_borrow(|state| {
      let apps = state.apps.as_deref().unwrap_or_default();
      if options.rotation == Rotation::Random {
         let pool = apps
            .iter()
            .filter(|app| app.id != current)
            .collect::<Vec<_>>();
         let count = u64::try_from(pool.len()).ok().filter(|count| *count > 0)?;
         return Some(pool[usize::try_from(now() % count).ok()?].id.clone());
      }
      let valid = starred
         .iter()
         .filter(|id| apps.iter().any(|app| app.id == **id))
         .collect::<Vec<_>>();
      let at = valid
         .iter()
         .position(|id| **id == current)
         .map_or(0, |index| index + 1);
      Some((*valid.get(at % valid.len().max(1))?).clone())
   });
   match next {
      Some(next) => save_text(GAMES, next),
      None if announce && options.rotation == Rotation::Favorites => {
         notify(
            "Rotation has no favorites to switch to. Star games in the Game Browser to add them.",
            ToastKind::Critical,
         );
      },
      None => write(Level::Warn, "rotation has no games to switch to"),
   }
}

async fn update_rotation(switch_now: bool) {
   ROTATIONS.set(ROTATIONS.get() + 1);
   let options = Options::load();
   if options.rotation == Rotation::Off {
      return;
   }
   defer(TAG_ROTATE, ROTATIONS.get());
   let games = options.games.trim();
   if switch_now
      || games.is_empty()
      || options.rotation == Rotation::Favorites && !favorites().iter().any(|id| id == games)
   {
      rotate(switch_now).await;
   }
}

/// The Game Browser's button at the top of the window.
fn add_header() {
   let placed = Node::create(
      TAG_BROWSE,
      &Component::Button(Button {
         label:    "Game Browser".to_owned(),
         icon:     Some(Icon::Mana("GameController".to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   )
   .and_then(|node| mount(Slot::HeaderActions.name(), &node).map(|held| (node, held)));
   match placed {
      Ok(header) => STATE.with_borrow_mut(|state| state.header = Some(header)),
      Err(err) => write(Level::Info, &format!("no header button: {}", err.name())),
   }
}

struct GameIdler;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_read, discord_write, gateway_send, surfaces],
   description: "Shows any detectable PC game as being played, without launching it",
   version: "1.2.0",
   min_sunbird: "2027.01.02.0130",
   author: "Cindercord",
)]
impl Plugin for GameIdler {
   async fn init() -> Result<(), String> {
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't add games to presence updates: {err:?}"))?;
      STATE.with_borrow_mut(|state| state.frames = Some(frames));
      match browser::about(ABOUT) {
         Ok(about) => STATE.with_borrow_mut(|state| state.about = Some(about)),
         Err(err) => {
            write(
               Level::Info,
               &format!("no button in the settings: {}", err.name()),
            );
         },
      }
      add_header();
      if let Some(id) = storage::get(CURRENT_KEY)
         .and_then(|json| Value::parse(&json))
         .and_then(|id| id.text())
      {
         if Options::load().rotation != Rotation::Off {
            save_text(GAMES, id);
         }
         storage::delete(CURRENT_KEY);
      }
      // Discord may not be up yet, and sends its presence itself once it is.
      WARNED.set(true);
      restart().await;
      WARNED.set(false);
      update_rotation(false).await;
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      match key {
         OptionsKey::Games => {
            browser::refresh();
            restart().await;
         },
         OptionsKey::Rotation => update_rotation(true).await,
         OptionsKey::RotateMinutes => update_rotation(false).await,
         _ => {},
      }
   }

   fn gateway_send(tag: u32, op: u32, data: String) -> FrameVerdict {
      if tag != TAG_FRAME || op != PRESENCE_OP {
         return FrameVerdict::Keep;
      }
      with_games(&data).map_or(FrameVerdict::Keep, FrameVerdict::Replace)
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         TAG_RETRY => {
            let waits = FAILURES.get().saturating_sub(1).min(8);
            sleep((LOAD_RETRY_MS << waits).min(MAX_LOAD_RETRY_MS)).await;
            if id == REVISION.get() {
               apply().await;
            }
         },
         TAG_ROTATE => {
            loop {
               let wait = rotate_minutes(&Options::load()) * 60_000;
               sleep(u32::try_from(wait).unwrap_or(3_600_000)).await;
               if id != ROTATIONS.get() {
                  return;
               }
               rotate(false).await;
            }
         },
         _ => {},
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match event {
         Event::Dismissed if browser::is_root(tag) => browser::dismissed(tag),
         Event::Press if tag == TAG_BROWSE => browser::open().await,
         Event::Press => browser::pressed(tag).await,
         Event::Input(value) | Event::Submit(value) => browser::typed(tag, value),
         _ => {},
      }
   }
}
