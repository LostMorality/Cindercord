//! Equicord's PlatformSpoofer+: pick what platform other people see you on.
//! The identify the client sends on connect gets the picked platform's
//! properties through the `presence` surface's `identify` filter, and with
//! "Spoof Requests" on, the client's web requests get them too.
//!
//! A pick applies the next time Discord connects from scratch, so it has it
//! reconnect at once through the `presence` surface's `reconnect`. That ends a
//! call, so in one it only happens after a yes. Where the client can't, the
//! pick waits for a restart.

mod panel;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use panel::Panel;
use sunbird::plugin::{
   commands::{
      Choice as CommandChoice,
      ChoiceValue,
      Command,
      CommandOption,
      CommandShape,
      Invocation,
      OptionKind,
      OptionValue,
      Outcome,
      declare_command,
   },
   gateway::{
      Filter,
      OwnVoice,
      Payload,
      Subscription,
      own_voice_state,
      subscribe,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   plugins::all,
   settings::{
      Value as SettingValue,
      cancel_restart,
      request_restart,
      set as set_setting,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Space,
      Stack,
      UiError,
      add_menu_action,
      choose,
      mount,
      open_button_menu,
      toast,
   },
};
use sunbird_sdk::{
   ComposerKind,
   Event as Dispatch,
   MenusKind,
   NoticesOp,
   PresenceKind,
   PresenceOp,
   Slot,
   Surface,
   ToastKind,
   toast_args,
};

const TAG_IDENTIFY: u32 = 1;
const TAG_BUTTON: u32 = 2;
const TAG_MENU: u32 = 3;
const TAG_READY: u32 = 4;
const TAG_ROWS: u32 = 5;
const TAG_PRESSED: u32 = 6;
const TAG_IDENTIFIED: u32 = 7;
const TAG_COMMAND: u32 = 8;
const TAG_CONTEXT: u32 = 9;
const TAG_PICKER: u32 = 10;
const TAG_PICK: u32 = 11;
const TAG_INERT: u32 = 12;
const TAG_RECONNECT: u32 = 13;
const TAG_ASK: u32 = 14;
/// The least time between two reconnects, and before one, so quick picks share
/// the last one's.
const GAP_MS: u64 = 4000;
const SETTLE_MS: u64 = 300;
/// The accounts' sessions by dispatch name, with the platform of each.
const SESSIONS_REPLACE: &str = "SESSIONS_REPLACE";
/// The notice on the settings page the panel goes in place of.
const PANEL_KEY: &str = "status";
const ROW_LABEL: &str = "Show me as";
/// The row's id on the `menus` surface.
const ROW: &str = "platform-spoofer";
const PLATFORM_KEY: &str = "platform";
const REQUESTS_KEY: &str = "spoofRequests";
const LAST_KEY: &str = "lastSpoof";
const CONFIRMED_KEY: &str = "requestsConfirmed";
/// When the last spoofed identify left, until Discord answers it.
const WAITING_KEY: &str = "waitingSince";
/// Set while Discord refused the pick.
const REFUSED_KEY: &str = "refused";
/// Set from a pick that needs a new connection until that one is answered.
const VERIFY_KEY: &str = "verify";
/// Discord answers an identify within seconds, or signs the account out. One
/// still open this long after was refused.
const ANSWER_MS: u64 = 20_000;
/// The Equicord build of this plugin, which would spoof over this one.
const TWINS: [&str; 2] = ["eq-platformSpoofer", "eq-platformSpooferPlus"];

const WINDOWS_ONLY: &[&str] =
   &["os_version", "os_sdk_version", "os_build_revision", "os_version_is_release"];
const APP_ONLY: &[&str] = &[
   "client_version",
   "native_build_number",
   "os_arch",
   "app_arch",
   "client_launch_id",
   "launch_signature",
];

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Platform {
   #[choice(value = "off", label = "Real platform (off)")]
   Off,
   #[choice(value = "desktop", label = "Desktop")]
   Desktop,
   #[choice(value = "web", label = "Web")]
   Web,
   #[choice(value = "phone", label = "Phone")]
   Phone,
   #[choice(value = "console", label = "Console")]
   Console,
   #[choice(value = "vr", label = "VR headset")]
   Vr,
}

const ALL: [Platform; 6] = [
   Platform::Off,
   Platform::Desktop,
   Platform::Web,
   Platform::Phone,
   Platform::Console,
   Platform::Vr,
];

impl Platform {
   fn id(self) -> &'static str {
      match self {
         Self::Off => "off",
         Self::Desktop => "desktop",
         Self::Web => "web",
         Self::Phone => "phone",
         Self::Console => "console",
         Self::Vr => "vr",
      }
   }

   fn label(self) -> &'static str {
      match self {
         Self::Off => "Real platform (off)",
         Self::Desktop => "Desktop",
         Self::Web => "Web",
         Self::Phone => "Phone",
         Self::Console => "Console",
         Self::Vr => "VR headset",
      }
   }

   /// The client Discord lists a session on this platform as.
   fn shows(self) -> &'static str {
      match self {
         Self::Off | Self::Desktop => "desktop",
         Self::Web => "web",
         Self::Phone => "mobile",
         Self::Console => "embedded",
         Self::Vr => "vr",
      }
   }

   /// The platform in a sentence.
   fn named(self) -> &'static str {
      if self == Self::Off {
         "your real platform"
      } else {
         self.label()
      }
   }

   /// Reads a saved id, including the ones older versions and the original
   /// PlatformSpoofer used.
   fn from_id(id: &str) -> Option<Self> {
      Some(match id {
         "off" => Self::Off,
         "desktop" | "mac" | "linux" => Self::Desktop,
         "web" => Self::Web,
         "phone" | "android" | "ios" => Self::Phone,
         "console" | "xbox" | "playstation" => Self::Console,
         "vr" => Self::Vr,
         _ => return None,
      })
   }

   fn props(self) -> &'static [(&'static str, &'static str)] {
      match self {
         Self::Off => &[],
         Self::Desktop => &[("browser", "Discord Client")],
         Self::Web => {
            &[
               ("os", "Windows"),
               ("browser", "Chrome"),
               ("device", ""),
               (
                  "browser_user_agent",
                  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like \
                   Gecko) Chrome/142.0.0.0 Safari/537.36",
               ),
               ("browser_version", "142.0.0.0"),
               ("os_version", "10"),
            ]
         },
         Self::Phone => {
            &[
               ("os", "Android"),
               ("browser", "Discord Android"),
               ("device", "panther"),
               ("os_version", "34"),
               ("browser_user_agent", ""),
               ("browser_version", ""),
            ]
         },
         Self::Console => {
            &[
               ("os", "Xbox"),
               ("browser", "Discord Embedded"),
               ("device", ""),
               ("browser_user_agent", ""),
               ("browser_version", ""),
            ]
         },
         Self::Vr => {
            &[
               ("os", "android"),
               ("browser", "Discord VR"),
               ("device", "Discord VR"),
               ("browser_user_agent", ""),
               ("browser_version", ""),
            ]
         },
      }
   }

   fn drops(self) -> Vec<&'static str> {
      match self {
         Self::Off | Self::Desktop => Vec::new(),
         Self::Web | Self::Phone => {
            WINDOWS_ONLY
               .iter()
               .chain(APP_ONLY)
               .copied()
               .filter(|key| *key != "os_version")
               .collect()
         },
         Self::Console | Self::Vr => WINDOWS_ONLY.iter().chain(APP_ONLY).copied().collect(),
      }
   }

   /// `properties` as this platform sends them.
   fn spoof(self, properties: &Value) -> bool {
      let mut changed = false;
      for (key, value) in self.props() {
         changed |= properties.set(key, &value.to_json());
      }
      for key in self.drops() {
         changed |= properties.remove(key);
      }
      changed
   }

   /// The overrides alone, with each dropped key as `null`, for the request
   /// headers.
   fn overrides(self) -> String {
      let mut parts = self
         .props()
         .iter()
         .map(|(key, value)| format!("{}:{}", key.to_json(), value.to_json()))
         .collect::<Vec<_>>();
      parts.extend(self.drops().into_iter().map(|key| format!("{}:null", key.to_json())));
      format!("{{{}}}", parts.join(","))
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "platform",
      title = "Platform",
      description = "What platform other people see you on.",
      default = Platform::Phone
   )]
   platform:       Platform,
   #[setting(
      key = "showButton",
      title = "Show Button",
      description = "Show a button next to mute and deafen. Click it to flip between your real \
                     platform and your last spoofed one, right-click it to pick.",
      default = true
   )]
   show_button:    bool,
   #[setting(
      key = "spoofRequests",
      title = "Spoof Requests",
      description = "Also make Discord's normal web requests say you're on the spoofed platform, \
                     so they match. Riskier, read the warning first.",
      default = false
   )]
   spoof_requests: bool,
   #[setting(
      key = "status",
      title = "What Discord sees right now",
      description = "Send /platform on its own in a chat to see what you show as now."
   )]
   _status:        (),
}

