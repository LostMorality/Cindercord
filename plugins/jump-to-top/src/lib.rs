//! Port of Vencord's JumpToTop by Kaerion.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/jumpToTop

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   host::{
      defer,
      sleep,
   },
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      current_place,
      discord_texts,
      mount,
      open_url,
   },
};
use sunbird_sdk::{
   Slot,
   Surface,
   WindowKind,
   WindowOp,
};

const PLACE_POLL_MS: u32 = 500;
/// Discord writes a new post to its cache within a few seconds.
const CACHE_TRIES: u8 = 10;

/// Between looks at a post the cache lacks, and, where the host tells when the
/// channel changes, between the looks that only make up for a missed one.
const TOLD_POLL_MS: u32 = 5000;

thread_local! {
   static BUTTON: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   static CHANGES: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static LOOK: RefCell<Look> = RefCell::new(Look::default());
}

/// The button's label, the channel it was last settled for, and the looks left
/// at one the cache lacks.
#[derive(Default)]
struct Look {
   label: String,
   shown: Option<u64>,
   tries: u8,
}

/// Shows or hides the button for the open channel. Whether it is settled.
async fn look() -> bool {
   let channel = current_place().channel;
   let (label, asks) = LOOK.with_borrow_mut(|look| {
      if channel != look.shown {
         look.shown = channel;
         look.tries = CACHE_TRIES;
      }
      (look.label.clone(), look.tries > 0)
   });
   let Some(id) = channel else {
      show(&label, false);
      return true;
   };
   if !asks {
      return true;
   }
   let post = forum_post(id).await;
   LOOK.with_borrow_mut(|look| {
      // Another channel opened meanwhile.
      if look.shown != channel {
         return false;
      }
      look.tries = if post.is_some() { 0 } else { look.tries.saturating_sub(1) };
      show(&label, post != Some(true));
      look.tries == 0
   })
}

/// Whether `channel` is a post in a forum or a media channel, none while the
/// cache lacks it.
async fn forum_post(channel: u64) -> Option<bool> {
   let query = "SELECT coalesce(json_extract(CAST(p.v AS TEXT), '$.type'), 0) IN (15, 16) FROM \
                (SELECT json_extract(CAST(v AS TEXT), '$.parent_id') || '' AS parent FROM \
                channels WHERE k LIKE ? LIMIT 1) AS c LEFT JOIN channels AS p ON p.k LIKE '%' || \
                substr('00000000000000000000' || c.parent, -20)";
   match sql(query.to_owned(), vec![format!("%{channel:020}")]).await {
      Ok(found) => {
         match found.rows.first()?.first()? {
            Cell::Integer(post) => Some(*post != 0),
            _ => None,
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("reading the channel: {err}"));
         Some(false)
      },
   }
}

fn jump_to_top(place: Place) {
   let Some(channel) = place.channel else {
      return;
   };
   let guild = place
      .guild
      .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   // No message is older than the channel, so its own id finds the first one.
   let url = format!("discord://-/channels/{guild}/{channel}/{channel}");
   // Without it the message only flashes.
   let _ = call(Surface::Window.name(), WindowOp::NoFlash.name(), "{}");
   if let Err(err) = open_url(&url) {
      write(
         Level::Warn,
         &format!("opening the first message: {}", err.name()),
      );
   }
}

fn show(label: &str, on: bool) {
   if BUTTON.with_borrow(Option::is_some) == on {
      return;
   }
   if !on {
      BUTTON.set(None);
      return;
   }
   let look = Component::Button(Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Mana("ArrowLargeUp".to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   });
   match Node::create(0, &look).and_then(|node| mount(Slot::HeaderActions.name(), &node)) {
      Ok(mounted) => BUTTON.set(Some(mounted)),
      Err(err) => write(Level::Warn, &format!("no header button: {}", err.name())),
   }
}

struct JumpToTop;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Adds a button to jump to the first message in a channel",
   version: "1.0.0",
   author: "Kaerion",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for JumpToTop {
   async fn init() -> Result<(), String> {
      defer(0, 0);
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      let asked = [("JUMP_TO_TOP".to_owned(), "Jump To Top".to_owned())];
      let label = discord_texts(&asked).pop().unwrap_or_default();
      LOOK.with_borrow_mut(|look| look.label = label);
      CHANGES.set(
         listen(
            0,
            Surface::Window.name(),
            WindowKind::ChannelChanged.name(),
            "null",
         )
         .ok(),
      );
      let told = CHANGES.with_borrow(Option::is_some);
      loop {
         let settled = look().await;
         sleep(if told && settled { TOLD_POLL_MS } else { PLACE_POLL_MS }).await;
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, _payload: String) {
      look().await;
   }

   async fn ui_event(_tag: u32, event: Event, _place: Place) {
      if matches!(event, Event::Press) {
         jump_to_top(current_place());
      }
   }
}
