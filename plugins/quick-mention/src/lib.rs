//! Port of Vencord's QuickMention by kemo.
//! https://github.com/Vendicated/Vencord/tree/main/src/plugins/quickMention

mod permissions;

use std::cell::RefCell;

use sunbird::plugin::{
   entities::Message,
   log::{
      Level,
      write,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      HoverAction,
      HoverButton,
      MessageAction,
      add_hover_button,
      add_message_action,
      insert_composer,
      toast,
   },
};

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Message,
   /// Reads what the account may do in a channel.
   Room,
}

const SEND_MESSAGES: u64 = 1 << 11;
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2C6.486 2 2 6.486 2 12C2 17.515 6.486 22 12 22C14.039 22 15.993 21.398 17.652 20.259L16.521 18.611C15.195 19.519 13.633 20 12 20C7.589 20 4 16.411 4 12C4 7.589 7.589 4 12 4C16.411 4 20 7.589 20 12V12.782C20 14.17 19.402 15 18.4 15L18.398 15.018C18.338 15.005 18.273 15 18.209 15H18C17.437 15 16.6 14.182 16.6 13.631V12C16.6 9.464 14.537 7.4 12 7.4C9.463 7.4 7.4 9.463 7.4 12C7.4 14.537 9.463 16.6 12 16.6C13.234 16.6 14.35 16.106 15.177 15.313C15.826 16.269 16.93 17 18 17L18.002 16.981C18.064 16.994 18.129 17 18.195 17H18.4C20.552 17 22 15.306 22 12.782V12C22 6.486 17.514 2 12 2ZM12 14.599C10.566 14.599 9.4 13.433 9.4 11.999C9.4 10.565 10.566 9.399 12 9.399C13.434 9.399 14.6 10.565 14.6 11.999C14.6 13.433 13.434 14.599 12 14.599Z"/></svg>"#;

fn mention(id: u64) -> String {
   format!("<@{id}> ")
}

thread_local! {
   static BUTTON: RefCell<Option<HoverAction>> = const { RefCell::new(None) };
   static HELD: RefCell<Option<Action>> = const { RefCell::new(None) };
}

fn row(icon: Icon) -> Choice {
   Choice {
      label:  "Quick Mention".to_owned(),
      icon:   Some(icon),
      danger: false,
   }
}

struct QuickMention;

#[sunbird_sdk::plugin(
   tags: Hook,
   grants: [gateway],
   description: "Adds a quick mention button to the message actions bar",
   version: "1.0.1",
   author: "kemo, Zergiv2",
)]
impl Plugin for QuickMention {
   async fn init() -> Result<(), String> {
      match add_hover_button(Hook::Message.into(), &HoverButton {
         row:         row(Icon::Svg(ICON.to_owned())),
         priority:    0,
         conditional: true,
      }) {
         Ok(button) => {
            BUTTON.set(Some(button));
            return Ok(());
         },
         Err(err) => write(Level::Info, &format!("no hover bar button: {}", err.name())),
      }
      let action = add_message_action(Hook::Message.into(), &MessageAction {
         row:         row(Icon::Mana("At".to_owned())),
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })
      .map_err(|err| format!("no message menu: {}", err.name()))?;
      HELD.set(Some(action));
      Ok(())
   }

   fn action_visible(_tag: Hook, message: &Message) -> bool {
      message.author().and_then(|author| author.id()).is_some()
         && message.channel().is_none_or(|channel| {
            permissions::room(Hook::Room.into(), channel)
               .is_none_or(|room| room.allows(SEND_MESSAGES))
         })
   }

   async fn deferred(_tag: Hook, id: u64) {
      permissions::learn(id).await;
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      let Some(id) = message.author().and_then(|author| author.id()) else {
         toast("No user");
         return;
      };
      if let Err(err) = insert_composer(&mention(id)) {
         toast(&format!("Could not mention: {}", err.name()));
      }
   }
}
