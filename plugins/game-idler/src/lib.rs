//! Equicord's GameIdler: show any detectable PC game as being played without
//! launching it. The picked games go out as Playing activities in the
//! client's presence updates, and rotation switches between them on a timer.
//!
//! The original also feeds Discord's running-game store and game-time
//! reports so the hours count toward Game Time and badges; this host has no
//! running-game hook, so the games only show on your profile.

use std::cell::{
   Cell,
   RefCell,
};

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
      Kind,
      Spec,
      define,
   },
   storage,
   types::Place,
   ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
      Input,
      InputStyle,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      open_page,
      toast,
   },
};
const PRESENCE_OP: u32 = 3;
/// The details of the status Cindercord sets for a moment to have Discord send
/// its presence again, for `publish_presence`.
const REFRESH: &str = "presence-refresh";
const BROWSE_KEY: &str = "browse";
const FAVORITES_KEY: &str = "favorites";
const CURRENT_KEY: &str = "rotationGame";
const MAX_RESULTS: usize = 40;
const MAX_GAMES: usize = 10;

const TAG_PAGE: u32 = 0;
const TAG_SEARCH: u32 = 1;
const TAG_STOP: u32 = 2;
const TAG_FRAME: u32 = 3;
const TAG_APPLY: u32 = 4;
const TAG_ROTATE: u32 = 5;
const TAG_FAVORITES_ONLY: u32 = 6;
const TAG_ROW: u32 = 100;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Rotation {
   #[choice(value = "off", label = "Off")]
   Off,
   #[choice(value = "favorites", label = "My favorites")]
   Favorites,
   #[choice(value = "random", label = "Random game")]
   Random,
}

const GAMES_TEXT: &str = "Games to show as running. Use application IDs or exact game names from \
                          Discord's detectable list, separated by commas. Rotation replaces this \
                          with one game at a time.";
const ROTATION_TEXT: &str = "Switch games automatically. My favorites goes through the games you \
                             starred, one by one. Random game picks a new one each time.";
const MINUTES_TEXT: &str = "Minutes to idle each game before switching to the next one (1 to \
                            1440).";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(key = "games", title = "Games", description = "Games to show as running. Use application IDs or exact game names from \
                          Discord's detectable list, separated by commas. Rotation replaces this \
                          with one game at a time.", default = "")]
   games:          String,
   #[setting(
      key = "rotation",
      title = "Rotation",
      description = "Switch games automatically. My favorites goes through the games you \
                             starred, one by one. Random game picks a new one each time.",
      default = Rotation::Off
   )]
   rotation:       Rotation,
   #[setting(
      key = "rotateMinutes",
      title = "Minutes per game",
      description = "Minutes to idle each game before switching to the next one (1 to \
                            1440).",
      default = 15.0
   )]
   rotate_minutes: f64,
}

fn define_settings() {
   define(&[
      Spec {
         key:         "games".to_owned(),
         title:       "Games".to_owned(),
         description: Some(GAMES_TEXT.to_owned()),
         kind:        Kind::Text(String::new()),
      },
      Spec {
         key:         "rotation".to_owned(),
         title:       "Rotation".to_owned(),
         description: Some(ROTATION_TEXT.to_owned()),
         kind:        Kind::Select(settings::Select {
            options: [
               ("off", "Off"),
               ("favorites", "My favorites"),
               ("random", "Random game"),
            ]
            .into_iter()
            .map(|(value, label)| {
               settings::Choice {
                  value: value.to_owned(),
                  label: label.to_owned(),
               }
            })
            .collect(),
            default: "off".to_owned(),
         }),
      },
      Spec {
         key:         "rotateMinutes".to_owned(),
         title:       "Minutes per game".to_owned(),
         description: Some(MINUTES_TEXT.to_owned()),
         kind:        Kind::Number(15.0),
      },
      Spec {
         key:         BROWSE_KEY.to_owned(),
         title:       "Game Browser".to_owned(),
         description: Some("Search Discord's game list, idle a game, or star it for rotation".to_owned()),
         kind:        Kind::Button(None),
      },
   ]);
}

#[derive(Clone)]
struct App {
   id:      String,
   name:    String,
   aliases: Vec<String>,
}

#[derive(Default)]
struct Browser {
   _mounted: Option<Mounted>,
   list:     Option<Node>,
   rows:     Vec<Node>,
   status:   Option<Node>,
   shown:    Vec<App>,
   query:    String,
   starred:  bool,
}

