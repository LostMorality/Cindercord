//! Who is in which voice channel, for every account signed in here, from the
//! gateway's voice states. A plugin turned on during a call reads it instead
//! of waiting for the next one.

use std::{
   borrow::Cow,
   collections::{
      HashMap,
      HashSet,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

use serde::{
   Deserialize,
   Deserializer,
   de::{
      DeserializeOwned,
      Error as _,
   },
};

/// Someone in a voice channel, or in a DM's call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceState {
   pub user:        u64,
   pub channel:     u64,
   /// None for a call in a DM or a group DM.
   pub guild:       Option<u64>,
   /// Whether `user` is an account signed in here, in the call from this
   /// client and not from another device. The account in front counts as here
   /// where no READY told its session.
   pub this_client: bool,
}

/// Where an account's own voice is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnVoice {
   /// Discord hasn't told yet.
   Unknown,
   Outside,
   Joined(VoiceState),
}

/// What someone in a call has on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "Discord's own flags, one by one")]
pub struct VoiceFlags {
   pub mute:        bool,
   pub deaf:        bool,
   pub self_mute:   bool,
   pub self_deaf:   bool,
   pub self_video:  bool,
   /// Whether they share through Go Live.
   pub self_stream: bool,
}

struct Entry {
   state:     VoiceState,
   flags:     VoiceFlags,
   /// Grows with each join, so a channel's callers list in the order they
   /// came.
   order:     u64,
}

#[derive(Default)]
struct Calls {
   users:    HashMap<u64, Entry>,
   /// The gateway session of each account signed in here.
   sessions: HashMap<u64, String>,
   /// Everyone told as having left, so an account whose READY went unseen is
   /// known to be outside.
   left:     HashSet<u64>,
   next:     u64,
}

static CALLS: Mutex<Option<Calls>> = Mutex::new(None);

fn calls() -> MutexGuard<'static, Option<Calls>> {
   CALLS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes what gateway event `name` tells about voice.
pub fn follow(name: &str, json: &str) {
   let Some(event) = Event::parse(name, json) else {
      return;
   };
   match event {
      Ok(event) => calls().get_or_insert_default().apply(event),
      // The error can quote the payload.
      Err(err) => log::warn!("voice: {name} does not parse: {:?}", err.classify()),
   }
}

/// Who is in `channel`, or in any voice channel, in the order they joined.
#[must_use]
pub fn states(channel: Option<u64>) -> Vec<VoiceState> {
   let front = crate::account::current_user();
   calls()
      .as_ref()
      .map_or_else(Vec::new, |calls| calls.states(front, channel))
}

/// Where the account in front is.
#[must_use]
pub fn own() -> OwnVoice {
   let Some(front) = crate::account::current_user() else {
      return OwnVoice::Unknown;
   };
   calls()
      .as_ref()
      .map_or(OwnVoice::Unknown, |calls| calls.own(front))
}

/// What `user` has on in the call they are in, if any.
#[must_use]
pub fn flags(user: u64) -> Option<VoiceFlags> {
   calls().as_ref()?.flags(user)
}

/// The key of the Go Live stream the account in front runs from this client.
#[must_use]
pub fn own_stream() -> Option<String> {
   let front = crate::account::current_user()?;
   calls().as_ref()?.stream(front)
}

/// A snowflake, which Discord sends as text.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Id(u64);

impl<'de> Deserialize<'de> for Id {
   fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
      #[derive(Deserialize)]
      #[serde(untagged)]
      enum Raw<'a> {
         Number(u64),
         Text(#[serde(borrow)] Cow<'a, str>),
      }
      match Raw::deserialize(deserializer)? {
         Raw::Number(id) => Ok(Self(id)),
         Raw::Text(text) => text.parse().map(Self).map_err(D::Error::custom),
      }
   }
}

#[derive(Deserialize)]
struct State {
   user_id:     Id,
   channel_id:  Option<Id>,
   guild_id:    Option<Id>,
   session_id:  Option<String>,
   mute:        Option<bool>,
   deaf:        Option<bool>,
   self_mute:   Option<bool>,
   self_deaf:   Option<bool>,
   self_video:  Option<bool>,
   self_stream: Option<bool>,
}

