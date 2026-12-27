//! Port of Equicord's Signature by V, rini, Im_Banana and krystalskullofficial.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/signature

use std::cell::RefCell;

use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event as UiEvent,
};
use sunbird::plugin::{
   commands::{
      Command,
      CommandOption,
      CommandShape,
      Invocation,
      OptionKind,
      OptionValue,
      Outcome,
      declare_command,
   },
   json::Value as Json,
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   settings::{
      Value,
      set,
   },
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
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      UiError,
      mount,
   },
};
use sunbird_sdk::{
   ComposerOp,
   MenusKind,
   Slot,
   Surface,
};

const ENABLED: &str = "isEnabled";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "name",
      title = "Name",
      description = "The signature that will be added to the end of your messages",
      default = "a chronic discord user"
   )]
   name:        String,
   #[setting(
      key = "textHeader",
      title = "Text Header",
      description = "What header to preface text with",
      default = ">"
   )]
   text_header: String,
   #[setting(
      key = "showIcon",
      title = "Show Icon",
      description = "Show an icon for toggling the plugin in the chat bar",
      default = true
   )]
   show_icon:   bool,
   #[setting(
      key = "contextMenu",
      title = "Context Menu",
      description = "Add option to toggle the functionality in the chat input context menu",
      default = true
   )]
   show_menu:   bool,
   #[setting(
      key = "isEnabled",
      title = "Is Enabled",
      description = "Toggle functionality",
      default = true
   )]
   is_enabled:  bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Button,
   Command,
   Menu,
}

macro_rules! tag {
   ($before:literal, $after:literal) => {
      concat!(
         r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 21.333">"##,
         $before,
         r##"<path fill="currentColor" d="M2 4.621a.5.5 0 0 1 .854-.353l6.01 6.01c.126.126.17.31."##,
         r##"15.487a2 2 0 1 0 1.751-1.751a.59.59 0 0 1-.487-.15l-6.01-6.01A.5.5 0 0 1 4.62 2H11a9"##,
         r##" 9 0 0 1 8.468 12.054l2.24 2.239a1 1 0 0 1 0 1.414l-4 4a1 1 0 0 1-1.415 0l-2.239-2."##,
         r##"239A9 9 0 0 1 2 11z"/>"##,
         $after,
         "</svg>"
      )
   };
}

const TAG: &str = tag!("", "");
/// The original strikes its icon through while the signature is on.
const STRUCK: &str = tag!(
   r##"<defs><mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24"><path fill="#fff" d="M0 0h24v24H0Z"/><path stroke="#000" stroke-width="5.99068" d="M0 24 24 0"/></mask></defs><g mask="url(#cut)">"##,
   r##"</g><path class="status-danger" fill="#f23f43" d="m21.178 1.70703 1.414 1.414L4.12103 21.593l-1.414-1.415L21.178 1.70703Z"/>"##
);