#[derive(Default)]
struct State {
   frames:     Option<SendHook>,
   apps:       Option<Vec<App>>,
   /// The activities going out, with the time each game started.
   activities: Vec<(String, u64)>,
   browser:    Option<Browser>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static REVISION: Cell<u64> = const { Cell::new(0) };
   static WARNED: Cell<bool> = const { Cell::new(false) };
   static ROTATION: Cell<u64> = const { Cell::new(0) };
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

fn rotation_game() -> Option<String> {
   storage::get(CURRENT_KEY)
      .and_then(|json| Value::parse(&json))
      .and_then(|id| id.text())
}

fn set_rotation_game(id: Option<&str>) {
   match id {
      Some(id) => {
         let _ = storage::set(CURRENT_KEY, &id.to_json());
      },
      None => storage::delete(CURRENT_KEY),
   }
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
         Some(App {
            id:      app.get("id")?.text()?,
            name:    app.get("name")?.text()?,
            aliases: app
               .get("aliases")
               .map(|list| list.items().into_iter().filter_map(|a| a.text()).collect())
               .unwrap_or_default(),
         })
      })
      .collect::<Vec<_>>();
   STATE.with_borrow_mut(|state| state.apps = Some(apps));
   Ok(())
}

fn resolve(apps: &[App], entry: &str) -> Option<App> {
   if (17..=20).contains(&entry.len()) && entry.bytes().all(|b| b.is_ascii_digit()) {
      return apps.iter().find(|app| app.id == entry).cloned();
   }
   let lower = entry.to_lowercase();
   apps.iter().find(|app| app.name.to_lowercase() == lower).cloned()
}

/// The games to show right now: the rotation's pick while rotation runs,
/// otherwise the `games` list.
fn wanted(options: &Options) -> Vec<String> {
   if options.rotation != Rotation::Off
      && let Some(id) = rotation_game()
   {
      return vec![id];
   }
   options
      .games
      .split(',')
      .map(str::trim)
      .filter(|entry| !entry.is_empty())
      .map(str::to_owned)
      .collect()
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
   let entries = wanted(&Options::load());
   if !entries.is_empty()
      && let Err(err) = load_apps().await
   {
      write(Level::Warn, &err);
      toast(&format!("GameIdler: {err}"));
      return;
   }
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
   if !missing.is_empty() {
      toast(&format!("GameIdler: not in Discord's game list: {}", missing.join(", ")));
   }
   redraw_status();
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
      toast("GameIdler: shows with your next presence update");
   }
}

fn apply_soon() {
   REVISION.set(REVISION.get() + 1);
   defer(TAG_APPLY, REVISION.get());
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
   minutes.clamp(1.0, 1440.0) as u64
}

/// Moves rotation to its next game. Returns false when there was nothing to
/// switch to.
async fn rotate(announce: bool) -> bool {
   let options = Options::load();
   let current = rotation_game();
   let next = match options.rotation {
      Rotation::Off => return false,
      Rotation::Random => {
         if let Err(err) = load_apps().await {
            write(Level::Warn, &err);
            return false;
         }
         STATE.with_borrow(|state| {
            let apps = state.apps.as_deref().unwrap_or_default();
            let pool = apps
               .iter()
               .filter(|app| Some(&app.id) != current.as_ref())
               .collect::<Vec<_>>();
            (!pool.is_empty()).then(|| pool[(now() % pool.len() as u64) as usize].id.clone())
         })
      },
      Rotation::Favorites => {
         let starred = favorites();
         if starred.is_empty() {
            None
         } else {
            let at = current
               .as_ref()
               .and_then(|id| starred.iter().position(|star| star == id))
               .map_or(0, |index| index + 1);
            Some(starred[at % starred.len()].clone())
         }
      },
   };
   let Some(next) = next else {
      if announce {
         toast("GameIdler: rotation has no favorites to switch to. Star games in the Game Browser");
      }
      return false;
   };
   set_rotation_game(Some(&next));
   REVISION.set(REVISION.get() + 1);
   apply().await;
   true
}

async fn update_rotation(switch_now: bool) {
   ROTATION.set(ROTATION.get() + 1);
   let options = Options::load();
   if options.rotation == Rotation::Off {
      set_rotation_game(None);
      apply_soon();
      return;
   }
   let current = rotation_game();
   let stale = options.rotation == Rotation::Favorites
      && current.as_ref().is_none_or(|id| !favorites().contains(id));
   if switch_now || current.is_none() || stale {
      rotate(switch_now).await;
   }
   defer(TAG_ROTATE, ROTATION.get());
}

// Game Browser.

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text(value: &str, style: TextStyle) -> Component {
   Component::Text(Text {
      value: value.to_owned(),
      style,
      color: None,
   })
}

fn button(label: &str, style: ButtonStyle, active: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active,
      disabled: false,
   })
}

fn idled_ids() -> Vec<String> {
   STATE.with_borrow(|state| {
      state
         .activities
         .iter()
         .filter_map(|(json, _)| Value::parse(json)?.get("application_id")?.text())
         .collect()
   })
}

