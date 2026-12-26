use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   entities::Message,
   json::Value,
   log::{
      Level,
      write,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   stores::find_message,
   surfaces::{
      Listener,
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
      Choice as Row,
      Component,
      Dialog,
      DialogSize,
      HoverAction,
      HoverButton,
      MessageAction,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_hover_button,
      add_message_action,
      copy,
      open_dialog,
      toast,
   },
};

use sunbird_sdk::{
   ComposerKind,
   Surface,
};

const ICON: &str = r#"<svg width="24px" height="24px" viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M6.5 9.50026H14.0385C15.4063 9.50026 16.0902 9.50026 16.5859 9.82073C16.8235 9.97438 17.0259 10.1767 17.1795 10.4144C17.5 10.91 17.5 11.5939 17.5 12.9618C17.5 14.3297 17.5 15.0136 17.1795 15.5092C17.0259 15.7469 16.8235 15.9492 16.5859 16.1029C16.0902 16.4233 15.4063 16.4233 14.0385 16.4233H9.5M6.5 9.50026L8.75 7.42334M6.5 9.50026L8.75 11.5772" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>"#;

const BASE64: &str = r"\b[A-Za-z0-9+/]{4,}(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?\b";

const DECODE: u32 = 0;
const DIALOG: u32 = 1;
/// The copy button of the first decoded text. The others count up from it.
const COPY: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Click {
   #[choice(value = "Left", label = "Left Click to decode the base64 content.")]
   Left,
   #[choice(value = "Right", label = "Right click to decode the base64 content.")]
   Right,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "clickMethod",
      title = "Click Method",
      description = "Change the button to decode base64 content of any message.",
      default = Click::Left
   )]
   click_method: Click,
}

struct Opened {
   _dialog: Mounted,
   decoded: Vec<String>,
}

thread_local! {
   static BUTTON: RefCell<Option<Shown>> = const { RefCell::new(None) };
   static CONTEXT: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static OPENED: RefCell<Option<Opened>> = const { RefCell::new(None) };
}

fn sextet(byte: u8) -> Option<u32> {
   let value = match byte {
      b'A'..=b'Z' => byte - b'A',
      b'a'..=b'z' => byte - b'a' + 26,
      b'0'..=b'9' => byte - b'0' + 52,
      b'+' => 62,
      b'/' => 63,
      _ => return None,
   };
   Some(u32::from(value))
}

/// The bytes `atob` reads from `text`, which takes text without its padding.
fn bytes_of(text: &str) -> Option<Vec<u8>> {
   let body = if text.len().is_multiple_of(4) {
      text
         .strip_suffix("==")
         .or_else(|| text.strip_suffix('='))
         .unwrap_or(text)
   } else {
      text
   };
   if body.len() % 4 == 1 {
      return None;
   }
   let mut out = Vec::with_capacity(body.len() / 4 * 3 + 2);
   for group in body.as_bytes().chunks(4) {
      let mut bits = 0;
      for &byte in group {
         bits = bits << 6 | sextet(byte)?;
      }
      bits <<= 6 * (4 - group.len());
      out.extend_from_slice(&bits.to_be_bytes()[1..group.len()]);
   }
   Some(out)
}

/// Decoded base64 that is valid UTF-8, one character for each byte, as `atob` gives it.
fn decode(text: &str) -> Option<String> {
   let bytes = bytes_of(text)?;
   std::str::from_utf8(&bytes).ok()?;
   Some(bytes.into_iter().map(char::from).collect())
}

fn decoded_in(content: &str) -> Vec<String> {
   let pattern = match Pattern::parse(BASE64, PatternFlags::GLOBAL) {
      Ok(pattern) => pattern,
      Err(err) => {
         write(Level::Warn, &format!("base-decoder: {err}"));
         return Vec::new();
      },
   };
   pattern
      .find(content)
      .into_iter()
      .filter_map(|found| content.get(found.whole.start as usize..found.whole.end as usize))
      .filter_map(decode)
      .collect()
}

/// The button in the hover bar, or a row in the message menu where a build has no hover bar.
enum Shown {
   Hover { _button: HoverAction },
   Menu { _row: Action },
}

/// Listens for right clicks on the hover bar's button, `None` where the client
/// doesn't tell them.
fn listen_context(tag: u32) -> Option<Listener> {
   listen(
      tag,
      Surface::Composer.name(),
      ComposerKind::ButtonContext.name(),
      r#"{"place":"message"}"#,
   )
   .ok()
}