impl State {
   fn flags(&self) -> VoiceFlags {
      let on = |flag: Option<bool>| flag == Some(true);
      VoiceFlags {
         mute:        on(self.mute),
         deaf:        on(self.deaf),
         self_mute:   on(self.self_mute),
         self_deaf:   on(self.self_deaf),
         self_video:  on(self.self_video),
         self_stream: on(self.self_stream),
      }
   }
}

#[derive(Deserialize)]
struct User {
   id: Id,
}

/// A server's whole list of callers, left out where the event has none.
#[derive(Deserialize)]
struct Guild {
   id:           Id,
   voice_states: Option<Vec<State>>,
}

#[derive(Deserialize)]
struct Ready {
   user:       User,
   session_id: String,
   #[serde(default)]
   guilds:     Vec<Guild>,
}

#[derive(Deserialize)]
struct Supplemental {
   #[serde(default)]
   guilds: Vec<Guild>,
}

#[derive(Deserialize)]
struct Batch {
   guild_id:     Option<Id>,
   #[serde(default)]
   voice_states: Vec<State>,
}

#[derive(Deserialize)]
struct Passive {
   guild_id:             Id,
   #[serde(default)]
   updated_voice_states: Vec<State>,
   #[serde(default)]
   removed_voice_states: Vec<Id>,
}

#[derive(Deserialize)]
struct Call {
   channel_id:   Id,
   #[serde(default)]
   voice_states: Vec<State>,
}

/// A deleted server or call. An outage marks one unavailable while it goes on.
#[derive(Deserialize)]
struct Gone {
   #[serde(alias = "channel_id")]
   id:          Id,
   #[serde(default)]
   unavailable: bool,
}

enum Event {
   Ready(Ready),
   Supplemental(Supplemental),
   State(State),
   Batch(Batch),
   Passive(Passive),
   GuildCreate(Guild),
   GuildDelete(Gone),
   CallCreate(Call),
   CallDelete(Gone),
}

impl Event {
   /// `None` for an event that tells nothing about voice.
   fn parse(name: &str, json: &str) -> Option<serde_json::Result<Self>> {
      fn read<T: DeserializeOwned>(
         json: &str,
         event: impl FnOnce(T) -> Event,
      ) -> serde_json::Result<Event> {
         serde_json::from_str(json).map(event)
      }
      Some(match name {
         "READY" => read(json, Self::Ready),
         "READY_SUPPLEMENTAL" => read(json, Self::Supplemental),
         "VOICE_STATE_UPDATE" => read(json, Self::State),
         // A list of states, or an object holding one.
         "VOICE_STATE_UPDATE_BATCH" if json.trim_start().starts_with('[') => {
            read(json, |voice_states| {
               Self::Batch(Batch {
                  guild_id: None,
                  voice_states,
               })
            })
         },
         "VOICE_STATE_UPDATE_BATCH" => read(json, Self::Batch),
         "PASSIVE_UPDATE_V2" => read(json, Self::Passive),
         "GUILD_CREATE" => read(json, Self::GuildCreate),
         "GUILD_DELETE" => read(json, Self::GuildDelete),
         "CALL_CREATE" => read(json, Self::CallCreate),
         "CALL_DELETE" => read(json, Self::CallDelete),
         _ => return None,
      })
   }
}