#[derive(Default)]
struct State {
   identify: Option<Listener>,
   ready:    Option<Subscription>,
   sessions: Option<Subscription>,
   command:  Option<Command>,
   button:   Option<(Node, Mounted)>,
   menu:     Option<Action>,
   rows:     Vec<Listener>,
   /// Hears a right click on the button.
   context:  Option<Listener>,
   /// The menu open at the button.
   picker:   Option<(Node, Mounted)>,
   panel:    Option<Panel>,
}

/// A connection of the account, this one or another device's.
#[derive(Clone)]
struct Session {
   client: String,
   os:     String,
   mine:   bool,
}

/// How an account's live connection went through.
#[derive(Clone)]
struct Answered {
   platform: Platform,
   /// The client Discord lists its session as.
   shown:    Option<String>,
   /// The id of its session.
   id:       Option<String>,
   /// All of the account's, its own first.
   sessions: Vec<Session>,
   /// Whether the platform still has to be compared with what is shown.
   open:     bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   /// What the last identify said, of whichever account, `None` before one.
   static SENT: Cell<Option<Platform>> = const { Cell::new(None) };
   /// The reconnect that waits, by number, so a later one takes its place.
   static TURN: Cell<u64> = const { Cell::new(0) };
   static RECONNECTED: Cell<u64> = const { Cell::new(0) };
   static ASKING: Cell<bool> = const { Cell::new(false) };
   static HEARS_CONTEXT: Cell<bool> = const { Cell::new(false) };
   /// Discord's answers by account, as several can be connected at once.
   static ANSWERED: RefCell<HashMap<u64, Answered>> = RefCell::new(HashMap::new());
}