thread_local! {
   static SEND: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static BUTTON: RefCell<Option<(Node, Mounted)>> = const { RefCell::new(None) };
   static MENU: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

fn button(enabled: bool) -> Component {
   let (label, icon) = if enabled {
      ("Disable Signature", STRUCK)
   } else {
      ("Enable Signature", TAG)
   };
   Component::Button(Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Svg(icon.to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   })
}

/// Puts the chat bar button up, takes it down or draws it anew.
fn show_button(options: &Options) -> Result<(), UiError> {
   if !options.show_icon {
      BUTTON.set(None);
      return Ok(());
   }
   let look = button(options.is_enabled);
   BUTTON.with_borrow_mut(|button| {
      if let Some((node, _)) = button {
         return node.update(&look);
      }
      let node = Node::create(Hook::Button.into(), &look)?;
      let mounted = mount(Slot::ComposerActions.name(), &node)?;
      *button = Some((node, mounted));
      Ok(())
   })
}

fn sync_button(options: &Options) {
   if let Err(err) = show_button(options) {
      write(Level::Warn, &format!("chat bar button: {}", err.name()));
   }
}

fn enable(on: bool) {
   if !set(ENABLED, &Value::Switch(on)) {
      write(Level::Warn, "the switch was not saved");
   }
}

/// Puts the switch in the message box's right click menu.
fn listen_menu() {
   for kind in [MenusKind::Rows, MenusKind::Pressed] {
      match listen(
         Hook::Menu.into(),
         Surface::Menus.name(),
         kind.name(),
         r#"{"target":"textarea"}"#,
      ) {
         Ok(listener) => MENU.with_borrow_mut(|menu| menu.push(listener)),
         Err(err) => {
            write(Level::Warn, &format!("no message box menu: {}", err.name()));
            return;
         },
      }
   }
}

fn signed(text: &str, options: &Options) -> String {
   let header = &options.text_header;
   let gap = if header.is_empty() { "" } else { " " };
   format!("{text}\n{header}{gap}{}", options.name)
}

/// Whether the message being sent is files and nothing else, no where the host
/// can't tell.
fn files_alone() -> bool {
   let Some(sending) = call(Surface::Composer.name(), ComposerOp::Sending.name(), "{}")
      .ok()
      .and_then(|sending| Json::parse(&sending))
   else {
      return false;
   };
   let is = |key: &str| sending.get(key).and_then(|on| on.boolean()) == Some(true);
   let files = sending.get("files").and_then(|files| files.unsigned());
   files.is_some_and(|files| files > 0) && !is("voice") && !is("forward")
}

struct Signature;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [messages, surfaces],
   settings: Options,
   tags: Hook,
   description: "Automated fingerprint/end text",
   version: "1.0.1",
   min_sunbird: "2026.12.24.1700",
   author: "V, rini, Im_Banana, krystalskullofficial",
)]
impl Plugin for Signature {
   async fn init() -> Result<(), String> {
      SEND.set(Some(hook_send(Hook::Send.into())));
      let command = declare_command(
         Hook::Command.into(),
         "signature",
         "Toggle your signature",
         None,
         &CommandShape::Options(vec![CommandOption {
            name: "value".to_owned(),
            description: "Toggle your signature (default is toggle)".to_owned(),
            kind: OptionKind::Boolean,
            required: false,
            ..Default::default()
         }]),
      );
      match command {
         Ok(command) => COMMAND.set(Some(command)),
         Err(err) => write(Level::Warn, &format!("no /signature: {err:?}")),
      }
      listen_menu();
      sync_button(&Options::load());
      Ok(())
   }

   fn send(_tag: Hook, text: String, _place: Place) -> Verdict {
      let options = Options::load();
      // Files alone, forwards and voice messages all come without text, and
      // Discord refuses the last two with any.
      if options.is_enabled && (!text.is_empty() || files_alone()) {
         Verdict::Replace(signed(&text, &options))
      } else {
         Verdict::Keep
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      sync_button(&options);
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      if tag == Hook::Button && matches!(event, UiEvent::Press) {
         enable(!Options::load().is_enabled);
      }
   }

   fn surface_filter(
      tag: Hook,
      _area: String,
      _kind: String,
      _payload: String,
   ) -> Option<String> {
      let options = Options::load();
      (tag == Hook::Menu && options.show_menu).then(|| {
         format!(
            r#"[{{"id":"vc-Signature","label":"Enable Signature","after":"submit-button","checked":{}}}]"#,
            options.is_enabled
         )
      })
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, _payload: String) {
      if tag == Hook::Menu {
         enable(!Options::load().is_enabled);
      }
   }

   async fn invoked(_tag: Hook, invocation: Invocation, _place: Place) -> Outcome {
      let on = invocation
         .arguments
         .iter()
         .find_map(|argument| {
            match argument.value {
               OptionValue::Boolean(on) => Some(on),
               _ => None,
            }
         })
         .unwrap_or_else(|| !Options::load().is_enabled);
      enable(on);
      let state = if on { "enabled" } else { "disabled" };
      Outcome::Reply(format!("Signature {state}!"))
   }
}