fn status_line() -> String {
   STATE.with_borrow(|state| {
      let names = state
         .activities
         .iter()
         .filter_map(|(json, _)| Value::parse(json)?.get("name")?.text())
         .collect::<Vec<_>>();
      if names.is_empty() {
         "Not idling anything.".to_owned()
      } else {
         format!("Idling: {}", names.join(", "))
      }
   })
}

fn redraw_status() {
   let line = status_line();
   STATE.with_borrow(|state| {
      if let Some(node) = state.browser.as_ref().and_then(|b| b.status.as_ref()) {
         let _ = node.update(&text(&line, TextStyle::Muted));
      }
   });
}

fn matches(app: &App, query: &str) -> bool {
   query.is_empty()
      || app.name.to_lowercase().contains(query)
      || app.id == query
      || app.aliases.iter().any(|alias| alias.to_lowercase().contains(query))
}

fn row(index: usize, app: &App, idled: bool, starred: bool) -> Result<Node, UiError> {
   let tag = TAG_ROW + u32::try_from(index).unwrap_or(0) * 2;
   let line = Node::create(TAG_PAGE, &Component::Row(stack(Space::Sm, Align::Center)))?;
   line.insert(
      &Node::create(tag + 1, &button(if starred { "★" } else { "☆" }, ButtonStyle::Ghost, starred))?,
      None,
   );
   line.insert(
      &Node::create(
         tag,
         &button(
            if idled { "Stop" } else { "Idle" },
            if idled { ButtonStyle::Danger } else { ButtonStyle::Secondary },
            idled,
         ),
      )?,
      None,
   );
   line.insert(&Node::create(TAG_PAGE, &text(&app.name, TextStyle::Body))?, None);
   Ok(line)
}

fn refresh_list() {
   let idled = idled_ids();
   let starred = favorites();
   STATE.with_borrow_mut(|state| {
      let apps = state.apps.clone().unwrap_or_default();
      let Some(browser) = state.browser.as_mut() else {
         return;
      };
      let query = browser.query.trim().to_lowercase();
      browser.shown = apps
         .iter()
         .filter(|app| !browser.starred || starred.contains(&app.id))
         .filter(|app| matches(app, &query))
         .take(MAX_RESULTS)
         .cloned()
         .collect();
      let Some(list) = &browser.list else {
         return;
      };
      for old in browser.rows.drain(..) {
         list.remove(&old);
      }
      for (index, app) in browser.shown.iter().enumerate() {
         match row(index, app, idled.contains(&app.id), starred.contains(&app.id)) {
            Ok(node) => {
               list.insert(&node, None);
               browser.rows.push(node);
            },
            Err(err) => write(Level::Warn, &format!("game row: {}", err.name())),
         }
      }
      if browser.shown.is_empty()
         && let Ok(node) = Node::create(TAG_PAGE, &text("No games match.", TextStyle::Muted))
      {
         list.insert(&node, None);
         browser.rows.push(node);
      }
   });
}

async fn open() -> Result<(), String> {
   load_apps().await?;
   let ui = |err: UiError| err.name().to_owned();
   let root =
      Node::create(TAG_PAGE, &Component::Column(stack(Space::Md, Align::Stretch))).map_err(ui)?;
   let top = Node::create(TAG_PAGE, &Component::Row(stack(Space::Sm, Align::Center))).map_err(ui)?;
   top.insert(
      &Node::create(TAG_SEARCH, &Component::Input(Input {
         initial:     String::new(),
         placeholder: "Search games".to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }))
      .map_err(ui)?,
      None,
   );
   top.insert(
      &Node::create(TAG_FAVORITES_ONLY, &button("★ Favorites", ButtonStyle::Pill, false))
         .map_err(ui)?,
      None,
   );
   top.insert(
      &Node::create(TAG_STOP, &button("Stop all", ButtonStyle::Danger, false)).map_err(ui)?,
      None,
   );
   root.insert(&top, None);
   let status = Node::create(TAG_PAGE, &text(&status_line(), TextStyle::Muted)).map_err(ui)?;
   root.insert(&status, None);
   root.insert(
      &Node::create(TAG_PAGE, &text(
         "Idle adds the game to the Games setting's list for this session. Star games to use \
          them with My favorites rotation.",
         TextStyle::Muted,
      ))
      .map_err(ui)?,
      None,
   );
   let list =
      Node::create(TAG_PAGE, &Component::Column(stack(Space::Xs, Align::Stretch))).map_err(ui)?;
   root.insert(&list, None);
   let mounted = open_page("Game Browser", &root).map_err(ui)?;
   STATE.with_borrow_mut(|state| {
      state.browser = Some(Browser {
         _mounted: Some(mounted),
         list: Some(list),
         status: Some(status),
         ..Browser::default()
      });
   });
   refresh_list();
   Ok(())
}

