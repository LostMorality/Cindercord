//! Equicord's FakeDeafen: others see you muted or deafened while you still
//! hear and speak. The voice state frames (op 4) the client sends are rewritten
//! on their way out, which `gateway-send` does on every build. Turning a fake
//! on or off asks the `presence` surface to resend the voice state; hosts
//! that can't apply the change with the next voice state Discord sends itself
//! (joining, muting, deafening).

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   gateway_send_handler::Verdict as FrameVerdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   gateway_send::{
      SendHook,
      intercept,
   },
   json::Value,
   log::{
      Level,
      write,
   },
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
      Shortcut,
      UiError,
      add_shortcut,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   PresenceOp,
   Slot,
   Surface,
};

/// The gateway's voice state update.
const VOICE_STATE_OP: u32 = 4;
const RED: &str = "#ed4245";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Deafen,
   Mute,
   DeafenKey,
   MuteKey,
   Frame,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "fakeMute",
      title = "Fake mute",
      description = "the fake deafen button also appears muted to others",
      default = true
   )]
   fake_mute:           bool,
   #[setting(
      key = "fakeDeafen",
      title = "Fake deafen",
      description = "the fake deafen button also appears deafened to others",
      default = true
   )]
   fake_deafen:         bool,
   #[setting(
      key = "showButton",
      title = "Show button",
      description = "show the fake deafen button in the account area",
      default = true
   )]
   show_button:         bool,
   #[setting(
      key = "showMuteButton",
      title = "Show mute button",
      description = "show the fake mute (mute only) button in the account area",
      default = true
   )]
   show_mute_button:    bool,
   #[setting(
      key = "enableKeybind",
      title = "Enable keybind",
      description = "enable the keybind (ctrl+shift+q) to toggle fake deafen",
      default = true
   )]
   enable_keybind:      bool,
   #[setting(
      key = "enableMuteKeybind",
      title = "Enable mute keybind",
      description = "enable the keybind (ctrl+shift+m) to toggle fake mute",
      default = true
   )]
   enable_mute_keybind: bool,
}

#[derive(Default)]
struct State {
   frames:     Option<SendHook>,
   deafen:     Option<(Node, Mounted)>,
   mute:       Option<(Node, Mounted)>,
   deafen_key: Option<Mounted>,
   mute_key:   Option<Mounted>,
}

thread_local! {
   static DEAFEN_ON: Cell<bool> = const { Cell::new(false) };
   static MUTE_ON: Cell<bool> = const { Cell::new(false) };
   /// Whether the host was told once that it can't resend the voice state.
   static WARNED: Cell<bool> = const { Cell::new(false) };
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn deafen_icon(on: bool) -> String {
   let color = if on { RED } else { "currentColor" };
   let parts = if on {
      format!(
         r#"<line x1="7" y1="18" x2="13" y2="24" stroke="{color}" stroke-width="2"/><line x1="13" y1="18" x2="7" y2="24" stroke="{color}" stroke-width="2"/><line x1="19" y1="18" x2="25" y2="24" stroke="{color}" stroke-width="2"/><line x1="25" y1="18" x2="19" y2="24" stroke="{color}" stroke-width="2"/><path d="M14 23c1-1 3-1 4 0" stroke="{color}" stroke-width="2" stroke-linecap="round" fill="none"/>"#
      )
   } else {
      format!(
         r#"<circle cx="10" cy="21" r="4" stroke="{color}" stroke-width="2" fill="none"/><circle cx="22" cy="21" r="4" stroke="{color}" stroke-width="2" fill="none"/><path d="M14 21c1 1 3 1 4 0" stroke="{color}" stroke-width="2" stroke-linecap="round" fill="none"/>"#
      )
   };
   format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 32 32" fill="none"><rect x="6" y="8" width="20" height="4" rx="2" fill="{color}"/><rect x="11" y="3" width="10" height="8" rx="3" fill="{color}"/>{parts}</svg>"#
   )
}

fn mute_icon(on: bool) -> String {
   let color = if on { RED } else { "currentColor" };
   let slash = if on {
      format!(
         r#"<line x1="3" y1="3" x2="21" y2="21" stroke="{color}" stroke-width="2" stroke-linecap="round"/>"#
      )
   } else {
      String::new()
   };
   format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="none"><rect x="9" y="2" width="6" height="12" rx="3" fill="{color}"/><path d="M5 11a7 7 0 0 0 14 0" stroke="{color}" stroke-width="2" fill="none" stroke-linecap="round"/><line x1="12" y1="18" x2="12" y2="22" stroke="{color}" stroke-width="2" stroke-linecap="round"/><line x1="8" y1="22" x2="16" y2="22" stroke="{color}" stroke-width="2" stroke-linecap="round"/>{slash}</svg>"#
   )
}

fn deafen_button() -> Component {
   let on = DEAFEN_ON.get();
   Component::Button(Button {
      label:    if on { "Disable Fake Deafen" } else { "Enable Fake Deafen" }.to_owned(),
      icon:     Some(Icon::Svg(deafen_icon(on))),
      style:    if on { ButtonStyle::Danger } else { ButtonStyle::Icon },
      active:   on,
      disabled: false,
   })
}

