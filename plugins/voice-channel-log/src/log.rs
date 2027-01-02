//! What happened in the user's voice channel, kept until Discord closes.

use std::collections::{
   HashMap,
   HashSet,
};

use crate::{
   Options,
   sunbird::plugin::{
      gateway::{
         voice_flags,
         voice_states,
      },
      host::now,
      json::Value,
   },
};

/// How long after the user's own join others are taken to have been there.
const SETTLING_MS: u64 = 5_000;

pub fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

pub fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text()
}

fn flag(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|on| on.boolean()).unwrap_or(false)
}

#[derive(Clone)]
pub struct Emoji {
   pub id:   Option<u64>,
   pub name: String,
}

/// The name of an activity Discord doesn't know, until it does.
pub const UNKNOWN: &str = "Unknown activity";

#[derive(Clone)]
pub struct App {
   pub id:   u64,
   pub name: Option<String>,
   pub icon: Option<String>,
}

#[derive(Clone)]
pub enum What {
   Join,
   Leave,
   /// Whether it was to another channel, and not from one.
   Move {
      away: bool,
   },
   Sound {
      id:    String,
      emoji: Option<Emoji>,
   },
   Mute(bool),
   Deafen(bool),
   Video(bool),
   Stream(bool),
   Activity(App),
   ActivityStop(App),
}

pub struct Entry {
   pub user: u64,
   pub at:   u64,
   pub what: What,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Flags {
   mute:   bool,
   deaf:   bool,
   video:  bool,
   stream: bool,
}

impl Flags {
   fn read(state: &Value) -> Self {
      Self {
         mute:   flag(state, "mute"),
         deaf:   flag(state, "deaf"),
         video:  flag(state, "self_video"),
         stream: flag(state, "self_stream"),
      }
   }
}

/// What a person's rows show of them.
#[derive(Clone, Default)]
pub struct Person {
   pub name:   Option<String>,
   pub avatar: Option<String>,
}

impl Person {
   pub fn read(user: &Value) -> Self {
      Self {
         name:   text(user, "global_name").or_else(|| text(user, "username")),
         avatar: text(user, "avatar"),
      }
   }
}

#[derive(Default)]
pub struct Log {
   entries:        HashMap<u64, Vec<Entry>>,
   /// The voice channel this client is in.
   pub own:        Option<u64>,
   /// When the user's call began.
   pub started:    Option<u64>,
   joined_at:      u64,
   /// The voice channel of each person Discord told of, and its server.
   channels:       HashMap<u64, (u64, Option<u64>)>,
   flags:          HashMap<u64, Flags>,
   /// Those already there when the plugin started.
   existing:       HashSet<u64>,
   activities:     HashSet<(u64, u64)>,
   pub blocked:    HashSet<u64>,
   pub people:     HashMap<u64, Person>,
   /// Avatars people have for one server, by server and person.
   pub server_art: HashMap<(u64, u64), String>,
}

impl Log {
   pub fn of(&self, channel: u64) -> &[Entry] {
      self.entries.get(&channel).map_or(&[], Vec::as_slice)
   }

   pub fn clear(&mut self, channel: u64) {
      self.entries.remove(&channel);
   }

   fn add(&mut self, channel: u64, user: u64, what: What) {
      self.entries.entry(channel).or_default().push(Entry {
         user,
         at: now(),
         what,
      });
   }

   fn logs(&self, options: &Options, user: u64) -> bool {
      !(options.ignore_blocked && self.blocked.contains(&user))
   }

   /// Takes over who the host knows to be in voice, in `channel` or, in place
   /// of all known before, anywhere.
   pub fn seed(&mut self, channel: Option<u64>) {
      if channel.is_none() {
         self.channels.clear();
      }
      for state in voice_states(channel) {
         self
            .channels
            .insert(state.user, (state.channel, state.guild));
         // The host may be ahead of the events still on their way here.
         if !self.flags.contains_key(&state.user)
            && let Some(on) = voice_flags(state.user)
         {
            self.flags.insert(state.user, Flags {
               mute:   on.mute,
               deaf:   on.deaf,
               video:  on.self_video,
               stream: on.self_stream,
            });
         }
      }
   }

   /// Starts over in the call this client is in, if any.
   pub fn begin(&mut self, options: &Options, me: Option<u64>, own: Option<u64>) {
      self.end();
      self.seed(None);
      self.own = own;
      let (Some(me), Some(channel)) = (me, own) else {
         return;
      };
      self.joined_at = now();
      self.started = Some(self.joined_at);
      if options.join_leave {
         self.add(channel, me, What::Join);
      }
      self.existing = voice_states(Some(channel))
         .iter()
         .map(|state| state.user)
         .collect();
   }

   pub fn end(&mut self) {
      self.own = None;
      self.started = None;
      self.flags.clear();
      self.activities.clear();
      self.existing.clear();
   }

   /// This client picked voice channel `own`, or left with `None`. A move to
   /// another channel is not logged.
   pub fn pick(&mut self, options: &Options, me: u64, own: Option<u64>) {
      let before = std::mem::replace(&mut self.own, own);
      match (before, own) {
         (Some(left), None) => {
            if options.join_leave {
               self.add(left, me, What::Leave);
            }
            self.started = None;
            self.activities.clear();
         },
         (None, Some(joined)) => {
            self.joined_at = now();
            self.started = Some(self.joined_at);
            if options.join_leave {
               self.add(joined, me, What::Join);
            }
         },
         _ => {},
      }
      if own != before && own.is_some() {
         self.seed(own);
      }
   }

