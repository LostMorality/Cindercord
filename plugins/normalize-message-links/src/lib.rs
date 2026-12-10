use std::cell::RefCell;

use sunbird::plugin::{
   entities::Message,
   types::Icon,
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
      copy,
      current_place,
      toast,
   },
};

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
}

/// Messages loaded from the cache can come without their guild id, so the open
/// channel's guild fills in when the message belongs to it.
fn guild_of(message: &Message, channel: u64) -> Option<u64> {
   message.guild().or_else(|| {
      let place = current_place();
      (place.channel == Some(channel)).then_some(place.guild).flatten()
   })
}

fn clean_link(message: &Message) -> Option<String> {
   let channel = message.channel()?;
   let id = message.id()?;
   let guild = guild_of(message, channel).map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   Some(format!("https://discord.com/channels/{guild}/{channel}/{id}"))
}

struct NormalizeMessageLinks;

#[sunbird_sdk::plugin(
   description: "Adds a Copy Clean Link row that copies message links on discord.com, without canary or ptb",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for NormalizeMessageLinks {
   async fn init() -> Result<(), String> {
      let action = add_message_action(0, &MessageAction {
         row:         Choice {
            label:  "Copy Clean Link".to_owned(),
            icon:   Some(Icon::Mana("Link".to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    vec![],
      })
      .map_err(|err| err.name())?;
      ACTION.set(Some(action));
      Ok(())
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      match clean_link(message) {
         Some(link) => {
            copy(&link);
            toast("Link copied");
         },
         None => toast("Unable to identify message"),
      }
   }
}
