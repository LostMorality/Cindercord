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

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "normalize",
      title = "Clean Copy Link",
      description = "Copy Message Link copies discord.com links, without canary or ptb",
      default = true,
      tweak = NormalizeMessageLinks
   )]
   #[expect(dead_code, reason = "the host holds the tweak itself")]
   normalize:      bool,
   #[setting(
      key = "cleanLinkRow",
      title = "Copy Clean Link row",
      description = "Adds a Copy Clean Link row too, for builds where the fix is not found",
      default = false
   )]
   clean_link_row: bool,
}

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

/// Adds the Copy Clean Link row when `on`, else takes it down.
fn sync_row(on: bool) -> Result<(), String> {
   if !on {
      ACTION.set(None);
      return Ok(());
   }
   if ACTION.with_borrow(Option::is_some) {
      return Ok(());
   }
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
   settings: Options,
   description: "Makes Copy Message Link copy discord.com links, without canary or ptb",
   version: "0.2.0",
   author: "Cindercord",
)]
impl Plugin for NormalizeMessageLinks {
   async fn init() -> Result<(), String> {
      sync_row(Options::load().clean_link_row)
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = sync_row(options.clean_link_row) {
         toast(&format!("Copy Clean Link: {err}"));
      }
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
