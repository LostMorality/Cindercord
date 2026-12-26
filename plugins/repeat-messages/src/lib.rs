//! Port of Equicord's RepeatMessages by Tolgchu and thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/repeatMessages

use std::cell::RefCell;

use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::Message,
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      HoverAction,
      HoverButton,
      MenuSide,
      MessageAction,
      add_hover_button,
      add_message_action,
      add_message_button,
      keys_held,
      toast,
   },
};
use sunbird_sdk::{
   MenuRow,
   MenusKind,
   Surface,
};

const ROW: &str = "vc-repeat";
const REPEAT: &str = "Repeat";
const REPEAT_AND_REPLY: &str = "Repeat and Reply";
const BUTTON: &str = "Repeat (Click) / Repeat and Reply (Shift + Click)";
const ROW_ICON: &str = "Refresh";
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="m274-200 34 34q12 12 11.5 28T308-110q-12 12-28.5 12.5T251-109L148-212q-6-6-8.5-13t-2.5-15q0-8 2.5-15t8.5-13l103-103q12-12 28.5-11.5T308-370q11 12 11.5 28T308-314l-34 34h406v-120q0-17 11.5-28.5T720-440q17 0 28.5 11.5T760-400v120q0 33-23.5 56.5T680-200H274Zm412-480H280v120q0 17-11.5 28.5T240-520q-17 0-28.5-11.5T200-560v-120q0-33 23.5-56.5T280-760h406l-34-34q-12-12-11.5-28t11.5-28q12-12 28.5-12.5T709-851l103 103q6 6 8.5 13t2.5 15q0 8-2.5 15t-8.5 13L709-589q-12 12-28.5 11.5T652-590q-11-12-11.5-28t11.5-28l34-34Z"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Button,
   Row,
   MenuRows,
   MenuPressed,
}

#[derive(Default)]
struct State {
   _hover:     Option<HoverAction>,
   _actions:   Vec<Action>,
   _listeners: Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text()
}

fn items(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|list| list.items()).unwrap_or_default()
}

fn shift_held() -> bool {
   keys_held().is_some_and(|keys| keys.shift)
}

/// The text of `message` with the files of it and its forwards listed below.
fn repeated(message: &Value) -> String {
   let mut content = text(message, "content").unwrap_or_default();
   let forwarded = items(message, "message_snapshots")
      .iter()
      .filter_map(|snapshot| snapshot.get("message"))
      .flat_map(|inner| items(&inner, "attachments"))
      .collect::<Vec<_>>();
   let mut files = items(message, "attachments");
   files.extend(forwarded);
   if !files.is_empty() {
      content.push_str("\nAttachments:");
   }
   for file in files {
      let name = text(&file, "filename").unwrap_or_default();
      let url = text(&file, "url").unwrap_or_default();
      content.push_str(&format!("\n - {name} ({url})"));
   }
   content
}

fn body(message: &Value, channel: u64, reply_to: Option<u64>) -> String {
   let stickers = items(message, "sticker_items")
      .iter()
      .filter_map(|sticker| sticker.get("id")?.unsigned())
      .map(|id| format!("\"{id}\""))
      .collect::<Vec<_>>()
      .join(",");
   let reference = reply_to
      .map(|id| format!(r#","message_reference":{{"channel_id":"{channel}","message_id":"{id}"}}"#))
      .unwrap_or_default();
   format!(
      r#"{{"content":{},"tts":false,"allowed_mentions":{{"parse":[],"replied_user":false}},"sticker_ids":[{stickers}]{reference}}}"#,
      repeated(message).to_json(),
   )
}

async fn repeat(message: &Value) {
   let reply = shift_held();
   let id = |key: &str| message.get(key).and_then(|id| id.unsigned());
   let Some(channel) = id("channel_id") else {
      return;
   };
   let sent = send(Write {
      method: WriteMethod::Post,
      path:   format!("/channels/{channel}/messages"),
      body:   Some(body(message, channel, id("id").filter(|_| reply))),
   })
   .await;
   let failed = match sent {
      Ok(response) if (200..300).contains(&response.status) => return,
      Ok(response) => format!("HTTP {}", response.status),
      Err(err) => err.name().to_owned(),
   };
   write(Level::Warn, &format!("repeating a message: {failed}"));
   toast(&format!("Could not repeat the message ({failed})"));
}

fn row(label: &str, icon: Icon) -> Choice {
   Choice {
      label:  label.to_owned(),
      icon:   Some(icon),
      danger: false,
   }
}

fn action(label: &str) -> MessageAction {
   MessageAction {
      row:         row(label, Icon::Mana(ROW_ICON.to_owned())),
      priority:    0,
      conditional: label == REPEAT,
      children:    Vec::new(),
   }
}

/// The message a menu was opened on.
fn menu_message(payload: &str) -> Option<Value> {
   Value::parse(payload)?.get("context")?.get("message")
}

/// Discord has no Copy Text on a message without text, and Repeat goes with it.
fn has_text(message: &Value) -> bool {
   text(message, "content").is_some_and(|content| !content.is_empty())
}

/// The menu's row through the surface, whose label can follow Shift.
fn listen_menu() -> Option<Vec<Listener>> {
   [
      (Hook::MenuRows, MenusKind::Rows),
      (Hook::MenuPressed, MenusKind::Pressed),
   ]
   .into_iter()
   .map(|(hook, kind)| {
      listen(
         hook.into(),
         Surface::Menus.name(),
         kind.name(),
         r#"{"target":"message"}"#,
      )
      .ok()
   })
   .collect()
}

struct RepeatMessages;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write, surfaces],
   description: "Allows you to repeat messages quickly. If you hold shift while clicking the Repeat option, it will reply to the message.",
   version: "1.0.0",
   author: "Tolgchu, thororen",
   min_sunbird: "2026.12.24.1700",
   tags: Hook,
)]
impl Plugin for RepeatMessages {
   async fn init() -> Result<(), String> {
      let mut state = State::default();
      match add_hover_button(Hook::Button.into(), &HoverButton {
         row:         row(BUTTON, Icon::Svg(ICON.to_owned())),
         priority:    0,
         conditional: false,
      }) {
         Ok(button) => state._hover = Some(button),
         Err(_) => {
            match add_message_button(Hook::Button.into(), &action(BUTTON)) {
               Ok(button) => state._actions.push(button),
               Err(err) => write(Level::Info, &format!("no message button: {}", err.name())),
            }
         },
      }
      if let Some(listeners) = listen_menu() {
         state._listeners = listeners;
      } else {
         let held = add_message_action(Hook::Row.into(), &action(REPEAT))
            .map_err(|err| format!("no message menu: {}", err.name()))?;
         let _ = held.place(MenuSide::Before, MenuRow::CopyText.name());
         state._actions.push(held);
      }
      STATE.set(state);
      Ok(())
   }

   fn action_visible(tag: Hook, message: &Message) -> bool {
      tag == Hook::Button || has_text(&message.json())
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      repeat(&message.json()).await;
   }

   fn surface_filter(_tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if !menu_message(&payload).is_some_and(|message| has_text(&message)) {
         return Some("[]".to_owned());
      }
      let label = if shift_held() {
         REPEAT_AND_REPLY
      } else {
         REPEAT
      };
      Some(format!(
         r#"[{{"id":"{ROW}","label":"{label}","icon":"{ROW_ICON}","after":"reply","group":["copy-text"]}}]"#
      ))
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let pressed = Value::parse(&payload).and_then(|press| text(&press, "id"));
      if pressed.as_deref() == Some(ROW)
         && let Some(message) = menu_message(&payload)
      {
         repeat(&message).await;
      }
   }
}
