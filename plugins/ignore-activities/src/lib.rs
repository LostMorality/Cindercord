//! Port of Vencord's IgnoreActivities by Nuckyz and Cookie.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/ignoreActivities

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   gateway_send_handler::Verdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   discord_write::command,
   gateway_send::{
      SendHook,
      intercept,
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
   settings::{
      self,
      Field,
      FieldKind,
      Value as SettingValue,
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
      Button,
      ButtonStyle,
      Component,
      Label,
      Mounted,
      Node,
      Space,
      Stack,
      UiError,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   DecorationsKind,
   GamesOp,
   MenusKind,
   NoticesOp,
   Pin,
   PinLayer,
   PluginStoreOp,
   SendOp,
   SettingsPagesOp,
   Slot,
   Surface,
   ToastKind,
   pin_ids,
   toast_args,
};

/// The details of the status the host sets for a moment to have Discord send
/// its presence again, for `publish_presence`. Nobody is to see it.
const REFRESH: &str = "presence-refresh";
const FIELDS: &str =
   r#"{"fields":{"idsList":{"placeholder":"235834946571337729, 343383572805058560"}}}"#;
/// Typing in the list settles before Discord is asked for its presence.
const SETTLE_MS: u32 = 600;
/// The notice of the settings page that the import button is drawn in place
/// of.
const IMPORT: &str = "importCustomRPC";
/// Where the ignored activities are kept, as `[{id, name, type}]`.
const IGNORED: &str = "ignoredActivities";
/// The More menu of a game on the Registered Games page.
const GAME_MENU: &str = "registered-game";
const TOGGLE: &str = "ignore-activities-toggle-activity";
/// The box of an activity in the app launcher, which has its application's id
/// in the name.
const ACTIVITY_BOX: &str = "launcher-search-activity-*";
const EYE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="M480-320q75 0 127.5-52.5T660-500q0-75-52.5-127.5T480-680q-75 0-127.5 52.5T300-500q0 75 52.5 127.5T480-320Zm0-72q-45 0-76.5-31.5T372-500q0-45 31.5-76.5T480-608q45 0 76.5 31.5T588-500q0 45-31.5 76.5T480-392Zm0 192q-146 0-266-81.5T40-500q54-137 174-218.5T480-800q146 0 266 81.5T920-500q-54 137-174 218.5T480-200Zm0-300Zm0 220q113 0 207.5-59.5T832-500q-50-101-144.5-160.5T480-720q-113 0-207.5 59.5T128-500q50 101 144.5 160.5T480-280Z"/></svg>"#;
const EYE_OFF: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="m644-428-58-58q9-47-27-88t-93-32l-58-58q17-8 34.5-12t37.5-4q75 0 127.5 52.5T660-500q0 20-4 37.5T644-428Zm128 126-58-56q38-29 67.5-63.5T832-500q-50-101-143.5-160.5T480-720q-29 0-57 4t-55 12l-62-62q41-17 84-25.5t90-8.5q151 0 269 83.5T920-500q-23 59-60.5 109.5T772-302Zm20 246L624-222q-35 11-70.5 16.5T480-200q-151 0-269-83.5T40-500q21-53 53-98.5t73-81.5L56-792l56-56 736 736-56 56ZM222-624q-29 26-53 57t-41 67q50 101 143.5 160.5T480-280q20 0 39-2.5t39-5.5l-36-38q-11 3-21 4.5t-21 1.5q-75 0-127.5-52.5T300-500q0-11 1.5-21t4.5-21l-84-82Zm319 93Zm-151 75Z"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Presence,
   Recalculate,
   Card,
   Import,
   Rows,
   Pressed,
   Eye,
}

/// What an ignored activity is, by its number in the original.
const GAME: u64 = 0;
const EMBEDDED: u64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Ignored {
   /// The application's, or the path of a game that has none.
   id:   String,
   name: String,
   kind: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum FilterMode {
   #[choice(value = "0", label = "Whitelist")]
   Whitelist,
   #[choice(value = "1", label = "Blacklist")]
   Blacklist,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "listMode",
      title = "List Mode",
      description = "Change the mode of the filter list",
      default = FilterMode::Whitelist
   )]
   list_mode:        FilterMode,
   #[setting(
      key = "idsList",
      title = "Filter List",
      description = "Comma separated list of activity IDs to filter (Useful for filtering \
                     specific RPC activities and CustomRPC",
      default = "",
      multiline
   )]
   ids_list:         String,
   #[setting(
      key = "ignorePlaying",
      title = "Ignore Playing",
      description = "Ignore all playing activities (These are usually game and RPC activities)",
      default = false
   )]
   ignore_playing:   bool,
   #[setting(
      key = "ignoreStreaming",
      title = "Ignore Streaming",
      description = "Ignore all streaming activities",
      default = false
   )]
   ignore_streaming: bool,
   #[setting(
      key = "ignoreListening",
      title = "Ignore Listening",
      description = "Ignore all listening activities (These are usually Spotify activities)",
      default = false
   )]
   ignore_listening: bool,
   #[setting(
      key = "ignoreWatching",
      title = "Ignore Watching",
      description = "Ignore all watching activities",
      default = false
   )]
   ignore_watching:  bool,
   #[setting(
      key = "ignoreCompeting",
      title = "Ignore Competing",
      description = "Ignore all competing activities (These are normally special game activities)",
      default = false
   )]
   ignore_competing: bool,
}

