//! Equicord's PlatformSpoofer+: pick what platform other people see you on.
//! The identify the client sends on connect gets the picked platform's
//! properties through the `presence` surface's `identify` filter, and with
//! "Spoof requests" on, the client's web requests get them too.
//!
//! A pick applies the next time Discord connects from scratch (a restart or a
//! dropped connection). The original forces that reconnect itself, which this
//! host has no call for yet.

use std::cell::RefCell;

use exports::sunbird::plugin::{
   gateway_send_handler::Verdict as FrameVerdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   gateway_send::{
      SendHook,
      intercept,
   },
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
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
      Button,
      ButtonStyle,
      Choice,
      Component,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      UiError,
      add_menu_action,
      choose,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   PresenceKind,
   PresenceOp,
   Slot,
   Surface,
};

const PRESENCE_OP: u32 = 3;
const TAG_IDENTIFY: u32 = 1;
const TAG_BUTTON: u32 = 2;
const TAG_MENU: u32 = 3;
const TAG_FRAME: u32 = 4;
const TAG_ROWS: u32 = 5;
const TAG_PRESSED: u32 = 6;
const ROW_LABEL: &str = "Show me as";
/// The row's id on the `menus` surface.
const ROW: &str = "platform-spoofer";
const PICK_KEY: &str = "platform";
const LAST_KEY: &str = "lastSpoof";
const CONFIRMED_KEY: &str = "requestsConfirmed";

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
      title = "Show button",
      description = "Show a button next to mute and deafen. Click it to flip between your real \
                     platform and your last spoofed one.",
      default = true
   )]
   show_button:    bool,
   #[setting(
      key = "spoofRequests",
      title = "Spoof requests",
      description = "Also make Discord's normal web requests say you're on the spoofed platform, \
                     so they match. Riskier, read the warning first.",
      default = false
   )]
   spoof_requests: bool,
}

#[derive(Default)]
struct State {
   identify: Option<Listener>,
   frames:   Option<SendHook>,
   button:   Option<(Node, Mounted)>,
   menu:     Option<Action>,
   rows:     Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn stored(key: &str) -> Option<Platform> {
   storage::get(key)
      .and_then(|json| Value::parse(&json))
      .and_then(|value| value.text())
      .and_then(|id| Platform::from_id(&id))
}

fn remember(key: &str, platform: Platform) {
   let _ = storage::set(key, &platform.id().to_json());
}

/// The pick: the settings page's, or the one made with the button or menu
/// since, which the settings page can't be told about.
fn current() -> Platform {
   stored(PICK_KEY).unwrap_or_else(|| Options::load().platform)
}

fn requests_on() -> bool {
   Options::load().spoof_requests
      && storage::get(CONFIRMED_KEY).is_some_and(|json| json == "true")
}

fn apply_requests() {
   let pick = current();
   let properties = if requests_on() && pick != Platform::Off && pick != Platform::Desktop {
      pick.overrides()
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
         r#"<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>"#
      },
      Platform::Web => {
         r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3.5 3 14.5 0 18M12 3c-3 3.5-3 14.5 0 18"/>"#
      },
      Platform::Phone => r#"<rect x="7" y="2" width="10" height="20" rx="2"/><path d="M11 18h2"/>"#,
      Platform::Console => {
         r#"<rect x="2" y="7" width="20" height="10" rx="5"/><path d="M7 10v4M5 12h4M15 11h.01M18 13h.01"/>"#
      },
      Platform::Vr => {
         r#"<rect x="2" y="7" width="20" height="10" rx="3"/><circle cx="8" cy="12" r="2"/><circle cx="16" cy="12" r="2"/>"#
      },
   };
   let slash = if platform == Platform::Off {
      r#"<path d="M3 3l18 18"/>"#
   } else {
      ""
   };
   format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{path}{slash}</svg>"#
   )
}

fn button_component() -> Component {
   let pick = current();
   Component::Button(Button {
      label:    format!("Showing as: {}", pick.label()),
      icon:     Some(Icon::Svg(icon(pick))),
      style:    ButtonStyle::Icon,
      active:   pick != Platform::Off,
      disabled: false,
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

fn pick(platform: Platform) {
   remember(PICK_KEY, platform);
   if platform != Platform::Off {
      remember(LAST_KEY, platform);
   }
   sync_button();
   apply_requests();
   toast(&format!(
      "Platform: {}. Shows after Discord next connects (restart to apply now)",
      platform.label()
   ));
}

async fn confirm_requests() {
   if storage::get(CONFIRMED_KEY).is_some_and(|json| json == "true") {
      apply_requests();
      return;
   }
   let answer = choose(
      Some("Spoof web requests too?".to_owned()),
      Some(
         "Every request Discord sends will say you're on the platform you picked, not just your \
          live connection. Discord picks some features and tests by platform from these \
          requests, so parts of Discord can change, go missing or break while this is on. It \
          also changes more of what Discord sees, so there's a higher chance it notices. If \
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
      toast("Spoof requests stays off. Turn the switch off and on to be asked again");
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

/// The submenu on the `menus` surface, with a check on the current pick.
fn surface_rows() -> String {
   let now = current();
   let children = ALL
      .iter()
      .map(|platform| {
         format!(
            r#"{{"id":"{}","label":"{}","checked":{}}}"#,
            platform.id(),
            platform.label(),
            *platform == now
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   format!(r#"[{{"id":"{ROW}","label":"{ROW_LABEL}","children":[{children}]}}]"#)
}

/// Whether a `menus` surface payload is about the signed-in account.
fn on_self(payload: &Value) -> bool {
   let user = payload
      .get("context")
      .and_then(|context| context.get("user_id"))
      .and_then(|id| id.unsigned());
   user.is_some() && user == current_user()
}

/// Adds the rows through the `menus` surface, which draws checks.
fn listen_rows() -> Result<Vec<Listener>, UiError> {
   let menus = Surface::Menus.name();
   let options = r#"{"target":"user"}"#;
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
   grants: [gateway_send, surfaces],
   description: "Pick what platform people see you on (phone, web, console and more) (Desktop)",
   version: "1.0.1",
   author: "Cindercord",
   warning: "Spoofing your platform can make parts of Discord act differently; restart to apply",
)]
impl Plugin for PlatformSpoofer {
   async fn init() -> Result<(), String> {
      // The presence surface asks for the frame hook's grant; op 3 frames pass
      // through untouched.
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't watch presence updates: {err:?}"))?;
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
      STATE.with_borrow_mut(|state| {
         state.frames = Some(frames);
         state.identify = Some(identify);
         state.menu = menu;
         state.rows = rows;
      });
      sync_button();
      apply_requests();
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::Platform => pick(options.platform),
         OptionsKey::ShowButton => sync_button(),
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
      if tag != TAG_IDENTIFY {
         return None;
      }
      let platform = current();
      if platform == Platform::Off {
         return None;
      }
      let properties = Value::parse(&payload)?.get("properties")?;
      // Desktop on the desktop app is what Discord already sends.
      if platform == Platform::Desktop
         && properties.get("browser").and_then(|b| b.text()).as_deref() == Some("Discord Client")
      {
         return None;
      }
      platform.spoof(&properties);
      Some(format!("{{\"properties\":{}}}", properties.to_text()))
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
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

   fn gateway_send(_tag: u32, _op: u32, _data: String) -> FrameVerdict {
      FrameVerdict::Keep
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      if tag == TAG_BUTTON && matches!(event, Event::Press) {
         let next = if current() == Platform::Off {
            stored(LAST_KEY).unwrap_or(Platform::Phone)
         } else {
            Platform::Off
         };
         pick(next);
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
