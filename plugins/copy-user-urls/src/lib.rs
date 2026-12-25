//! Port of Vencord's CopyUserURLs by castdrian.
//! https://github.com/Vendicated/Vencord/tree/main/src/plugins/copyUserURLs

use std::cell::RefCell;

use sunbird::plugin::{
   entities::Message,
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      MessageAction,
      UiError,
      add_menu_action,
      add_message_action,
      copy,
   },
};

fn row() -> Choice {
   Choice {
      label:  "Copy User URL".to_owned(),
      icon:   Some(Icon::Mana("Link".to_owned())),
      danger: false,
   }
}

fn author(message: &Message) -> Option<u64> {
   message.author().and_then(|author| author.id())
}

fn copy_url(id: u64) {
   // In angle brackets, as the original copies it: Discord shows no embed for
   // it.
   copy(&format!("<https://discord.com/users/{id}>"));
}

thread_local! {
   static HELD: RefCell<Option<Action>> = const { RefCell::new(None) };
}

struct CopyUserUrls;

#[sunbird_sdk::plugin(
   grants: [],
   description: "Adds a 'Copy User URL' option to the user context menu.",
   version: "1.0.2",
   author: "castdrian, Zergiv2",
)]
impl Plugin for CopyUserUrls {
   async fn init() -> Result<(), String> {
      let user = MenuAction {
         row:         row(),
         priority:    0,
         conditional: false,
         children:    vec![],
      };
      let action = match add_menu_action(0, MenuTarget::User, &user) {
         Ok(action) => action,
         // Phones refuse person menu rows; a message row covers them.
         Err(UiError::NotOnThisPlatform) => {
            add_message_action(0, &MessageAction {
               row:         row(),
               priority:    0,
               conditional: true,
               children:    vec![],
            })
            .map_err(|err| err.name())?
         },
         Err(err) => return Err(err.name().into()),
      };
      HELD.set(Some(action));
      Ok(())
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      author(message).is_some()
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      if let Some(id) = author(message) {
         copy_url(id);
      }
   }

   async fn menu_action(_tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      copy_url(id);
   }
}
