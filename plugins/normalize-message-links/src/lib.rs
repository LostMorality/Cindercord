use std::cell::RefCell;

use sunbird::plugin::{
   entities::Message,
   host::running_on,
   log::{
      Level,
      write,
   },
   tweaks::{
      Held,
      take,
   },
   types::{
      Icon,
      Platform,
   },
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
use sunbird_sdk::Tweak;

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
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

/// Adds a Copy Clean Link row, for desktop builds whose own Copy Message Link
/// can't be cleaned.
fn add_row() -> Result<(), String> {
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

struct NormalizeMessageLinks;

#[sunbird_sdk::plugin(
   description: "Strip canary/ptb from message links",
   version: "0.2.1",
   author: "bb010g",
)]
impl Plugin for NormalizeMessageLinks {
   async fn init() -> Result<(), String> {
      match take(Tweak::NormalizeMessageLinks.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Info,
               &format!("Copy Message Link stays as it is: {}", err.name()),
            );
            if matches!(
               running_on(),
               Platform::Windows | Platform::Linux | Platform::Macos
            ) {
               add_row()?;
            }
         },
      }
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