impl Calls {
   fn apply(&mut self, event: Event) {
      match event {
         Event::Ready(ready) => {
            let me = ready.user.id.0;
            let known = self.sessions.insert(me, ready.session_id);
            // The same READY again, after what already followed it.
            if known.is_some() && known.as_ref() == self.sessions.get(&me) {
               return;
            }
            // A new session starts outside voice, and what changed while there
            // was none is never told. Another account's calls stay.
            let alone = self.sessions.len() == 1;
            self.users.retain(|&user, entry| {
               let listed = |id| ready.guilds.iter().any(|guild| guild.id.0 == id);
               !alone && user != me && !entry.state.guild.is_some_and(listed)
            });
            for guild in ready.guilds {
               self.replace(guild);
            }
         },
         Event::Supplemental(supplemental) => {
            for guild in supplemental.guilds {
               self.replace(guild);
            }
         },
         Event::State(state) => self.track(&state, None),
         Event::Batch(batch) => {
            for state in batch.voice_states {
               self.track(&state, batch.guild_id);
            }
         },
         Event::Passive(update) => {
            for state in update.updated_voice_states {
               self.track(&state, Some(update.guild_id));
            }
            self.users.retain(|&user, entry| {
               entry.state.guild != Some(update.guild_id.0)
                  || !update.removed_voice_states.contains(&Id(user))
            });
         },
         Event::GuildCreate(guild) => self.replace(guild),
         Event::GuildDelete(guild) if !guild.unavailable => {
            self
               .users
               .retain(|_, entry| entry.state.guild != Some(guild.id.0));
         },
         Event::CallCreate(call) => {
            for state in call.voice_states {
               self.track(
                  &State {
                     channel_id: Some(call.channel_id),
                     ..state
                  },
                  None,
               );
            }
         },
         Event::CallDelete(call) if !call.unavailable => {
            self
               .users
               .retain(|_, entry| entry.state.channel != call.id.0);
         },
         Event::GuildDelete(_) | Event::CallDelete(_) => {},
      }
   }

   fn track(&mut self, state: &State, guild: Option<Id>) {
      let user = state.user_id.0;
      let guild = state.guild_id.or(guild).map(|id| id.0);
      let known = self.users.get(&user);
      let Some(channel) = state.channel_id.map(|id| id.0) else {
         // Someone who went on to another server's call may be told as having
         // left the first one only afterwards.
         let moved_on = guild.is_some() && known.is_some_and(|entry| entry.state.guild != guild);
         if !moved_on {
            self.users.remove(&user);
            self.left.insert(user);
         }
         return;
      };
      let order = match known {
         Some(entry) if entry.state.channel == channel => entry.order,
         _ => {
            self.next += 1;
            self.next
         },
      };
      let this_client = self
         .sessions
         .get(&user)
         .is_some_and(|session| state.session_id.as_ref() == Some(session));
      self.users.insert(user, Entry {
         state: VoiceState {
            user,
            channel,
            guild,
            this_client,
         },
         flags: state.flags(),
         order,
      });
   }

   /// Takes a server's whole list of callers.
   fn replace(&mut self, guild: Guild) {
      let Some(states) = guild.voice_states else {
         return;
      };
      self.users.retain(|&user, entry| {
         entry.state.guild != Some(guild.id.0)
            || states.iter().any(|state| state.user_id == Id(user))
      });
      for state in states {
         self.track(&state, Some(guild.id));
      }
   }

   fn seen(&self, front: Option<u64>, state: VoiceState) -> VoiceState {
      let assumed = front == Some(state.user) && !self.sessions.contains_key(&state.user);
      VoiceState {
         this_client: state.this_client || assumed,
         ..state
      }
   }

   fn states(&self, front: Option<u64>, channel: Option<u64>) -> Vec<VoiceState> {
      let mut found = self
         .users
         .values()
         .filter(|entry| channel.is_none_or(|channel| entry.state.channel == channel))
         .collect::<Vec<_>>();
      found.sort_unstable_by_key(|entry| entry.order);
      found
         .into_iter()
         .map(|entry| self.seen(front, entry.state))
         .collect()
   }

   fn own(&self, user: u64) -> OwnVoice {
      match self.users.get(&user) {
         Some(entry) => OwnVoice::Joined(self.seen(Some(user), entry.state)),
         None if self.sessions.contains_key(&user) || self.left.contains(&user) => {
            OwnVoice::Outside
         },
         None => OwnVoice::Unknown,
      }
   }

   fn flags(&self, user: u64) -> Option<VoiceFlags> {
      self.users.get(&user).map(|entry| entry.flags)
   }