impl Options {
   fn ignores(&self, kind: Option<u64>, application: Option<&str>) -> bool {
      if application.is_some_and(|id| !id.is_empty() && self.lists(id)) {
         return self.list_mode == FilterMode::Blacklist;
      }
      match kind {
         Some(0) => self.ignore_playing,
         Some(1) => self.ignore_streaming,
         Some(2) => self.ignore_listening,
         Some(3) => self.ignore_watching,
         Some(5) => self.ignore_competing,
         _ => false,
      }
   }

   fn lists(&self, id: &str) -> bool {
      self.ids_list.split(',').any(|listed| listed.trim() == id)
   }
}

thread_local! {
   static FRAMES: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   static CARD: RefCell<Option<(Node, Mounted)>> = const { RefCell::new(None) };
   static REVISION: Cell<u64> = const { Cell::new(0) };
   static WARNED: Cell<bool> = const { Cell::new(false) };
   static SKIPPED: RefCell<Vec<Ignored>> = const { RefCell::new(Vec::new()) };
   static MENU: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static EYES: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

fn load_ignored() -> Vec<Ignored> {
   storage::get(IGNORED)
      .and_then(|json| Value::parse(&json))
      .map(|list| {
         list
            .items()
            .into_iter()
            .filter_map(|one| {
               Some(Ignored {
                  id:   one.get("id")?.text()?,
                  name: one.get("name").and_then(|name| name.text()).unwrap_or_default(),
                  kind: one.get("type")?.unsigned()?,
               })
            })
            .collect()
      })
      .unwrap_or_default()
}

fn save_ignored(all: &[Ignored]) {
   let list = all
      .iter()
      .map(|one| {
         format!(
            r#"{{"id":{},"name":{},"type":{}}}"#,
            one.id.to_json(),
            one.name.to_json(),
            one.kind
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   if storage::set(IGNORED, &format!("[{list}]")).is_err() {
      write(Level::Warn, "the ignored activities weren't saved");
   }
}

/// Leaves out the ignored games Discord no longer lists. Without its list,
/// they all stay.
fn forget_gone(all: &mut Vec<Ignored>) {
   if all.is_empty() {
      return;
   }
   let Some(games) = call(Surface::Games.name(), GamesOp::Seen.name(), "{}")
      .ok()
      .and_then(|answer| Value::parse(&answer))
   else {
      return;
   };
   let seen = games
      .items()
      .into_iter()
      .flat_map(|game| ["id", "exe_path"].map(|key| game.get(key).and_then(|value| value.text())))
      .flatten()
      .collect::<Vec<_>>();
   let before = all.len();
   all.retain(|one| one.kind != GAME || seen.contains(&one.id));
   if all.len() != before {
      save_ignored(all);
   }
}

/// Ignores the activity, or no longer.
fn toggle(activity: Ignored) {
   let all = SKIPPED.with_borrow_mut(|all| {
      match all.iter().position(|one| one.id == activity.id) {
         Some(at) => {
            all.remove(at);
         },
         None => all.push(activity),
      }
      all.clone()
   });
   save_ignored(&all);
   show_eyes();
   ask_again();
}

/// The game the menu's `context` is about.
fn game_of(context: &Value) -> Option<Ignored> {
   let text = |key: &str| {
      context
         .get(key)
         .and_then(|value| value.text())
         .filter(|text| !text.is_empty())
   };
   Some(Ignored {
      id:   text("id").or_else(|| text("exe_path"))?,
      name: text("name").unwrap_or_default(),
      kind: GAME,
   })
}

/// The eyes on the app launcher's activities, one for those that show and one
/// for those that don't.
fn show_eyes() {
   let ignored = SKIPPED.with_borrow(|all| {
      all.iter()
         .filter_map(|one| one.id.parse::<u64>().ok())
         .collect::<Vec<_>>()
   });
   let on = Pin {
      on: ACTIVITY_BOX,
      without: &ignored,
      size: Some(24.0),
      icon: &[PinLayer {
         svg:   EYE,
         color: None,
      }],
      color: Some("interactive-icon-default"),
      tooltip: Some("Disable Activity"),
      press: true,
      ..Pin::default()
   };
   let off = Pin {
      ids: &ignored,
      without: &[],
      icon: &[PinLayer {
         svg:   EYE_OFF,
         color: None,
      }],
      color: Some("status-danger"),
      tooltip: Some("Enable Activity"),
      ..on
   };
   let mut eyes = Vec::new();
   for pin in std::iter::once(on).chain((!ignored.is_empty()).then_some(off)) {
      match listen(
         Hook::Eye.into(),
         Surface::Decorations.name(),
         DecorationsKind::Pin.name(),
         &pin.json(),
      ) {
         Ok(eye) => eyes.push(eye),
         Err(err) => {
            write(Level::Info, &format!("no eyes in the app launcher: {}", err.name()));
            break;
         },
      }
   }
   EYES.set(eyes);
}

fn add_menu() {
   let mut menu = Vec::new();
   for (hook, kind) in [(Hook::Rows, MenusKind::Rows), (Hook::Pressed, MenusKind::Pressed)] {
      match listen(
         hook.into(),
         Surface::Menus.name(),
         kind.name(),
         &format!(r#"{{"target":"{GAME_MENU}"}}"#),
      ) {
         Ok(listener) => menu.push(listener),
         Err(err) => {
            return write(Level::Info, &format!("no row for a game: {}", err.name()));
         },
      }
   }
   MENU.set(menu);
}

/// Has Discord send its presence again once the changes settle.
fn ask_again() {
   let revision = REVISION.get() + 1;
   REVISION.set(revision);
   defer(Hook::Recalculate.into(), revision);
}

/// Whether an activity is one of `all`, by its application, or by name for a
/// game without one.
fn skips(all: &[Ignored], options: &Options, application: Option<&str>, name: Option<&str>) -> bool {
   match application {
      Some(id) => {
         all.iter().any(|one| one.id == id)
            && !(options.list_mode == FilterMode::Whitelist && options.lists(id))
      },
      None => {
         all.iter().any(|one| {
            one.kind == GAME
               && one.id.bytes().any(|byte| !byte.is_ascii_digit())
               && name == Some(one.name.as_str())
         })
      },
   }
}

/// Presence update `data` without the ignored activities, or None when it has
/// none of them.
fn filtered(data: &str) -> Option<String> {
   let value = Value::parse(data)?;
   let all = value.get("activities")?.items();
   let options = Options::load();
   let skipped = SKIPPED.with_borrow(Clone::clone);
   let kept = all
      .iter()
      .filter(|activity| {
         let text = |key: &str| activity.get(key).and_then(|value| value.text());
         let application = text("application_id");
         text("details").as_deref() != Some(REFRESH)
            && !options.ignores(
               activity.get("type").and_then(|kind| kind.unsigned()),
               application.as_deref(),
            )
            && !skips(
               &skipped,
               &options,
               application.as_deref(),
               text("name").as_deref(),
            )
      })
      .map(Value::to_text)
      .collect::<Vec<_>>();
   if kept.len() == all.len() {
      return None;
   }
   value
      .set("activities", &format!("[{}]", kept.join(",")))
      .then(|| value.to_text())
}

/// Has Discord send its presence again, unless a newer change does.
async fn recalculate(revision: u64) {
   sleep(SETTLE_MS).await;
   if REVISION.get() != revision {
      return;
   }
   let asked = command("publish_presence".to_owned(), "{}".to_owned()).await;
   if let Err(err) = asked
      && !WARNED.replace(true)
   {
      write(
         Level::Info,
         &format!("applies with the next presence update: {err}"),
      );
   }
}

/// The settings with the import button above them.
fn define_settings() {
   let mut page = vec![Field {
      key:         IMPORT.to_owned(),
      title:       String::new(),
      description: None,
      kind:        FieldKind::Notice(false),
   }];
   page.extend(Options::specs().into_iter().map(|spec| {
      Field {
         key:         spec.key,
         title:       spec.title,
         description: spec.description,
         kind:        FieldKind::Basic(spec.kind),
      }
   }));
   define_page(&page);
}

fn import_card() -> Result<(Node, Mounted), UiError> {
   let stack = |gap, align| Stack {
      gap,
      align,
      wrap: false,
   };
   let column = Component::Column(stack(Space::Lg, Align::Stretch));
   let card = Node::create(Hook::Card.into(), &column)?;
   let text = Label {
      text:    "Import the application id of the CustomRPC plugin to the filter list".to_owned(),
      size:    14,
      weight:  400,
      color:   Some("text-default".to_owned()),
      opacity: 1.0,
      clip:    false,
   };
   card.insert(&Node::create_label(Hook::Card.into(), &text)?, None);
   // A row, so the button is no wider than its label.
   let row = Node::create(Hook::Card.into(), &Component::Row(stack(Space::None, Align::Center)))?;
   let button = Component::Button(Button {
      label:    "Import CustomRPC ID".to_owned(),
      icon:     None,
      style:    ButtonStyle::Primary,
      active:   false,
      disabled: false,
   });
   row.insert(&Node::create(Hook::Import.into(), &button)?, None);
   card.insert(&row, None);
   let mounted = mount(&format!("{}:{IMPORT}", Slot::SettingsPage.name()), &card)?;
   Ok((card, mounted))
}

/// `list` with `id` in it, `None` when it is there already.
fn with_id(list: &str, id: &str) -> Option<String> {
   let mut ids = Vec::new();
   for listed in list.split(',').map(str::trim) {
      if !listed.is_empty() && !ids.contains(&listed) {
         ids.push(listed);
      }
   }
   if ids.contains(&id) {
      return None;
   }
   ids.push(id);
   Some(ids.join(", "))
}

fn complain(text: &str) {
   let args = toast_args(text, ToastKind::Critical);
   if call(Surface::Notices.name(), NoticesOp::Toast.name(), &args).is_err() {
      toast(text);
   }
}

fn import() {
   let id = call(
      Surface::PluginStore.name(),
      PluginStoreOp::Shared.name(),
      "{\"plugin\":\"custom-rpc\",\"key\":\"appID\"}",
   )
   .ok()
   .and_then(|answer| Value::parse(&answer)?.get("value")?.text())
   .filter(|id| !id.is_empty());
   let Some(id) = id else {
      return complain("CustomRPC application ID is not set.");
   };
   match with_id(&Options::load().ids_list, &id) {
      Some(list) => {
         if !settings::set("idsList", &SettingValue::Text(list)) {
            write(Level::Warn, "the filter list wasn't saved");
         }
      },
      None => complain("CustomRPC application ID is already added."),
   }
}

struct IgnoreActivities;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [gateway_send, discord_write, surfaces],
   description: "Ignore activities from showing up on your status ONLY. You can configure which \
                 ones are specifically ignored from the Registered Games and Activities tabs, or \
                 use the general settings below",
   version: "1.0.0",
   min_sunbird: "2026.12.19.2012",
   author: "Nuckyz, Cookie",
)]
impl Plugin for IgnoreActivities {
   async fn init() -> Result<(), String> {
      define_settings();
      match import_card() {
         Ok(card) => CARD.set(Some(card)),
         Err(err) => write(Level::Info, &format!("no import button: {}", err.name())),
      }
      let hook = intercept(Hook::Presence.into(), SendOp::PresenceUpdate.op())
         .map_err(|err| format!("can't filter presence updates: {err:?}"))?;
      FRAMES.set(Some(hook));
      let _ = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      );
      let mut ignored = load_ignored();
      forget_gone(&mut ignored);
      SKIPPED.set(ignored);
      add_menu();
      show_eyes();
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      ask_again();
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::Rows {
         return None;
      }
      let game = game_of(&Value::parse(&payload)?.get("context")?)?;
      let shows = SKIPPED.with_borrow(|all| all.iter().all(|one| one.id != game.id));
      Some(format!(
         r#"[{{"id":"{TOGGLE}","label":"Enable Activity","checked":{shows}}}]"#
      ))
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      match tag {
         Hook::Pressed => {
            let game = Value::parse(&payload)
               .filter(|payload| {
                  payload.get("id").and_then(|id| id.text()).as_deref() == Some(TOGGLE)
               })
               .and_then(|payload| game_of(&payload.get("context")?));
            if let Some(game) = game {
               toggle(game);
            }
         },
         Hook::Eye => {
            if let Some(id) = pin_ids(&payload).first() {
               toggle(Ignored {
                  id:   id.to_string(),
                  name: String::new(),
                  kind: EMBEDDED,
               });
            }
         },
         _ => {},
      }
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      if tag == Hook::Import && matches!(event, Event::Press) {
         import();
      }
   }

   async fn deferred(tag: Hook, revision: u64) {
      if tag == Hook::Recalculate {
         recalculate(revision).await;
      }
   }

   fn gateway_send(_tag: Hook, _op: u32, data: String) -> Verdict {
      filtered(&data).map_or(Verdict::Keep, Verdict::Replace)
   }
}