fn mute_button() -> Component {
   let on = MUTE_ON.get();
   Component::Button(Button {
      label:    if on { "Disable Fake Mute" } else { "Enable Fake Mute" }.to_owned(),
      icon:     Some(Icon::Svg(mute_icon(on))),
      style:    if on { ButtonStyle::Danger } else { ButtonStyle::Icon },
      active:   on,
      disabled: false,
   })
}

/// Mounts `component` in the account row, or logs why it can't.
fn place(tag: Hook, component: &Component) -> Option<(Node, Mounted)> {
   let mounted = Node::create(tag.into(), component)
      .and_then(|node| mount(Slot::AccountActions.name(), &node).map(|mounted| (node, mounted)));
   match mounted {
      Ok(pair) => Some(pair),
      Err(err) => {
         write(Level::Info, &format!("no account button: {}", err.name()));
         None
      },
   }
}

fn shortcut(tag: Hook, key: &str) -> Option<Mounted> {
   let shortcut = Shortcut {
      key:   key.to_owned(),
      ctrl:  true,
      shift: true,
      alt:   false,
   };
   match add_shortcut(tag.into(), &shortcut) {
      Ok(held) => Some(held),
      Err(err) => {
         write(
            Level::Info,
            &format!("no ctrl+shift+{key}: {}", err.name()),
         );
         None
      },
   }
}

/// Puts the buttons and shortcuts the settings ask for in place, and takes away
/// the rest. Buttons come back at their place in the row, deafen ahead of mute.
fn sync() {
   let options = Options::load();
   STATE.with_borrow_mut(|state| {
      if !options.show_button {
         state.deafen = None;
      }
      if !options.show_mute_button {
         state.mute = None;
      }
      if options.show_button && state.deafen.is_none() {
         // Remount mute after deafen so their order matches the original.
         state.mute = None;
         state.deafen = place(Hook::Deafen, &deafen_button());
      }
      if options.show_mute_button && state.mute.is_none() {
         state.mute = place(Hook::Mute, &mute_button());
      }
      if options.enable_keybind {
         if state.deafen_key.is_none() {
            state.deafen_key = shortcut(Hook::DeafenKey, "Q");
         }
      } else {
         state.deafen_key = None;
      }
      if options.enable_mute_keybind {
         if state.mute_key.is_none() {
            state.mute_key = shortcut(Hook::MuteKey, "M");
         }
      } else {
         state.mute_key = None;
      }
   });
}

fn redraw() {
   STATE.with_borrow(|state| {
      if let Some((node, _)) = &state.deafen {
         let _ = node.update(&deafen_button());
      }
      if let Some((node, _)) = &state.mute {
         let _ = node.update(&mute_button());
      }
   });
}

/// Sends the voice state again so the change shows to others now. The frame
/// hook puts the fakes into it on the way out.
fn refresh_voice_state() {
   match call(
      Surface::Presence.name(),
      PresenceOp::SetVoiceState.name(),
      "{}",
   ) {
      Ok(_) => {},
      Err(UiError::NotFoundInThisBuild | UiError::Refused) => {
         if !WARNED.replace(true) {
            toast("FakeDeafen: shows to others the next time your voice state changes");
         }
      },
      Err(err) => write(Level::Warn, &format!("resending voice state: {}", err.name())),
   }
}

fn toggle(on: &'static std::thread::LocalKey<Cell<bool>>) {
   on.set(!on.get());
   redraw();
   refresh_voice_state();
}

/// The fakes `data`, a voice state update's `d`, should carry, or None to send
/// it as is.
fn faked(data: &str) -> Option<String> {
   let deafen = DEAFEN_ON.get();
   let mute = MUTE_ON.get();
   if !deafen && !mute {
      return None;
   }
   let options = Options::load();
   let self_mute = (deafen && options.fake_mute) || mute;
   let self_deaf = deafen && options.fake_deafen;
   if !self_mute && !self_deaf {
      return None;
   }
   let value = Value::parse(data)?;
   if self_mute {
      value.set("self_mute", "true");
   }
   if self_deaf {
      value.set("self_deaf", "true");
   }
   Some(value.to_text())
}

struct FakeDeafen;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway_send, surfaces],
   description: "Fake deafen or fake mute yourself, independently (Desktop)",
   version: "1.0.1",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for FakeDeafen {
   async fn init() -> Result<(), String> {
      let frames = intercept(Hook::Frame.into(), VOICE_STATE_OP)
         .map_err(|err| format!("can't rewrite voice state frames: {err:?}"))?;
      STATE.with_borrow_mut(|state| state.frames = Some(frames));
      sync();
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      sync();
   }

   fn gateway_send(tag: Hook, op: u32, data: String) -> FrameVerdict {
      if tag != Hook::Frame || op != VOICE_STATE_OP {
         return FrameVerdict::Keep;
      }
      faked(&data).map_or(FrameVerdict::Keep, FrameVerdict::Replace)
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      if !matches!(event, Event::Press) {
         return;
      }
      match tag {
         Hook::Deafen | Hook::DeafenKey => toggle(&DEAFEN_ON),
         Hook::Mute | Hook::MuteKey => toggle(&MUTE_ON),
         Hook::Frame => {},
      }
   }
}