   fn stream(&self, user: u64) -> Option<String> {
      let entry = self
         .users
         .get(&user)
         .filter(|entry| entry.flags.self_stream)?;
      let VoiceState {
         channel,
         guild,
         this_client,
         ..
      } = self.seen(Some(user), entry.state);
      this_client.then(|| {
         guild.map_or_else(
            || format!("call:{channel}:{user}"),
            |guild| format!("guild:{guild}:{channel}:{user}"),
         )
      })
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   const ME: u64 = 1;

   fn after(events: &[(&str, &str)]) -> Calls {
      let mut calls = Calls::default();
      for (name, json) in events {
         calls.apply(Event::parse(name, json).unwrap().unwrap());
      }
      calls
   }

   fn users(calls: &Calls, channel: u64) -> Vec<u64> {
      calls.states(None, Some(channel)).iter().map(|state| state.user).collect()
   }

   const READY: (&str, &str) = (
      "READY",
      r#"{"user":{"id":"1"},"session_id":"this","guilds":[{"id":"7","name":"x"}]}"#,
   );

   #[test]
   fn knows_a_call_that_was_going_on() {
      let calls = after(&[
         READY,
         (
            "READY_SUPPLEMENTAL",
            r#"{"guilds":[{"id":"7","voice_states":[
               {"user_id":"3","channel_id":"70","session_id":"a"},
               {"user_id":"2","channel_id":"70","session_id":"b"},
               {"user_id":"4","channel_id":"71","session_id":"c"}]}]}"#,
         ),
         (
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"1","channel_id":"70","guild_id":"7","session_id":"this"}"#,
         ),
      ]);
      assert_eq!(users(&calls, 70), [3, 2, ME]);
      assert_eq!(calls.states(None, None).len(), 4);
      assert_eq!(
         calls.own(ME),
         OwnVoice::Joined(VoiceState {
            user:        ME,
            channel:     70,
            guild:       Some(7),
            this_client: true,
         })
      );
   }

   #[test]
   fn an_account_is_outside_only_once_it_signed_in() {
      assert_eq!(after(&[]).own(ME), OwnVoice::Unknown);
      assert_eq!(after(&[READY]).own(ME), OwnVoice::Outside);
      let joined = r#"{"user_id":"1","channel_id":"70","session_id":"some"}"#;
      let calls = after(&[("VOICE_STATE_UPDATE", joined)]);
      assert!(matches!(calls.own(ME), OwnVoice::Joined(state) if state.this_client));
      let join = r#"{"user_id":"1","channel_id":"70","session_id":"phone"}"#;
      let calls = after(&[READY, ("VOICE_STATE_UPDATE", join)]);
      assert!(matches!(calls.own(ME), OwnVoice::Joined(state) if !state.this_client));
      let left = r#"{"user_id":"1","channel_id":null}"#;
      let calls = after(&[("VOICE_STATE_UPDATE", joined), ("VOICE_STATE_UPDATE", left)]);
      assert_eq!(calls.own(ME), OwnVoice::Outside);
   }

   #[test]
   fn knows_what_callers_have_on() {
      let calls = after(&[
         (
            "GUILD_CREATE",
            r#"{"id":"7","voice_states":[
               {"user_id":"2","channel_id":"70","mute":true,"self_mute":true,"self_video":true},
               {"user_id":"3","channel_id":"70"}]}"#,
         ),
         (
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"3","channel_id":"70","guild_id":"7","deaf":true,"self_deaf":true}"#,
         ),
      ]);
      assert_eq!(
         calls.flags(2),
         Some(VoiceFlags {
            mute: true,
            self_mute: true,
            self_video: true,
            ..VoiceFlags::default()
         })
      );
      assert_eq!(
         calls.flags(3),
         Some(VoiceFlags {
            deaf: true,
            self_deaf: true,
            ..VoiceFlags::default()
         })
      );
      assert_eq!(calls.flags(4), None);
   }

   #[test]
   fn knows_the_stream_this_client_runs() {
      let shares = |event: &str| after(&[READY, ("VOICE_STATE_UPDATE", event)]).stream(ME);
      assert_eq!(
         shares(
            r#"{"user_id":"1","channel_id":"70","guild_id":"7","session_id":"this","self_stream":true}"#
         )
         .as_deref(),
         Some("guild:7:70:1")
      );
      assert_eq!(
         shares(r#"{"user_id":"1","channel_id":"90","session_id":"this","self_stream":true}"#)
            .as_deref(),
         Some("call:90:1")
      );
      for none in [
         r#"{"user_id":"1","channel_id":"90","session_id":"phone","self_stream":true}"#,
         r#"{"user_id":"1","channel_id":"90","session_id":"this","self_stream":false}"#,
         r#"{"user_id":"1","channel_id":"90","session_id":"this"}"#,
         r#"{"user_id":"1","channel_id":null,"self_stream":true}"#,
      ] {
         assert_eq!(shares(none), None);
      }
   }

   #[test]
   fn a_new_session_starts_over_and_a_repeated_one_does_not() {
      let states = [
         READY,
         ("GUILD_CREATE", r#"{"id":"7","voice_states":[{"user_id":"2","channel_id":"70"}]}"#),
         ("GUILD_CREATE", r#"{"id":"8","voice_states":[{"user_id":"4","channel_id":"80"}]}"#),
         ("CALL_CREATE", r#"{"channel_id":"90","voice_states":[{"user_id":"3"},{"user_id":"1"}]}"#),
      ];
      let with = |json| after(&[&states[..], &[("READY", json)]].concat());
      assert_eq!(with(READY.1).states(None, None).len(), 4);

      let calls = with(r#"{"user":{"id":"1"},"session_id":"next","guilds":[{"id":"7"}]}"#);
      assert_eq!(calls.states(None, None), []);
      assert_eq!(calls.own(ME), OwnVoice::Outside);

      let calls = with(r#"{"user":{"id":"5"},"session_id":"other","guilds":[{"id":"7"}]}"#);
      assert_eq!(users(&calls, 70).len(), 0);
      assert_eq!(users(&calls, 80), [4]);
      assert_eq!(users(&calls, 90), [3, ME]);
   }

   #[test]
   fn a_late_leave_from_another_server_keeps_the_new_call() {
      let mut events = vec![
         (
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"2","channel_id":"80","guild_id":"8"}"#,
         ),
         (
            "VOICE_STATE_UPDATE",
            r#"{"user_id":"2","channel_id":null,"guild_id":"7"}"#,
         ),
      ];
      assert_eq!(users(&after(&events), 80), [2]);
      events.push((
         "VOICE_STATE_UPDATE",
         r#"{"user_id":"2","channel_id":null,"guild_id":"8"}"#,
      ));
      assert_eq!(after(&events).states(None, None), []);
   }

   #[test]
   fn servers_and_calls_come_and_go() {
      let joined = [
         (
            "GUILD_CREATE",
            r#"{"id":"7","voice_states":[{"user_id":"2","channel_id":"70"}]}"#,
         ),
         (
            "CALL_CREATE",
            r#"{"channel_id":"90","ringing":[],"voice_states":[{"user_id":"3"}]}"#,
         ),
         (
            "VOICE_STATE_UPDATE_BATCH",
            r#"[{"user_id":"4","channel_id":"70","guild_id":"7"}]"#,
         ),
         (
            "VOICE_STATE_UPDATE_BATCH",
            r#"{"guild_id":"7","voice_states":[{"user_id":"5","channel_id":"70"}]}"#,
         ),
      ];
      let with = |more: &[(&str, &str)]| after(&[&joined, more].concat());
      assert_eq!(users(&with(&[]), 70), [2, 4, 5]);
      assert_eq!(with(&[]).states(None, Some(90))[0].guild, None);

      let passive = r#"{"guild_id":"7","updated_voice_states":[{"user_id":"6","channel_id":"70"}],
         "removed_voice_states":["2","3"]}"#;
      let calls = with(&[("PASSIVE_UPDATE_V2", passive)]);
      assert_eq!(users(&calls, 70), [4, 5, 6]);
      assert_eq!(users(&calls, 90), [3]);

      let outage = [("GUILD_DELETE", r#"{"id":"7","unavailable":true}"#)];
      assert_eq!(users(&with(&outage), 70).len(), 3);
      assert_eq!(users(&with(&[("GUILD_DELETE", r#"{"id":"7"}"#)]), 70).len(), 0);
      assert_eq!(users(&with(&[("CALL_DELETE", r#"{"channel_id":"90"}"#)]), 90).len(), 0);
   }
}