fn stored(key: &str) -> Option<Platform> {
   storage::get(key)
      .and_then(|json| Value::parse(&json))
      .and_then(|value| value.text())
      .and_then(|id| Platform::from_id(&id))
}

fn flag(key: &str) -> bool {
   storage::get(key).is_some_and(|json| json == "true")
}

fn current() -> Platform {
   Options::load().platform
}

/// The pick, with Desktop as off: the desktop app sends that already.
fn effective() -> Platform {
   match current() {
      Platform::Desktop => Platform::Off,
      platform => platform,
   }
}

/// Discord's answer to the account in front.
fn answered() -> Option<Answered> {
   let front = current_user()?;
   ANSWERED.with_borrow(|answered| answered.get(&front).cloned())
}

/// What the front account's connection shows, with Desktop as off like
/// [`effective`]. Before Discord answered it, what the last identify said.
fn sent() -> Platform {
   shows_as(
      answered()
         .map(|answer| answer.platform)
         .or_else(|| SENT.get()),
   )
}

fn shows_as(platform: Option<Platform>) -> Platform {
   match platform {
      None | Some(Platform::Desktop) => Platform::Off,
      Some(platform) => platform,
   }
}

fn last_spoof() -> Platform {
   stored(LAST_KEY)
      .filter(|platform| !matches!(platform, Platform::Off | Platform::Desktop))
      .unwrap_or(Platform::Phone)
}

fn show_toast(text: &str, kind: ToastKind) {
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

fn requests_on() -> bool {
   Options::load().spoof_requests && flag(CONFIRMED_KEY)
}

/// Has the web requests say what the live connection said, or before one what
/// it will say.
fn apply_requests() {
   let platform = SENT.get().unwrap_or_else(effective);
   let properties = if requests_on() && !flag(REFUSED_KEY) && platform != Platform::Off {
      platform.overrides()
   } else {
      "null".to_owned()
   };
   match call(
      Surface::Presence.name(),
      PresenceOp::SetSuperProperties.name(),
      &format!("{{\"properties\":{properties}}}"),
   ) {
      Ok(_) | Err(UiError::NotFoundInThisBuild) => {},
      Err(err) => write(Level::Warn, &format!("set-super-properties: {}", err.name())),
   }
}

fn icon(platform: Platform) -> String {
   let path = match platform {
      Platform::Off | Platform::Desktop => {
         "M4 3a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h6v2H7a1 1 0 1 0 0 2h10a1 1 0 1 0 0-2h-3v-2h6a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2H4Zm0 2h16v10H4V5Z"
      },
      Platform::Web => {
         "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Zm6.9 9h-3a15.6 15.6 0 0 0-1.4-6.1A8 8 0 0 1 18.9 11ZM12 4.1c.9 1.2 1.8 3.6 1.9 6.9h-3.8c.1-3.3 1-5.7 1.9-6.9ZM9.5 4.9A15.6 15.6 0 0 0 8.1 11h-3a8 8 0 0 1 4.4-6.1ZM5.1 13h3a15.6 15.6 0 0 0 1.4 6.1A8 8 0 0 1 5.1 13Zm6.9 6.9c-.9-1.2-1.8-3.6-1.9-6.9h3.8c-.1 3.3-1 5.7-1.9 6.9Zm2.5-.8a15.6 15.6 0 0 0 1.4-6.1h3a8 8 0 0 1-4.4 6.1Z"
      },
      Platform::Phone => {
         "M8 1a3 3 0 0 0-3 3v16a3 3 0 0 0 3 3h8a3 3 0 0 0 3-3V4a3 3 0 0 0-3-3H8Zm0 2h8a1 1 0 0 1 1 1v14H7V4a1 1 0 0 1 1-1Zm3 16h2a1 1 0 1 1 0 2h-2a1 1 0 1 1 0-2Z"
      },
      Platform::Console => {
         "M7 6a6 6 0 0 0-5.9 7.2l.8 3.9A3 3 0 0 0 4.8 19.5c1 0 1.9-.5 2.4-1.3L8.5 16h7l1.3 2.2a2.8 2.8 0 0 0 5.1-1.1l.8-3.9A6 6 0 0 0 17 6H7Zm1 3a1 1 0 0 1 1 1v1h1a1 1 0 1 1 0 2H9v1a1 1 0 1 1-2 0v-1H6a1 1 0 1 1 0-2h1v-1a1 1 0 0 1 1-1Zm8 1a1 1 0 1 1 0 2 1 1 0 0 1 0-2Zm-2 2a1 1 0 1 1 0 2 1 1 0 0 1 0-2Z"
      },
      Platform::Vr => {
         "M5 6a4 4 0 0 0-4 4v4a4 4 0 0 0 4 4h2.6a3 3 0 0 0 2.5-1.3l.7-1a1.5 1.5 0 0 1 2.4 0l.7 1a3 3 0 0 0 2.5 1.3H19a4 4 0 0 0 4-4v-4a4 4 0 0 0-4-4H5Zm2 4a2 2 0 1 1 0 4 2 2 0 0 1 0-4Zm10 0a2 2 0 1 1 0 4 2 2 0 0 1 0-4Z"
      },
   };
   format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="currentColor"><path d="{path}"/></svg>"#
   )
}

