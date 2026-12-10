use std::cell::RefCell;

use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::Message,
   json::Kind,
   log::{
      Level,
      write,
   },
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
      toast,
   },
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Pin,
   Unpin,
}

thread_local! {
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

/// `None` when the message isn't cached as JSON, so neither state is known.
fn pinned(message: &Message) -> Option<bool> {
   let json = message.json();
   if json.kind() != Kind::Object {
      return None;
   }
   Some(json.get("pinned").and_then(|value| value.boolean()).unwrap_or(false))
}

fn row(label: &str, priority: i32) -> MessageAction {
   MessageAction {
      row: Choice {
         label:  label.to_owned(),
         icon:   None,
         danger: false,
      },
      priority,
      conditional: true,
      children: Vec::new(),
   }
}

fn failure_text(status: u16, pin: bool) -> String {
   let verb = if pin { "pin" } else { "unpin" };
   match status {
      403 => format!("No permission to {verb} here"),
      404 => format!("Couldn't {verb}: message not found"),
      400 if pin => "Couldn't pin: pin limit reached".to_owned(),
      429 => "Rate limited, try again shortly".to_owned(),
      _ => format!("Couldn't {verb} (HTTP {status})"),
   }
}

async fn set_pinned(message: &Message, pin: bool) {
   let (Some(channel), Some(id)) = (message.channel(), message.id()) else {
      toast("This message can't be pinned");
      return;
   };
   let request = Write {
      method: if pin { WriteMethod::Put } else { WriteMethod::Delete },
      path:   format!("/channels/{channel}/pins/{id}"),
      body:   None,
   };
   match send(request).await {
      Ok(response) if (200..300).contains(&response.status) => {
         toast(if pin { "Message pinned" } else { "Message unpinned" });
      },
      Ok(response) => toast(&failure_text(response.status, pin)),
      Err(err) => {
         write(Level::Warn, &format!("pin request failed: {}", err.name()));
         toast("Couldn't reach Discord");
      },
   }
}

struct BypassPinPrompt;

#[sunbird_sdk::plugin(
   tags: Hook,
   grants: [discord_write],
   description: "Adds message menu rows that pin or unpin without the confirmation prompt",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for BypassPinPrompt {
   async fn init() -> Result<(), String> {
      let pin = add_message_action(Hook::Pin.into(), &row("Pin without prompt", 10))?;
      let unpin = add_message_action(
         Hook::Unpin.into(),
         &row("Unpin without prompt", 10),
      )?;
      ACTIONS.set(vec![pin, unpin]);
      Ok(())
   }

   fn action_visible(tag: Hook, message: &Message) -> bool {
      match (tag, pinned(message)) {
         (Hook::Pin, Some(true)) | (Hook::Unpin, Some(false) | None) => false,
         (Hook::Pin, _) | (Hook::Unpin, Some(true)) => true,
      }
   }

   async fn message_action(tag: Hook, _child: Option<u32>, message: &Message) {
      set_pinned(message, tag == Hook::Pin).await;
   }
}
