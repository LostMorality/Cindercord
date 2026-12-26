//! Port of Vencord's KeepCurrentChannel by Nuckyz.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/keepCurrentChannel
//!
//! The original hears of every channel Discord selects. Where plugins don't,
//! this looks at the open one twice a second.

use std::cell::RefCell;

use sunbird::plugin::{
   gateway::online_friends,
   host::{
      current_user,
      defer,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   stores::sql,
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      current_place,
      open_url,
   },
};
use sunbird_sdk::{
   Surface,
   WindowKind,
};

const STORED: &str = "KeepCurrentChannel_previousData";
const POLL_MS: u32 = 500;
/// The same where Discord tells of an opened channel, in case one was missed.
const TOLD_POLL_MS: u32 = 5_000;
/// Looks a link gets to bring its channel up before the open one counts again.
const OPENING: u8 = 20;
/// Looks another account may be in front before it counts as signed in anew
/// and not as switched to.
const SWITCHING: u8 = 20;
/// Discord writes the channels it loads to its cache within a few seconds.
const CACHE_TRIES: u8 = 12;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Spot {
   guild:   Option<u64>,
   channel: Option<u64>,
}

impl Spot {
   fn here() -> Self {
      let place = current_place();
      Self {
         guild:   place.guild,
         channel: place.channel,
      }
   }

   fn stored() -> Option<Self> {
      let stored = Value::parse(&storage::get(STORED)?)?;
      let id = |key: &str| stored.get(key).and_then(|id| id.unsigned());
      Some(Self {
         guild:   id("guildId"),
         channel: id("channelId"),
      })
   }

   fn store(self) {
      let id = |id: Option<u64>| id.map_or_else(|| "null".to_owned(), |id| format!("\"{id}\""));
      let json = format!(
         r#"{{"guildId":{},"channelId":{}}}"#,
         id(self.guild),
         id(self.channel)
      );
      if let Err(err) = storage::set(STORED, &json) {
         write(Level::Warn, &format!("saving the channel: {}", err.name()));
      }
   }
}

#[derive(Default)]
struct State {
   /// The account the open channel is watched for.
   user:     Option<u64>,
   previous: Option<Spot>,
   /// The spot of the look before, saved once it is seen twice so nothing seen
   /// halfway through an account switch is.
   seen:     Option<Spot>,
   /// A channel being opened, and the looks left for it to come up.
   opening:  Option<(Spot, u8)>,
   /// Goes up with every channel gone back to, so an older try gives up.
   turn:     u64,
   /// Looks at which another account than `user` was in front.
   strange:  u8,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static CHANGES: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

fn with<T>(act: impl FnOnce(&mut State) -> T) -> T {
   STATE.with_borrow_mut(act)
}

/// Whether the account in front has `channel`, none when that can't be read.
async fn known(channel: u64) -> Option<bool> {
   let query = "SELECT 1 FROM channels WHERE k LIKE ? LIMIT 1";
   match sql(query.to_owned(), vec![format!("%{channel:020}")]).await {
      Ok(found) => Some(!found.rows.is_empty()),
      Err(err) => {
         write(Level::Warn, &format!("reading the channels: {err}"));
         None
      },
   }
}

async fn restore(spot: Spot) {
   let turn = with(|state| {
      state.turn += 1;
      state.turn
   });
   let Some(channel) = spot.channel else {
      return;
   };
   let mut from = current_place().channel;
   let mut tries = CACHE_TRIES;
   loop {
      if spot.channel == from {
         return;
      }
      let found = known(channel).await;
      let here = current_place().channel;
      // Another account came to the front, or the user went elsewhere.
      if with(|state| state.turn) != turn || from.is_some() && here != from {
         return;
      }
      from = here;
      match found {
         Some(true) if spot.channel == from => return,
         Some(true) => break,
         Some(false) if tries > 0 => tries -= 1,
         _ => return,
      }
      sleep(POLL_MS).await;
   }
   let guild = spot
      .guild
      .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   match open_url(&format!("discord://-/channels/{guild}/{channel}")) {
      Ok(()) => with(|state| state.opening = Some((spot, OPENING))),
      Err(err) => write(Level::Warn, &format!("opening the channel: {}", err.name())),
   }
}

/// Looks at the open channel. Whether it is saved and nothing is awaited.
fn look() -> bool {
   let user = current_user();
   let here = Spot::here();
   if user.is_none() || user != current_user() {
      return false;
   }
   with(|state| {
      if user != state.user {
         state.seen = None;
         state.strange += 1;
         if state.strange >= SWITCHING {
            state.user = user;
            state.strange = 0;
         }
         return false;
      }
      state.strange = 0;
      if let Some((spot, left)) = state.opening {
         state.opening = (here.channel != spot.channel && left > 0).then(|| (spot, left - 1));
         if state.opening.is_some() {
            return false;
         }
      }
      if state.seen.replace(here) == Some(here) && state.previous != Some(here) {
         state.previous = Some(here);
         here.store();
      }
      state.previous == Some(here)
   })
}

struct KeepCurrentChannel;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Attempt to navigate to the channel you were in before switching accounts or loading Discord.",
   version: "1.0.0",
   author: "Nuckyz",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for KeepCurrentChannel {
   async fn init() -> Result<(), String> {
      defer(0, 0);
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      // Known once Discord is connected. A link opened before that would
      // start a second Discord.
      while online_friends().is_none() || current_user().is_none() {
         sleep(POLL_MS).await;
      }
      let previous = Spot::stored();
      with(|state| {
         state.user = current_user();
         state.previous = previous;
      });
      if let Some(spot) = previous {
         restore(spot).await;
      }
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
         let settled = look();
         sleep(if told && settled { TOLD_POLL_MS } else { POLL_MS }).await;
      }
   }

   /// Another channel is open. Looked at twice, as nothing counts that was only
   /// there for a moment.
   async fn surface_event(_tag: u32, _area: String, _kind: String, _payload: String) {
      look();
      sleep(POLL_MS).await;
      look();
   }

   async fn account_switched(user: u64) {
      let previous = with(|state| {
         // Nothing is watched yet while Discord still loads.
         state.user?;
         state.user = Some(user);
         state.seen = None;
         state.opening = None;
         state.strange = 0;
         state.previous
      });
      if let Some(spot) = previous {
         restore(spot).await;
      }
   }
}