/// What the tooltip says of a right click, where the client tells of one.
fn right_click() -> &'static str {
   if HEARS_CONTEXT.get() {
      ", right-click to pick"
   } else {
      ""
   }
}

fn tooltip() -> String {
   let (pick, sent) = (effective(), sent());
   if flag(REFUSED_KEY) {
      return format!(
         "Discord refused {}, so you're on your real platform. Click to try again{}.",
         pick.label(),
         right_click()
      );
   }
   let next = if pick == Platform::Off {
      last_spoof()
   } else {
      Platform::Off
   };
   let click = format!("Click for {}{}.", next.named(), right_click());
   if pick != sent {
      return format!(
         "Picked {}, still showing as {} until Discord reconnects. {click}",
         pick.named(),
         sent.named()
      );
   }
   if pick == Platform::Off {
      format!("Showing your real platform. {click}")
   } else {
      format!("Showing as {}. {click}", pick.label())
   }
}

fn button_component() -> Component {
   let shown = if flag(REFUSED_KEY) {
      Platform::Off
   } else {
      sent()
   };
   Component::Button(Button {
      label:    tooltip(),
      icon:     Some(Icon::Svg(icon(shown))),
      style:    ButtonStyle::Icon,
      active:   shown != Platform::Off,
      disabled: false,
   })
}

/// Draws the button and the panel as things are now.
fn sync() {
   sync_button();
   let panel = STATE.with_borrow_mut(|state| state.panel.take());
   if let Some(mut panel) = panel {
      if let Err(err) = panel.redraw() {
         write(Level::Warn, &format!("the panel: {}", err.name()));
      }
      STATE.with_borrow_mut(|state| state.panel = Some(panel));
   }
}

/// Opens the platforms as a menu at the button.
fn open_picker() -> Result<(), UiError> {
   let root = Node::create(
      TAG_PICKER,
      &Component::Column(Stack {
         gap:   Space::None,
         align: Align::Stretch,
         wrap:  false,
      }),
   )?;
   let rows = Node::create_radio(TAG_PICK, &Select {
      entries:  ALL
         .iter()
         .map(|platform| {
            SelectEntry {
               value: platform.id().to_owned(),
               label: platform.label().to_owned(),
            }
         })
         .collect(),
      selected: Some(current().id().to_owned()),
   })?;
   root.insert(&rows, None);
   STATE.with_borrow_mut(|state| {
      state.picker = None;
      let (_, button) = state.button.as_ref().ok_or(UiError::Failed)?;
      let menu = open_button_menu(button, &root)?;
      state.picker = Some((root, menu));
      Ok(())
   })
}

fn sync_button() {
   let show = Options::load().show_button;
   STATE.with_borrow_mut(|state| {
      if !show {
         state.button = None;
         return;
      }
      if let Some((node, _)) = &state.button {
         let _ = node.update(&button_component());
         return;
      }
      let placed = Node::create(TAG_BUTTON, &button_component())
         .and_then(|node| mount(Slot::AccountActions.name(), &node).map(|held| (node, held)));
      match placed {
         Ok(pair) => state.button = Some(pair),
         Err(err) => write(Level::Info, &format!("no account button: {}", err.name())),
      }
   });
}

/// Saves the pick as the settings page does, which then calls [`picked`].
fn pick(platform: Platform) {
   if platform == current()
      || !set_setting(PLATFORM_KEY, &SettingValue::Text(platform.id().to_owned()))
   {
      picked();
   }
}

/// Takes up the platform in the settings.
fn picked() {
   storage::delete(REFUSED_KEY);
   storage::delete(WAITING_KEY);
   if differs() {
      let _ = storage::set(VERIFY_KEY, "true");
      // The question outlasts the command or the click it comes from.
      defer(TAG_ASK, 0);
   }
}

/// Takes the pick up everywhere but on the live connection. Answers whether
/// that one still shows another.
fn differs() -> bool {
   let platform = effective();
   if platform != Platform::Off {
      let _ = storage::set(LAST_KEY, &platform.id().to_json());
   }
   sync();
   apply_requests();
   if platform == sent() {
      storage::delete(VERIFY_KEY);
      cancel_restart();
      TURN.set(TURN.get() + 1);
      return false;
   }
   true
}

