use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      now,
      sleep,
   },
   ui::{
      Panel,
      UserPanel,
      add_user_panel,
   },
};
use sunbird_sdk::Event;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Format {
   #[choice(value = "stopwatch", label = "30:23:00:42")]
   Stopwatch,
   #[choice(value = "human", label = "30d 23h 00m 42s")]
   Human,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "format",
      title = "Format",
      description = "Compact or human readable format:",
      default = Format::Stopwatch
   )]
   format: Format,
}

#[derive(Default)]
struct State {
   hooks:    Vec<Subscription>,
   panel:    Option<UserPanel>,
   me:       Option<u64>,
   /// Each signed-in account's voice session, from its READY. A voice state for
   /// another session is another device's call. An account has none when the
   /// plugin started after its READY.
   sessions: HashMap<u64, String>,
   channel:  Option<u64>,
   /// When the current call started, 0 outside one. A tick loop stops once it
   /// no longer matches.
   started:  u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// Equicord's stopwatch format: `MM:SS`, `HH:MM:SS` past an hour and
/// `D:HH:MM:SS` past a day. Its human one leaves out the units ahead of the
/// first with a value.
fn format(ms: u64, style: Format) -> String {
   let seconds = ms / 1000;
   let (days, hours) = (seconds / 86_400, seconds / 3600 % 24);
   let (minutes, seconds) = (seconds / 60 % 60, seconds % 60);
   if style == Format::Human {
      return match (days, hours, minutes) {
         (0, 0, 0) => format!("{seconds}s"),
         (0, 0, _) => format!("{minutes}m {seconds}s"),
         (0, ..) => format!("{hours}h {minutes}m {seconds}s"),
         _ => format!("{days}d {hours}h {minutes}m {seconds}s"),
      };
   }
   match (days, hours) {
      (0, 0) => format!("{minutes:02}:{seconds:02}"),
      (0, _) => format!("{hours:02}:{minutes:02}:{seconds:02}"),
      _ => format!("{days}:{hours:02}:{minutes:02}:{seconds:02}"),
   }
}

/// The time is in a card of its own, as plugins can't add to Discord's
/// connection status, so a title says what it times.
fn drawn(since: u64) -> Panel {
   Panel {
      image:    None,
      title:    "In call".to_owned(),
      subtitle: format(now().saturating_sub(since), Options::load().format),
      progress: None,
      buttons:  Vec::new(),
   }
}

/// Moves to `channel`, and returns when the call started if a new one did.
fn follow(state: &mut State, channel: Option<u64>, session: Option<String>) -> Option<u64> {
   // You have one voice state, so a call another device took ends this one.
   let known = state.me.and_then(|me| state.sessions.get(&me));
   let channel = if session.is_some() && known.is_some() && session.as_ref() != known {
      None
   } else {
      channel
   };
   if channel == state.channel {
      return None;
   }
   state.channel = channel;
   state.started = if channel.is_some() { now() } else { 0 };
   if state.started == 0 {
      if let Some(panel) = &state.panel {
         panel.update(None);
      }
      return None;
   }
   Some(state.started)
}

struct CallTimer;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway],
   description: "Add a call timer for yourself in the connection status.",
   version: "0.4.0",
   author: "pieter0101",
   settings: Options,
)]
impl Plugin for CallTimer {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let panel = add_user_panel(None)?;
      let hooks = vec![
         subscribe(0, Event::Ready.name(), all)?,
         subscribe(0, Event::VoiceStateUpdate.name(), all)?,
      ];

      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.panel = Some(panel);
         state.me = current_user();
      });
      Ok(())
   }

   async fn account_switched(user: u64) {
      STATE.with_borrow_mut(|state| {
         state.me = Some(user);
         follow(state, None, None);
      });
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let json = payload.json();
      if payload.event() == Event::Ready.name() {
         let me = json
            .get("user")
            .and_then(|user| user.get("id"))
            .and_then(|id| id.unsigned());
         let session = json.get("session_id").and_then(|id| id.text());
         // Desktop keeps every signed-in account connected, each with a READY
         // of its own.
         let front = current_user().or(me);
         STATE.with_borrow_mut(|state| {
            state.me = front.or(state.me);
            if let (Some(me), Some(session)) = (me, session) {
               state.sessions.insert(me, session);
            }
         });
         return;
      }

      let user = json.get("user_id").and_then(|id| id.unsigned());
      let channel = json.get("channel_id").and_then(|id| id.unsigned());
      let session = json.get("session_id").and_then(|id| id.text());
      let Some(since) = STATE.with_borrow_mut(|state| {
         if user.is_none() || user != state.me {
            return None;
         }
         follow(state, channel, session)
      }) else {
         return;
      };

      while STATE.with_borrow(|state| {
         let live = state.started == since;
         if live && let Some(panel) = &state.panel {
            panel.update(Some(&drawn(since)));
         }
         live
      }) {
         let wait = 1000 - now().saturating_sub(since) % 1000;
         sleep(u32::try_from(wait).unwrap_or(1000)).await;
      }
   }
}