fn add_button(method: Click) -> Result<Shown, UiError> {
   let row = |right_clicks: bool| {
      let label = match (method, right_clicks) {
         (Click::Left, true) => "Decode Base64 (Left Click) / Copy Decoded (Right Click)",
         (Click::Right, true) => "Copy Decoded (Left Click) / Decode Base64 (Right Click)",
         (Click::Left, false) => "Decode Base64 (Left Click)",
         (Click::Right, false) => "Copy Decoded (Left Click)",
      };
      Row {
         label:  label.to_owned(),
         icon:   Some(Icon::Svg(ICON.to_owned())),
         danger: false,
      }
   };
   let hover = HoverButton {
      row:         row(CONTEXT.with_borrow(Option::is_some)),
      priority:    0,
      conditional: false,
   };
   if let Ok(button) = add_hover_button(DECODE, &hover) {
      return Ok(Shown::Hover { _button: button });
   }
   // Only the hover bar tells of right clicks.
   add_message_action(DECODE, &MessageAction {
      row: row(false),
      priority: 0,
      conditional: false,
      children: Vec::new(),
   })
   .map(|row| Shown::Menu { _row: row })
}

fn text(value: &str, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      DIALOG,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
}

fn stack(gap: Space, wrap: bool) -> Stack {
   Stack {
      gap,
      align: Align::Stretch,
      wrap,
   }
}

fn show(decoded: Vec<String>) -> Result<(), UiError> {
   let root = Node::create(DIALOG, &Component::Column(stack(Space::Sm, false)))?;
   root.insert(&text("Decoded Content", TextStyle::Heading)?, None);
   for content in &decoded {
      root.insert(&text(content, TextStyle::Code)?, None);
   }
   let footer = if decoded.is_empty() {
      None
   } else {
      let row = Node::create(DIALOG, &Component::Row(stack(Space::Sm, true)))?;
      for (tag, number) in (COPY..).zip(1..=decoded.len()) {
         let button = Node::create(
            tag,
            &Component::Button(Button {
               label:    format!("Copy Decoded Content {number}"),
               icon:     None,
               style:    ButtonStyle::Primary,
               active:   false,
               disabled: false,
            }),
         )?;
         row.insert(&button, None);
      }
      Some(row)
   };
   OPENED.set(None);
   let dialog = open_dialog(
      &Dialog {
         title:    "Decoded Base64 Content".to_owned(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      footer.as_ref(),
   )?;
   OPENED.set(Some(Opened {
      _dialog: dialog,
      decoded,
   }));
   Ok(())
}

/// Shows what `message` holds decoded, or copies it.
fn clicked(message: &Message, copies: bool) {
   let decoded = decoded_in(&message.content().unwrap_or_default());
   if copies {
      for content in &decoded {
         copy(content);
         toast("Copied to clipboard!");
      }
   } else if let Err(err) = show(decoded) {
      write(
         Level::Warn,
         &format!("base-decoder: the dialog did not open: {}", err.name()),
      );
   }
}

struct BaseDecoder;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, surfaces],
   description: "Decode base64 content of any message and copy the decoded content.",
   version: "1.1.0",
   author: "ThePirateStoner",
   platform: "desktop",
)]
impl Plugin for BaseDecoder {
   async fn init() -> Result<(), String> {
      CONTEXT.set(listen_context(DECODE));
      BUTTON.set(Some(add_button(Options::load().click_method)?));
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      BUTTON.set(None);
      match add_button(options.click_method) {
         Ok(button) => BUTTON.set(Some(button)),
         Err(err) => write(Level::Warn, &format!("base-decoder: no button: {}", err.name())),
      }
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      clicked(message, Options::load().click_method == Click::Right);
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      let right = pressed.get("mouse").and_then(|mouse| mouse.text()).as_deref() == Some("right");
      let message = pressed.get("message").and_then(|message| message.unsigned());
      if let Some(id) = message.filter(|_| right)
         && let Some(message) = find_message(id).await
      {
         clicked(&message, Options::load().click_method == Click::Left);
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match event {
         Event::Dismissed if tag == DIALOG => OPENED.set(None),
         Event::Press => {
            let content = OPENED.with_borrow(|opened| {
               let index = usize::try_from(tag.checked_sub(COPY)?).ok()?;
               opened.as_ref()?.decoded.get(index).cloned()
            });
            if let Some(content) = content {
               copy(&content);
               toast("Decoded content copied to clipboard!");
            }
         },
         _ => {},
      }
   }
}