/// The voice channel or DM the account in front is in a call in.
fn own_call() -> Option<u64> {
   match own_voice_state() {
      OwnVoice::Joined(state) => Some(state.channel),
      OwnVoice::Unknown | OwnVoice::Outside => None,
   }
}

/// Whether a reconnect can end a call, also while Discord hasn't told.
fn may_end_call() -> bool {
   !matches!(own_voice_state(), OwnVoice::Outside)
}

/// Connects anew for the pick, in a call only after a yes.
async fn ask_to_reconnect() {
   if !may_end_call() {
      reconnect(None).await;
      return;
   }
   if ASKING.replace(true) {
      return;
   }
   let title = "Leave your call?";
   let body = "Changing platform reconnects Discord as a new session. That drops your voice call \
               and ends any stream. Your pick is saved either way and applies the next time \
               Discord fully reconnects, like after a restart.";
   let answer = choose(Some(title.to_owned()), Some(body.to_owned()), vec![
      Choice {
         label:  "Reconnect now".to_owned(),
         icon:   None,
         danger: true,
      },
      Choice {
         label:  "Later".to_owned(),
         icon:   None,
         danger: false,
      },
   ])
   .await;
   ASKING.set(false);
   if answer == Some(0) {
      reconnect(own_call()).await;
   }
}

/// Connects anew, unless the pick changed back or a call other than `agreed`
/// was joined while it waited.
async fn reconnect(agreed: Option<u64>) {
   let turn = TURN.get() + 1;
   TURN.set(turn);
   let since = now().saturating_sub(RECONNECTED.get());
   let wait = GAP_MS.saturating_sub(since).max(SETTLE_MS);
   sleep(u32::try_from(wait).unwrap_or(u32::MAX)).await;
   if TURN.get() != turn || effective() == sent() {
      return;
   }
   if own_call().is_some_and(|call| agreed != Some(call)) {
      defer(TAG_ASK, 0);
      return;
   }
   RECONNECTED.set(now());
   let done = call(
      Surface::Presence.name(),
      PresenceOp::Reconnect.name(),
      "{}",
   );
   if done.as_deref().is_ok_and(|json| json == "true") {
      return;
   }
   if let Err(err) = done {
      write(Level::Info, &format!("no reconnect: {}", err.name()));
   }
   request_restart();
   show_toast(
      "Couldn't reconnect to Discord. Your platform changes the next time Discord connects.",
      ToastKind::Critical,
   );
}

/// The properties an identify should carry, or None to send it as it is.
/// Discord signs an account out over an identify it refuses, so after one that
/// was never answered the real platform goes out.
fn identify(payload: &str) -> Option<String> {
   let properties = Value::parse(payload)?.get("properties")?;
   let platform = current();
   let real = platform == Platform::Off
      || (platform == Platform::Desktop
         && properties.get("browser").and_then(|b| b.text()).as_deref() == Some("Discord Client"));
   let at = now();
   let mut refused = false;
   let waiting = storage::get(WAITING_KEY).and_then(|json| json.parse::<u64>().ok());
   if !real && waiting.is_some_and(|since| at.saturating_sub(since) > ANSWER_MS) {
      refused = true;
      let _ = storage::set(REFUSED_KEY, "true");
      storage::delete(VERIFY_KEY);
   }
   let spoofing = !real && !flag(REFUSED_KEY) && platform.spoof(&properties);
   // Only a READY listener can tell that Discord answered.
   if spoofing && STATE.with_borrow(|state| state.ready.is_some()) {
      // Retries keep the first time, or quick ones would never count as
      // refused.
      if waiting.is_none() {
         let _ = storage::set(WAITING_KEY, &at.to_string());
      }
   } else {
      storage::delete(WAITING_KEY);
   }
   SENT.set(Some(if spoofing { platform } else { Platform::Off }));
   defer(TAG_IDENTIFIED, u64::from(refused));
   spoofing.then(|| format!("{{\"properties\":{}}}", properties.to_text()))
}

/// The connections of `list`, the one with id `own` first.
fn sessions_of(list: &[Value], own: Option<&str>) -> Vec<Session> {
   let mut sessions = list
      .iter()
      .filter_map(|session| {
         let id = session.get("session_id")?.text()?;
         let info = session.get("client_info")?;
         let text = |key: &str| {
            info
               .get(key)
               .and_then(|value| value.text())
               .unwrap_or_default()
         };
         (id != "all").then(|| {
            Session {
               client: text("client"),
               os:     text("os"),
               mine:   own == Some(id.as_str()),
            }
         })
      })
      .collect::<Vec<_>>();
   sessions.sort_by_key(|session| !session.mine);
   sessions
}

