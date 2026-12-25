//! Port of Equicord's CopyUserMention by Cortex and castdrian.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/copyUserMention

use std::cell::RefCell;

use sunbird::plugin::{
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_menu_action,
      copy,
   },
};

thread_local! {
   static HELD: RefCell<Option<Action>> = const { RefCell::new(None) };
}

struct CopyUserMention;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Adds a button to copy user's mention on the user context menu, works best with ValidUser.",
   version: "1.0.0",
   author: "Cortex, castdrian",
)]
impl Plugin for CopyUserMention {
   async fn init() -> Result<(), String> {
      let action = add_menu_action(0, MenuTarget::User, &MenuAction {
         row:         Choice {
            label:  "Copy User Mention".to_owned(),
            icon:   Some(Icon::Mana("At".to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    vec![],
      })
      .map_err(|err| err.name())?;
      HELD.set(Some(action));
      Ok(())
   }

   async fn menu_action(_tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      copy(&format!("<@{id}>"));
   }
}
