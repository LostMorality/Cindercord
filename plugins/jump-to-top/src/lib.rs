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

/// How often the open channel is checked, where the host sends no event when
/// it changes or the channel isn't looked up yet.
const PLACE_POLL_MS: u32 = 500;
/// How often it is checked otherwise, to make up for a missed event.
const TOLD_POLL_MS: u32 = 5000;
/// The most polls between two looks for a channel Discord's cache lacks. The
/// wait doubles up to it, since a new post is cached within a few seconds.
const MAX_WAIT: u32 = 60;

/// The open channel and its button.
#[derive(Default)]
struct Look {
   label:   String,
   /// The channel and its server.
   open:    Option<(u64, Option<u64>)>,
   /// Whether `open` was looked up.
   checked: bool,
   /// Polls left until the next look, and how many the one after waits.
   retry:   u32,
   wait:    u32,
   button:  Option<Mounted>,
}

thread_local! {
   static CHANGES: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static LOOK: RefCell<Look> = RefCell::new(Look::default());
}

// A missing row or uncached parent leaves the button hidden until the next
// lookup.
async fn eligible(channel: u64, guild: Option<u64>) -> Option<bool> {
   let query = "SELECT CASE WHEN json_extract(CAST(c.v AS TEXT), '$.type') = 11 THEN \
                json_extract(CAST(p.v AS TEXT), '$.type') NOT IN (15, 16) ELSE 1 END FROM \
                channels c LEFT JOIN channels p ON p.k = substr(c.k, 1, 21) || \
                substr('00000000000000000000' || json_extract(CAST(c.v AS TEXT), '$.parent_id'), \
                -20) WHERE c.k = ?";
   let key = format!("{:020}:{channel:020}", guild.unwrap_or(0));
   match sql(query.to_owned(), vec![key]).await {
      Ok(found) => {
         match found.rows.first()?.first()? {
            Cell::Integer(value) => Some(*value != 0),
            _ => None,
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("reading the channel: {err}"));
         None
      },
   }
}

/// Shows or hides the button for the open channel. Whether it is settled.
async fn look() -> bool {
   let place = current_place();
   let open = place.channel.map(|id| (id, place.guild));
   let due = LOOK.with_borrow_mut(|look| {
      if look.open != open {
         look.open = open;
         look.checked = false;
         look.retry = 0;
         look.wait = 1;
         look.button = None;
      }
      !look.checked && look.retry == 0
   });
   let Some((channel, guild)) = open else {
      return true;
   };
   if due {
      let allowed = eligible(channel, guild).await;
      let now = current_place();
      LOOK.with_borrow_mut(|look| {
         // Another channel opened meanwhile, or another look was quicker.
         if (now.channel, now.guild) != (Some(channel), guild) || look.open != open || look.checked {
            return;
         }
         if let Some(allowed) = allowed {
            look.checked = true;
            if allowed {
               look.button = button(&look.label);
            }
         } else {
            look.retry = look.wait;
            look.wait = MAX_WAIT.min(look.wait * 2);
         }
      });
   }
   LOOK.with_borrow(|look| look.open == open && look.checked)
}

fn jump_to_top(place: Place) {
   let Some(channel) = place.channel else {
      return;
   };
   let guild = place
      .guild
      .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   // Without it the message only flashes.
   let _ = call(Surface::Window.name(), WindowOp::NoFlash.name(), "{}");
   // No message is older than the channel, so its own id finds the first one.
   if let Err(err) = open_url(&format!("discord://-/channels/{guild}/{channel}/{channel}")) {
      write(
         Level::Warn,
         &format!("opening the first message: {}", err.name()),
      );
   }
}

fn button(label: &str) -> Option<Mounted> {
   let look = Component::Button(Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Mana("ArrowLargeUp".to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   });
   match Node::create(0, &look).and_then(|node| mount(Slot::HeaderActions.name(), &node)) {
      Ok(mounted) => Some(mounted),
      Err(err) => {
         write(Level::Warn, &format!("no header button: {}", err.name()));
         None
      },
   }
}

struct JumpToTop;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Adds a button to jump to the first message in a channel",
   version: "1.0.1",
   author: "Kaerion",
   enabled: false,
   min_sunbird: "2027.01.02.0130",
)]
impl Plugin for JumpToTop {
   async fn init() -> Result<(), String> {
      defer(0, 0);
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      let label = "Jump To Top".to_owned();
      let asked = [("JUMP_TO_TOP".to_owned(), label.clone())];
      let label = discord_texts(&asked).pop().unwrap_or(label);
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
         LOOK.with_borrow_mut(|look| look.retry = look.retry.saturating_sub(1));
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, _payload: String) {
      look().await;
   }

   async fn ui_event(_tag: u32, event: Event, place: Place) {
      if matches!(event, Event::Press) {
         jump_to_top(place);
      }
   }
}