/// Idles or stops one game from the browser. Settings can't be written from
/// here, so a browser pick rides on rotation's slot: it shows until the next
/// switch, or until the Games setting changes.
async fn toggle_game(app: App) {
   let idled = idled_ids().contains(&app.id);
   if idled {
      let options = Options::load();
      if options.rotation != Rotation::Off || rotation_game().as_deref() == Some(app.id.as_str()) {
         set_rotation_game(None);
      }
      STATE.with_borrow_mut(|state| {
         state
            .activities
            .retain(|(json, _)| !json.contains(&format!("\"application_id\":{}", app.id.to_json())));
      });
      if wanted(&options).iter().any(|entry| entry == &app.id || entry.eq_ignore_ascii_case(&app.name)) {
         toast("GameIdler: this game is in the Games setting, remove it there to stop it for good");
      }
      push_now().await;
   } else {
      set_rotation_game(Some(&app.id));
      if Options::load().rotation == Rotation::Off {
         STATE.with_borrow_mut(|state| {
            let start = now();
            state.activities = vec![(activity(&app, start), start)];
         });
         push_now().await;
      } else {
         REVISION.set(REVISION.get() + 1);
         apply().await;
      }
   }
   refresh_list();
}

/// Sends the activity list as it stands, without re-reading the settings.
async fn push_now() {
   REVISION.set(REVISION.get() + 1);
   redraw_status();
   publish().await;
}

fn toggle_star(app: &App) {
   let mut starred = favorites();
   if let Some(at) = starred.iter().position(|id| id == &app.id) {
      starred.remove(at);
   } else {
      starred.push(app.id.clone());
   }
   set_favorites(&starred);
   refresh_list();
}

struct GameIdler;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_read, discord_write, gateway_send],
   description: "Shows any detectable PC game as being played, without launching it (Desktop)",
   version: "1.0.1",
   author: "Cindercord",
)]
impl Plugin for GameIdler {
   async fn init() -> Result<(), String> {
      define_settings();
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't add games to presence updates: {err:?}"))?;
      STATE.with_borrow_mut(|state| state.frames = Some(frames));
      // Discord may not be up yet, and sends its presence itself once it is.
      WARNED.set(true);
      update_rotation(false).await;
      apply().await;
      WARNED.set(false);
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      match key {
         OptionsKey::Games => {
            REVISION.set(REVISION.get() + 1);
            apply().await;
         },
         OptionsKey::Rotation => update_rotation(true).await,
         OptionsKey::RotateMinutes => update_rotation(false).await,
      }
      refresh_list();
   }

   async fn setting_pressed(key: String) {
      if key == BROWSE_KEY
         && let Err(err) = open().await
      {
         toast(&format!("GameIdler: {err}"));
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
         TAG_APPLY => {
            sleep(300).await;
            if id == REVISION.get() {
               apply().await;
            }
         },
         TAG_ROTATE => {
            loop {
               let mut left = rotate_minutes(&Options::load()) * 60_000;
               while left > 0 {
                  let chunk = left.min(3_600_000);
                  sleep(u32::try_from(chunk).unwrap_or(3_600_000)).await;
                  if id != ROTATION.get() {
                     return;
                  }
                  left -= chunk;
               }
               if !rotate(false).await && Options::load().rotation == Rotation::Off {
                  return;
               }
               refresh_list();
            }
         },
         _ => {},
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_PAGE, Event::Dismissed) => STATE.with_borrow_mut(|state| state.browser = None),
         (TAG_SEARCH, Event::Input(value) | Event::Submit(value)) => {
            STATE.with_borrow_mut(|state| {
               if let Some(browser) = state.browser.as_mut() {
                  browser.query = value;
               }
            });
            refresh_list();
         },
         (TAG_FAVORITES_ONLY, Event::Press) => {
            STATE.with_borrow_mut(|state| {
               if let Some(browser) = state.browser.as_mut() {
                  browser.starred = !browser.starred;
               }
            });
            refresh_list();
         },
         (TAG_STOP, Event::Press) => {
            set_rotation_game(None);
            STATE.with_borrow_mut(|state| state.activities.clear());
            push_now().await;
            if !Options::load().games.trim().is_empty() || Options::load().rotation != Rotation::Off {
               toast("GameIdler: stopped. Clear Games and turn Rotation off to keep it stopped");
            }
            refresh_list();
         },
         (tag, Event::Press) if tag >= TAG_ROW => {
            let index = ((tag - TAG_ROW) / 2) as usize;
            let star = (tag - TAG_ROW) % 2 == 1;
            let app = STATE.with_borrow(|state| {
               state.browser.as_ref().and_then(|browser| browser.shown.get(index).cloned())
            });
            if let Some(app) = app {
               if star {
                  toggle_star(&app);
               } else {
                  toggle_game(app).await;
               }
            }
         },
         _ => {},
      }
   }
}