   /// The voice state of someone else changed, in server `guild`.
   pub fn voice(&mut self, options: &Options, user: u64, guild: Option<u64>, state: &Value) {
      let channel = unsigned(state, "channel_id");
      // Someone who went on to another server's call may be told as having
      // left the first one only afterwards.
      if channel.is_none()
         && guild.is_some()
         && self
            .channels
            .get(&user)
            .is_some_and(|(_, known)| *known != guild)
      {
         return;
      }
      let old = match channel {
         Some(channel) => self.channels.insert(user, (channel, guild)),
         None => self.channels.remove(&user),
      }
      .map(|(channel, _)| channel);
      if !self.logs(options, user) {
         return;
      }
      if let Some(member) = state.get("member") {
         self.learn(guild, user, &member);
      }
      let flags = Flags::read(state);
      let before = self.flags.get(&user).copied();
      if old == channel && before.is_none() {
         self.flags.insert(user, flags);
         return;
      }
      let mine = |channel: Option<u64>| channel.is_some() && channel == self.own;
      let (to, from) = (mine(channel), mine(old));
      match (old, channel) {
         (None, Some(channel)) => {
            let there =
               now().saturating_sub(self.joined_at) < SETTLING_MS || self.existing.remove(&user);
            if !there && options.join_leave && to {
               self.add(channel, user, What::Join);
            }
         },
         (Some(old), None) if options.join_leave && from => self.add(old, user, What::Leave),
         (Some(old), Some(channel)) if options.join_leave && old != channel => {
            if from {
               self.add(old, user, What::Move { away: true });
            }
            if to {
               self.add(channel, user, What::Move { away: false });
            }
         },
         _ => {},
      }
      let Some(channel) = channel else {
         self.flags.remove(&user);
         return;
      };
      if let Some(before) = before
         && (to || from)
      {
         if options.mute_deafen {
            if flags.mute != before.mute {
               self.add(channel, user, What::Mute(flags.mute));
            }
            if flags.deaf != before.deaf {
               self.add(channel, user, What::Deafen(flags.deaf));
            }
         }
         if options.video && flags.video != before.video {
            self.add(channel, user, What::Video(flags.video));
         }
         if options.stream && flags.stream != before.stream {
            self.add(channel, user, What::Stream(flags.stream));
         }
      }
      self.flags.insert(user, flags);
   }

   fn learn(&mut self, guild: Option<u64>, user: u64, member: &Value) {
      if let Some(account) = member.get("user") {
         self.people.insert(user, Person::read(&account));
      }
      if let Some(guild) = guild {
         match text(member, "avatar") {
            Some(hash) => self.server_art.insert((guild, user), hash),
            None => self.server_art.remove(&(guild, user)),
         };
      }
   }

   pub fn sound(&mut self, options: &Options, event: &Value) {
      let (Some(channel), Some(user)) = (unsigned(event, "channel_id"), unsigned(event, "user_id"))
      else {
         return;
      };
      // The sounds every server has are numbered, the others have ids.
      let id = event
         .get("sound_id")
         .and_then(|id| Some(id.unsigned()?.to_string()));
      if let Some(id) = id
         && options.soundboard
         && self.own == Some(channel)
         && self.logs(options, user)
      {
         let emoji = event.get("emoji").and_then(|emoji| {
            Some(Emoji {
               id:   unsigned(&emoji, "id"),
               name: text(&emoji, "name")?,
            })
         });
         self.add(channel, user, What::Sound { id, emoji });
      }
   }

   /// Who joined and who left the activity `event` is about, none when
   /// nothing is to be logged.
   pub fn activity(&mut self, options: &Options, event: &Value) -> Option<Activity> {
      if !options.activity {
         return None;
      }
      let channel = unsigned(&event.get("location")?, "channel_id")?;
      if self.own != Some(channel) {
         return None;
      }
      let app = unsigned(event, "application_id")?;
      let there = event
         .get("participants")
         .map(|people| people.items())
         .unwrap_or_default()
         .iter()
         .filter_map(|person| unsigned(person, "user_id"))
         .collect::<Vec<_>>();
      let mut joined = Vec::new();
      for &user in &there {
         if self.logs(options, user) && self.activities.insert((user, app)) {
            joined.push(user);
         }
      }
      let left = self
         .activities
         .extract_if(|(user, known)| *known == app && !there.contains(user))
         .map(|(user, _)| user)
         .collect::<Vec<_>>();
      (!joined.is_empty() || !left.is_empty()).then_some(Activity {
         channel,
         app,
         joined,
         left,
      })
   }

   /// Logs `activity` without its name, which [`Self::name_activity`] adds
   /// once it is known, so entries keep the order things happened in.
   pub fn log_activity(&mut self, activity: &Activity) {
      let app = App {
         id:   activity.app,
         name: None,
         icon: None,
      };
      for &user in &activity.joined {
         self.add(activity.channel, user, What::Activity(app.clone()));
      }
      for &user in &activity.left {
         self.add(activity.channel, user, What::ActivityStop(app.clone()));
      }
   }

   pub fn name_activity(&mut self, app: &App) {
      for entry in self.entries.values_mut().flatten() {
         if let What::Activity(known) | What::ActivityStop(known) = &mut entry.what
            && known.id == app.id
            && known.name.as_deref().is_none_or(|name| name == UNKNOWN)
         {
            known.clone_from(app);
         }
      }
   }
}

pub struct Activity {
   channel: u64,
   pub app: u64,
   joined:  Vec<u64>,
   left:    Vec<u64>,
}