/// Tells whether a new connection shows the platform it was made with.
fn check(answer: &mut Answered) {
   let Some(client) = answer.shown.as_deref().filter(|_| answer.open) else {
      return;
   };
   answer.open = false;
   let verify = flag(VERIFY_KEY);
   if answer.platform != Platform::Off && client != answer.platform.shows() {
      show_toast(
         &format!(
            "Discord still shows you on {}. It may not accept {}.",
            client_label(client),
            answer.platform.label()
         ),
         ToastKind::Critical,
      );
   } else if verify {
      show_toast(
         &format!("Discord now shows you on {}.", client_label(client)),
         ToastKind::Success,
      );
   }
   storage::delete(VERIFY_KEY);
}

/// Takes in a new list of an account's connections.
fn replaced(list: &[Value]) {
   let has = |own: &str| {
      list.iter().any(|session| {
         session
            .get("session_id")
            .and_then(|id| id.text())
            .as_deref()
            == Some(own)
      })
   };
   ANSWERED.with_borrow_mut(|answered| {
      let Some(answer) = answered
         .values_mut()
         .find(|answer| answer.id.as_deref().is_some_and(has))
      else {
         return;
      };
      answer.sessions = sessions_of(list, answer.id.as_deref());
      let shown = answer
         .sessions
         .iter()
         .find(|session| session.mine && !session.client.is_empty())
         .map(|session| session.client.clone());
      answer.shown = shown.or(answer.shown.take());
      check(answer);
   });
   sync();
}

fn client_label(client: &str) -> &str {
   match client {
      "desktop" => "Desktop",
      "web" => "Web",
      "mobile" => "Mobile",
      "embedded" => "Console",
      "vr" => "VR",
      "unknown" => "Unknown",
      other => other,
   }
}

fn declare() -> Option<Command> {
   declare_command(
      TAG_COMMAND,
      "platform",
      "Change what platform people see you on.",
      None,
      &CommandShape::Options(vec![CommandOption {
         name: "show-as".to_owned(),
         description: "Platform to show as. Leave empty to see what you show as now.".to_owned(),
         kind: OptionKind::Text,
         choices: ALL
            .iter()
            .map(|platform| {
               CommandChoice {
                  name:  platform.label().to_owned(),
                  value: ChoiceValue::Text(platform.id().to_owned()),
               }
            })
            .collect(),
         ..Default::default()
      }]),
   )
   .map_err(|err| write(Level::Info, &format!("no /platform: {err:?}")))
   .ok()
}

async fn confirm_requests() {
   if flag(CONFIRMED_KEY) {
      apply_requests();
      return;
   }
   let answer = choose(
      Some("Spoof web requests too?".to_owned()),
      Some(
         "Every request Discord sends will say you're on the platform you picked, not just your \
          live connection.\n\nDiscord picks some features and tests by platform from these \
          requests, so parts of Discord can change, go missing or break while this is on. It \
          also changes more of what Discord sees, so there's a higher chance it notices.\n\nIf \
          anything acts weird, turn this off again."
            .to_owned(),
      ),
      vec![
         Choice {
            label:  "Turn it on".to_owned(),
            icon:   None,
            danger: true,
         },
         Choice {
            label:  "Keep it off".to_owned(),
            icon:   None,
            danger: false,
         },
      ],
   )
   .await;
   if answer == Some(0) {
      let _ = storage::set(CONFIRMED_KEY, "true");
      apply_requests();
   } else {
      set_setting(REQUESTS_KEY, &SettingValue::Switch(false));
   }
}

fn menu_rows() -> Vec<Choice> {
   ALL.iter()
      .map(|platform| {
         Choice {
            label:  platform.label().to_owned(),
            icon:   None,
            danger: false,
         }
      })
      .collect()
}

