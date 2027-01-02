mod permissions;

use std::{
   cell::RefCell,
   collections::HashSet,
};

use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::{
      Message,
      MessageFlags,
   },
   host::current_user,
   log::{
      Level,
      write,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuSide,
      MessageAction,
      UiError,
      add_message_action,
      toast,
   },
};
use sunbird_sdk::MenuRow;

const SUPPRESS: u32 = 0;
const UNSUPPRESS: u32 = 1;
/// `deferred`: reads what the account may do in a channel.
const ROOM: u32 = 2;

const EMBED_LINKS: u64 = 1 << 14;

thread_local! {
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static PENDING: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

fn can_toggle(message: &Message) -> bool {
   message.flags().contains(MessageFlags::SUPPRESS_EMBEDS)
      || !message.embeds().is_empty()
      || message
         .snapshots()
         .iter()
         .any(|snapshot| !snapshot.embeds().is_empty())
}

/// Whether the embeds of `message` are the account's to change: on its own
/// messages that takes Embed Links.
fn permitted(message: &Message) -> bool {
   let user = current_user();
   let own = user.is_some() && message.author().and_then(|author| author.id()) == user;
   !own
      || message.channel().is_none_or(|channel| {
         permissions::room(ROOM, channel).is_none_or(|room| room.allows(EMBED_LINKS))
      })
}

/// The original draws a picture, slashed on Suppress. Message rows take only
/// Mana icons, and none is a slashed picture.
fn row(tag: u32) -> MessageAction {
   let (label, icon, danger) = if tag == SUPPRESS {
      ("Suppress Embeds", "EyeSlash", true)
   } else {
      ("Unsuppress Embeds", "Image", false)
   };
   MessageAction {
      row:         Choice {
         label: label.to_owned(),
         icon: Some(Icon::Mana(icon.to_owned())),
         danger,
      },
      priority:    0,
      conditional: true,
      children:    vec![],
   }
}

async fn toggle(message: &Message) {
   let (Some(id), Some(channel)) = (message.id(), message.channel()) else {
      toast("Message is not available");
      return;
   };
   if !PENDING.with_borrow_mut(|pending| pending.insert(id)) {
      return;
   }

   let flags = message.flags();
   let raw = message.encode_flags(flags ^ MessageFlags::SUPPRESS_EMBEDS);
   let result = send(Write {
      method: WriteMethod::Patch,
      path:   format!("/channels/{channel}/messages/{id}"),
      body:   Some(format!("{{\"flags\":{raw}}}")),
   })
   .await;
   PENDING.with_borrow_mut(|pending| pending.remove(&id));

   match result {
      Ok(response) if (200..300).contains(&response.status) => {},
      Ok(response) if response.status == 403 => {
         toast("Could not update embeds (missing permission)")
      },
      Ok(response) => {
         toast(&format!(
            "Could not update embeds (HTTP {})",
            response.status
         ))
      },
      Err(err) => toast(&format!("Could not update embeds ({})", err.name())),
   }
}

struct UnsuppressEmbeds;

#[sunbird_sdk::plugin(
   grants: [discord_write, gateway],
   description: "Allows you to unsuppress embeds in messages",
   version: "1.0.3",
   min_sunbird: "2027.01.02.0130",
   author: "hakuxyz, amaanq",
)]
impl Plugin for UnsuppressEmbeds {
   async fn init() -> Result<(), String> {
      let mut actions = Vec::new();
      for tag in [SUPPRESS, UNSUPPRESS] {
         let action = add_message_action(tag, &row(tag)).map_err(|err| err.name())?;
         // Phones have one place for it.
         if let Err(err) = action.place(MenuSide::Before, MenuRow::Delete.name())
            && err != UiError::NotOnThisPlatform
         {
            write(
               Level::Warn,
               &format!("unsuppress-embeds: a row stays last: {}", err.name()),
            );
         }
         actions.push(action);
      }
      ACTIONS.set(actions);
      Ok(())
   }

   fn action_visible(tag: u32, message: &Message) -> bool {
      let suppressed = message.flags().contains(MessageFlags::SUPPRESS_EMBEDS);
      message.id().is_some()
         && suppressed == (tag == UNSUPPRESS)
         && can_toggle(message)
         && permitted(message)
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == ROOM {
         permissions::learn(id).await;
      }
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      toggle(message).await;
   }
}
