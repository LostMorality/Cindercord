use std::{
   cell::RefCell,
   collections::HashSet,
};

use sunbird::plugin::{
   discord::RequestError,
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   log::{
      Level,
      write,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_menu_action,
      toast,
   },
};

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static IN_FLIGHT: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

fn request_error(err: RequestError) -> &'static str {
   match err {
      RequestError::NoSessionYet => "not signed in yet",
      RequestError::BadPath => "bad request path",
      RequestError::Network => "network error",
   }
}

async fn delete(channel: u64) -> Result<(), String> {
   let request = Write {
      method: WriteMethod::Delete,
      path:   format!("/channels/{channel}"),
      body:   None,
   };
   match send(request).await {
      Ok(response) if (200..300).contains(&response.status) => Ok(()),
      Ok(response) if response.status == 403 => Err("you lack Manage Channels here".to_owned()),
      Ok(response) if response.status == 404 => Err("the channel is already gone".to_owned()),
      Ok(response) => Err(format!("Discord returned HTTP {}", response.status)),
      Err(err) => Err(request_error(err).to_owned()),
   }
}

struct FastDeleteChannels;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write],
   description: "Adds a channel menu row that deletes the channel at once, without the confirm dialog",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for FastDeleteChannels {
   async fn init() -> Result<(), String> {
      let row = MenuAction {
         row:         Choice {
            label:  "Delete Now".to_owned(),
            icon:   Some(Icon::Mana("Trash".to_owned())),
            danger: true,
         },
         priority:    0,
         conditional: false,
         children:    Vec::new(),
      };
      let action = add_menu_action(0, MenuTarget::Channel, &row)
         .map_err(|err| format!("no menu row on channels: {}", err.name()))?;
      ACTION.set(Some(action));
      Ok(())
   }

   async fn menu_action(_tag: u32, _child: Option<u32>, target: MenuTarget, id: u64) {
      if target != MenuTarget::Channel {
         return;
      }
      if !IN_FLIGHT.with_borrow_mut(|pending| pending.insert(id)) {
         return;
      }
      let result = delete(id).await;
      IN_FLIGHT.with_borrow_mut(|pending| pending.remove(&id));
      if let Err(reason) = result {
         write(Level::Warn, &format!("deleting channel {id}: {reason}"));
         toast(&format!("Delete failed: {reason}"));
      }
   }
}