/// The submenu on the `menus` surface, with a radio button on each pick.
fn surface_rows() -> String {
   let now = current();
   let children = ALL
      .iter()
      .map(|platform| {
         format!(
            r#"{{"id":"{}","label":"{}","checked":{},"radio":true}}"#,
            platform.id(),
            platform.label(),
            *platform == now
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   format!(r#"[{{"id":"{ROW}","label":"{ROW_LABEL}","apart":true,"children":[{children}]}}]"#)
}

/// Whether a `menus` surface payload is about the signed-in account.
fn on_self(payload: &Value) -> bool {
   let user = payload
      .get("context")
      .and_then(|context| context.get("user_id"))
      .and_then(|id| id.unsigned());
   user.is_some() && user == current_user()
}

/// Adds the rows through the `menus` surface, which draws which one is picked.
fn listen_rows() -> Result<Vec<Listener>, UiError> {
   let menus = Surface::Menus.name();
   let options = r#"{"target":"user","radios":true}"#;
   Ok(vec![
      listen(TAG_ROWS, menus, MenusKind::Rows.name(), options)?,
      listen(TAG_PRESSED, menus, MenusKind::Pressed.name(), options)?,
   ])
}

fn add_plain_menu() -> Option<Action> {
   add_menu_action(TAG_MENU, MenuTarget::User, &MenuAction {
      row:         Choice {
         label:  ROW_LABEL.to_owned(),
         icon:   None,
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    menu_rows(),
   })
   .map_err(|err| write(Level::Info, &format!("no user menu row: {}", err.name())))
   .ok()
}

struct PlatformSpoofer;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, surfaces, plugins],
   description: "A revival of the removed PlatformSpoofer. Pick what platform people see you on (phone, web, console and more), and stay logged in if Discord refuses it.",
   version: "1.1.1",
   min_sunbird: "2026.12.25.1200",
   author: "Cindercord",
   warning: "Discord doesn't allow this, so use it at your own risk. Discord turns some features on per platform, so things like Quests or Orbs may hide while you show as something else",
)]
impl Plugin for PlatformSpoofer {
   async fn init() -> Result<(), String> {
      // The presence surface takes full access, which the `plugins` import
      // asks for.
      if all()
         .iter()
         .any(|plugin| plugin.enabled && TWINS.contains(&plugin.name.as_str()))
      {
         show_toast(
            "Two platform spoofers are on. Turn one off so they don't mix",
            ToastKind::Critical,
         );
      }
      let identify = listen(
         TAG_IDENTIFY,
         Surface::Presence.name(),
         PresenceKind::Identify.name(),
         "null",
      )
      .map_err(|err| format!("{}: needs the presence surface's identify filter", err.name()))?;
      let (rows, menu) = match listen_rows() {
         Ok(rows) => (rows, None),
         Err(err) => {
            write(
               Level::Info,
               &format!("user menu surface: {}; using a plain row", err.name()),
            );
            (Vec::new(), add_plain_menu())
         },
      };
      let everything = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let ready = subscribe(TAG_READY, Dispatch::Ready.name(), everything)
         .map_err(|err| {
            write(
               Level::Info,
               &format!("can't see Discord's answers: {err:?}"),
            )
         })
         .ok();
      let sessions = subscribe(TAG_READY, SESSIONS_REPLACE, everything)
         .map_err(|err| {
            write(
               Level::Info,
               &format!("can't see other devices: {err:?}"),
            )
         })
         .ok();
      let context = listen(
         TAG_CONTEXT,
         Surface::Composer.name(),
         ComposerKind::ButtonContext.name(),
         r#"{"place":"account"}"#,
      )
      .map_err(|err| {
         write(
            Level::Info,
            &format!("no button right click: {}", err.name()),
         )
      })
      .ok();
      HEARS_CONTEXT.set(context.is_some());
      let sees_answers = ready.is_some();
      STATE.with_borrow_mut(|state| {
         state.ready = ready;
         state.sessions = sessions;
         state.context = context;
         state.command = declare();
         state.identify = Some(identify);
         state.menu = menu;
         state.rows = rows;
      });
      // Turned on after Discord connected, which it did as itself.
      let connected = call(
         Surface::Presence.name(),
         PresenceOp::Identified.name(),
         "{}",
      );
      if SENT.get().is_none() && connected.is_ok_and(|json| json == "true") {
         SENT.set(Some(Platform::Off));
         // Kept only where a later answer can replace it.
         if sees_answers && let Some(front) = current_user() {
            ANSWERED.with_borrow_mut(|answered| {
               answered.insert(front, Answered {
                  platform: Platform::Off,
                  shown:    None,
                  id:       None,
                  sessions: Vec::new(),
                  open:     false,
               });
            });
         }
         // A refusal from before stands until the next pick. Nothing asks to
         // reconnect here, as nobody picked anything.
         if effective() != Platform::Off && !flag(REFUSED_KEY) && differs() {
            let _ = storage::set(VERIFY_KEY, "true");
            show_toast(
               &format!(
                  "Platform: {}. Shows after Discord next connects",
                  current().label()
               ),
               ToastKind::Message,
            );
         }
      }
      if Options::load().spoof_requests && !flag(CONFIRMED_KEY) {
         set_setting(REQUESTS_KEY, &SettingValue::Switch(false));
      }
      match Panel::new(PANEL_KEY) {
         Ok(panel) => STATE.with_borrow_mut(|state| state.panel = Some(panel)),
         Err(err) => write(Level::Info, &format!("no panel: {}", err.name())),
      }
      sync();
      apply_requests();
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let ready = payload.json();
      if payload.event() == SESSIONS_REPLACE {
         if ready.kind() == Kind::Array {
            replaced(&ready.items());
         }
         return;
      }
      let id = ready.get("session_id").and_then(|id| id.text());
      let list = ready
         .get("sessions")
         .map(|sessions| sessions.items())
         .unwrap_or_default();
      let sessions = sessions_of(&list, id.as_deref());
      let client = sessions
         .iter()
         .find(|session| session.mine && !session.client.is_empty())
         .map(|session| session.client.clone());
      let asked = SENT.get().is_some();
      match SENT.get() {
         // It connected without asking this plugin, so as itself.
         None => {
            SENT.set(Some(Platform::Off));
            apply_requests();
         },
         // The answer to a real identify says nothing about a spoofed one.
         Some(Platform::Off) => {},
         Some(_) => storage::delete(WAITING_KEY),
      }
      let sent = shows_as(SENT.get());
      let mut answer = Answered {
         platform: sent,
         shown: client,
         id,
         sessions,
         open: asked,
      };
      check(&mut answer);
      if let Some(user) = ready
         .get("user")
         .and_then(|user| user.get("id"))
         .and_then(|id| id.unsigned())
      {
         ANSWERED.with_borrow_mut(|answered| {
            answered.insert(user, answer);
         });
      }
      sync();
      // Another account's new connection leaves this one showing the old pick.
      if !flag(REFUSED_KEY) && effective() == self::sent() {
         cancel_restart();
      }
   }

   async fn account_switched(_user: u64) {
      sync();
   }

   async fn deferred(tag: u32, refused: u64) {
      if tag == TAG_ASK {
         ask_to_reconnect().await;
         return;
      }
      if tag != TAG_IDENTIFIED {
         return;
      }
      apply_requests();
      sync();
      if refused != 0 {
         show_toast(
            "Discord refused the spoofed platform. You're on your real one so you don't get \
             logged out.",
            ToastKind::Critical,
         );
      } else if effective() == sent() {
         cancel_restart();
      }
   }

   async fn invoked(_tag: u32, invocation: Invocation, _place: Place) -> Outcome {
      let wanted = invocation.arguments.into_iter().find_map(|argument| {
         match argument.value {
            OptionValue::Text(id) => Some(id),
            _ => None,
         }
      });
      let Some(wanted) = wanted else {
         let refused = if flag(REFUSED_KEY) {
            " (Discord refused it, so you're on your real platform)"
         } else {
            ""
         };
         let shown = answered().and_then(|answer| answer.shown);
         return Outcome::Reply(format!(
            "Picked: **{}**{refused}. Discord currently shows this session as **{}**.",
            current().label(),
            client_label(shown.as_deref().unwrap_or("unknown"))
         ));
      };
      let Some(platform) = Platform::from_id(&wanted) else {
         return Outcome::Reply("That isn't one of the platforms in the list.".to_owned());
      };
      let asks = if may_end_call() {
         "You're in a call, so Discord asks before it reconnects."
      } else {
         "Discord reconnects for a second."
      };
      pick(platform);
      Outcome::Reply(format!("Switching to **{}**. {asks}", platform.label()))
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::Platform => picked(),
         OptionsKey::ShowButton => sync_button(),
         OptionsKey::Status => {},
         OptionsKey::SpoofRequests => {
            if options.spoof_requests {
               confirm_requests().await;
            } else {
               storage::delete(CONFIRMED_KEY);
               apply_requests();
            }
         },
      }
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag == TAG_ROWS {
         return on_self(&Value::parse(&payload)?).then(surface_rows);
      }
      if tag == TAG_IDENTIFY {
         identify(&payload)
      } else {
         None
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if tag == TAG_CONTEXT {
         let Some(pressed) = Value::parse(&payload) else {
            return;
         };
         if pressed.get("tag").and_then(|tag| tag.unsigned()) == Some(u64::from(TAG_BUTTON))
            && pressed
               .get("mouse")
               .and_then(|mouse| mouse.text())
               .as_deref()
               == Some("right")
            && let Err(err) = open_picker()
         {
            write(Level::Warn, &format!("the platforms: {}", err.name()));
         }
         return;
      }
      if tag != TAG_PRESSED {
         return;
      }
      let Some(pressed) = Value::parse(&payload).filter(on_self) else {
         return;
      };
      if pressed.get("id").and_then(|id| id.text()).as_deref() != Some(ROW) {
         return;
      }
      let child = pressed.get("child").and_then(|child| child.text());
      if let Some(platform) = child.and_then(|id| Platform::from_id(&id)) {
         pick(platform);
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_BUTTON, Event::Press) => {
            pick(if effective() == Platform::Off {
               last_spoof()
            } else if flag(REFUSED_KEY) {
               effective()
            } else {
               Platform::Off
            });
         },
         (TAG_PICK, Event::Input(id)) => {
            let picker = STATE.with_borrow_mut(|state| state.picker.take());
            drop(picker);
            if let Some(platform) = Platform::from_id(&id) {
               pick(platform);
            }
         },
         (TAG_PICKER, Event::Dismissed) => {
            let picker = STATE.with_borrow_mut(|state| state.picker.take());
            drop(picker);
         },
         // A pick Discord refused is tried again.
         (TAG_RECONNECT, Event::Press) => picked(),
         _ => {},
      }
   }

   fn menu_action_visible(_tag: u32, target: MenuTarget, id: u64) -> bool {
      target == MenuTarget::User && current_user() == Some(id)
   }

   fn menu_children(_tag: u32, target: MenuTarget, _id: u64) -> Vec<Choice> {
      if target == MenuTarget::User { menu_rows() } else { Vec::new() }
   }

   async fn menu_action(_tag: u32, child: Option<u32>, target: MenuTarget, id: u64) {
      if target != MenuTarget::User || current_user() != Some(id) {
         return;
      }
      if let Some(platform) = child.and_then(|index| ALL.get(index as usize)) {
         pick(*platform);
      }
   }
}
