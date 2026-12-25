//! Port of Equicord's AutoDNDWhilePlaying by thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/autoDndWhilePlaying.discordDesktop

mod status;

use std::cell::RefCell;

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::sleep,
   json::Value,
   surfaces::{
      Listener,
      listen,
   },
};
use sunbird_sdk::{
   Event,
   GamesKind,
   Surface,
};

/// The waits before a status that could not be brought back is tried again.
/// After the last one, the end of the next game tries.
const RETRY_MS: [u32; 3] = [2_000, 10_000, 30_000];

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Status {
   #[choice(value = "online", label = "Online")]
   Online,
   #[choice(value = "idle", label = "Idle")]
   Idle,
   #[choice(value = "dnd", label = "Do Not Disturb")]
   DoNotDisturb,
   #[choice(value = "invisible", label = "Invisible")]
   Invisible,
}

impl Status {
   const fn name(self) -> &'static str {
      match self {
         Self::Online => "online",
         Self::Idle => "idle",
         Self::DoNotDisturb => "dnd",
         Self::Invisible => "invisible",
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "statusToSet",
      title = "Status To Set",
      description = "Status to set while playing a game",
      default = Status::DoNotDisturb
   )]
   status_to_set: Status,
}

#[derive(Default)]
struct State {
   /// The games running, as last told.
   games:  u64,
   /// The status as last seen or set here.
   last:   Option<String>,
   /// The status to go back to once no game runs.
   saved:  Option<String>,
   _hooks: Option<(Subscription, Listener)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Follows the status setting. One picked by hand is kept after the game.
fn follow(status: &str) {
   STATE.with_borrow_mut(|state| {
      if state.last.as_deref() != Some(status) {
         state.last = Some(status.to_owned());
         state.saved = None;
      }
   });
}

/// Sets `status` in place of `before`, `false` when Discord did not take it.
async fn set(status: &str, before: &str) -> bool {
   STATE.with_borrow_mut(|state| state.last = Some(status.to_owned()));
   let done = status::set(status).await;
   STATE.with_borrow_mut(|state| {
      if !done && state.last.as_deref() == Some(status) {
         state.last = Some(before.to_owned());
      }
   });
   done
}

/// Goes back from `status` to the one from before the game.
async fn restore(status: &str) {
   let account = status::account();
   let mut waits = RETRY_MS.into_iter();
   while let Some(saved) = STATE.with_borrow_mut(|state| state.saved.take()) {
      if status == saved || set(&saved, status).await {
         return;
      }
      STATE.with_borrow_mut(|state| {
         // Not over one picked meanwhile, or another account's.
         if state.last.as_deref() == Some(status) && status::account() == account {
            state.saved.get_or_insert(saved);
         }
      });
      let Some(wait) = waits.next() else {
         return;
      };
      sleep(wait).await;
      if status::account() != account || STATE.with_borrow(|state| state.games) > 0 {
         return;
      }
   }
}

async fn games_changed(running: u64) {
   STATE.with_borrow_mut(|state| state.games = running);
   let Some(status) = status::current().await else {
      return;
   };
   follow(&status);
   // The game may have ended while the status was read.
   if STATE.with_borrow(|state| state.games) > 0 {
      let wanted = Options::load().status_to_set.name();
      if status != wanted && status != "invisible" {
         STATE.with_borrow_mut(|state| state.saved = Some(status.clone()));
         set(wanted, &status).await;
      }
   } else {
      restore(&status).await;
   }
}

struct AutoDndWhilePlaying;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_write, surfaces],
   description: "Automatically updates your online status (online, idle, dnd) when launching games",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "thororen",
)]
impl Plugin for AutoDndWhilePlaying {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let settings = subscribe(0, Event::UserSettingsProtoUpdate.name(), all)?;
      let games = listen(0, Surface::Games.name(), GamesKind::Changed.name(), "null")
         .map_err(|err| format!("can't tell when a game runs: {}", err.name()))?;
      STATE.with_borrow_mut(|state| state._hooks = Some((settings, games)));
      if let Some(status) = status::current().await {
         follow(&status);
      }
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      if let Some(status) = status::updated(&payload.json()) {
         follow(&status);
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let running = Value::parse(&payload).and_then(|event| event.get("running")?.unsigned());
      if let Some(running) = running {
         games_changed(running).await;
      }
   }

   async fn account_switched(_user: u64) {
      status::forget();
      STATE.with_borrow_mut(|state| {
         state.last = None;
         state.saved = None;
      });
   }
}
