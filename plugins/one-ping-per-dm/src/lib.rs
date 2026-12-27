//! Port of Vencord's OnePingPerDM by ProffDea.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/onePingPerDM
//!
//! The original drops the sound from one notification. Here the next message
//! sound Discord plays is left out, and on hosts that can't do that its message
//! sounds are silent while it handles a message that shouldn't ping.

mod notify;
mod rules;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::rewrite_handler;
use notify::{
   items,
   on,
   unsigned,
};
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Route,
      observe,
   },
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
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
   rewrite::intercept,
   sounds::{
      SoundSource,
      names,
      preview,
      silence,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::call,
   tweaks::Held,
};
use sunbird_sdk::{
   AudioOp,
   Event,
   Surface,
};

const DM: u64 = 1;
const GROUP_DM: u64 = 3;
/// How long Discord may take to play the sound of a message it was handed.
const PLAYING_MS: u32 = 1_000;

/// The kinds of DM pings are held back in.
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Affected {
   #[choice(value = "both_dms", label = "Both")]
   Both,
   #[choice(value = "user_dm", label = "User DMs")]
   User,
   #[choice(value = "group_dm", label = "Group DMs")]
   Group,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "channelToAffect",
      title = "Channel To Affect",
      description = "Select the type of DM for the plugin to affect",
      default = Affected::Both
   )]
   channel_to_affect: Affected,
   #[setting(
      key = "allowMentions",
      title = "Allow Mentions",
      description = "Receive audio pings for @mentions",
      default = false
   )]
   allow_mentions:    bool,
   #[setting(
      key = "allowEveryone",
      title = "Allow Everyone",
      description = "Receive audio pings for @everyone and @here in group DMs",
      default = false
   )]
   allow_everyone:    bool,
   #[setting(
      key = "ignoreUsers",
      title = "Ignore Users",
      description = "User IDs (comma + space) whose pings should NEVER be throttled",
      default = ""
   )]
   ignore_users:      String,
   #[setting(
      key = "alwaysPlaySound",
      title = "Always Play Sound",
      description = "Play the message notification sound even when its disabled",
      default = false
   )]
   always_play_sound: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Arriving,
   Arrived,
   Read,
   Ready,
   ChannelCreated,
   Settings,
   Server,
   Quiet,
   ThreadCreated,
   ThreadChanged,
   ThreadsListed,
   ThreadMembers,
   ThreadGone,
   /// Discord's request telling its servers a channel was read.
   Ack,
   /// The same for many channels at once.
   AckBulk,
}

#[derive(Default)]
struct State {
   hooks:  Vec<Subscription>,
   reads:  Vec<Interceptor>,
   /// The bundled sounds a message can play.
   sounds: Vec<String>,
   /// The newest message of each private channel with something unread.
   unread: HashMap<u64, u64>,
   /// The types of private channels.
   kinds:  HashMap<u64, u64>,
   /// Messages held back, by id, for [`Hook::Arrived`] to leave alone.
   quiet:  HashSet<u64>,
   silent: Vec<Held>,
   /// Whether the host was last asked to leave a sound out.
   skips:  bool,
   turn:   u64,
}

impl State {
   /// Leaves out the sound of the message Discord is about to be handed, or
   /// says the host can't.
   fn skip(&mut self) -> bool {
      let names = self
         .sounds
         .iter()
         .map(|name| format!("\"{name}\""))
         .collect::<Vec<_>>()
         .join(",");
      self.skips = skip_next(&names);
      self.skips
   }

   /// Lets the next message sound be heard, whether or not Discord played one
   /// for those held back.
   fn hear(&mut self) {
      self.silent.clear();
      if std::mem::take(&mut self.skips) {
         skip_next("");
      }
   }

   fn hush(&mut self) {
      if !self.silent.is_empty() {
         return;
      }
      for name in &self.sounds {
         match silence(name) {
            Ok(held) => self.silent.push(held),
            Err(err) => write(Level::Warn, &format!("silencing {name}: {}", err.name())),
         }
      }
   }

   /// Whether `message` came to a channel read up to it, or is none this holds
   /// back.
   fn may_ping(&mut self, message: &Value, options: &Options, me: Option<u64>) -> bool {
      let author = message
         .get("author")
         .and_then(|author| unsigned(&author, "id"));
      let Some(channel) =
         unsigned(message, "channel_id").filter(|_| unsigned(message, "guild_id").is_none())
      else {
         return true;
      };
      if author.is_some() && author == me {
         // Discord reads a channel up to the account's own message.
         self.unread.remove(&channel);
         return true;
      }
      let id = unsigned(message, "id").unwrap_or(0);
      let first = self.unread.insert(channel, id).is_none();
      let group = unsigned(message, "channel_type").or_else(|| self.kinds.get(&channel).copied())
         == Some(GROUP_DM);
      let mentions_me = || {
         items(message, "mentions")
            .iter()
            .any(|user| me.is_some() && unsigned(user, "id") == me)
      };
      first
         || author.is_some_and(|author| {
            options
               .ignore_users
               .split(", ")
               .any(|id| id.trim().parse() == Ok(author))
         })
         || group && options.channel_to_affect == Affected::User
         || !group && options.channel_to_affect == Affected::Group
         || options.allow_mentions && mentions_me()
         || options.allow_everyone && on(message, "mention_everyone")
   }

   /// Takes `channel` as read up to `message`. A newer message leaves it
   /// unread.
   fn read(&mut self, channel: u64, message: Option<u64>) {
      if let Some(&newest) = self.unread.get(&channel)
         && message.is_none_or(|message| message >= newest)
      {
         self.unread.remove(&channel);
      }
   }

   fn learn(&mut self, channel: &Value) {
      if let (Some(id), Some(kind @ (DM | GROUP_DM))) =
         (unsigned(channel, "id"), unsigned(channel, "type"))
      {
         self.kinds.insert(id, kind);
      }
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<T>(act: impl FnOnce(&mut State) -> T) -> T {
   STATE.with_borrow_mut(act)
}

/// The private channels READY counts unread messages in.
fn unread_in(ready: &Value) -> HashMap<u64, u64> {
   let newest = items(ready, "private_channels")
      .iter()
      .filter_map(|channel| {
         Some((
            unsigned(channel, "id")?,
            unsigned(channel, "last_message_id").unwrap_or(0),
         ))
      })
      .collect::<HashMap<_, _>>();
   let states = ready.get("read_state");
   states
      .as_ref()
      .and_then(|states| states.get("entries"))
      .or(states)
      .map(|entries| entries.items())
      .unwrap_or_default()
      .iter()
      .filter(|entry| unsigned(entry, "mention_count").is_some_and(|count| count > 0))
      .filter_map(|entry| {
         let channel = unsigned(entry, "id")?;
         Some((channel, *newest.get(&channel)?))
      })
      .collect()
}

/// The channel and message of `/channels/<channel>/messages/<message>/ack`.
fn acked(path: &str) -> Option<(u64, u64)> {
   let path = path.split('?').next()?;
   let (channel, message) = path
      .strip_prefix("/channels/")?
      .strip_suffix("/ack")?
      .split_once("/messages/")?;
   Some((channel.parse().ok()?, message.parse().ok()?))
}

/// Compares the client's own read positions with the newest message of each
/// unread channel, since the answer to a bulk read names no channel.
async fn read_as_cached() {
   let channels = with(|state| {
      state
         .unread
         .keys()
         .map(|id| format!("{id:020}"))
         .collect::<Vec<_>>()
   });
   if channels.is_empty() {
      return;
   }
   let slots = vec!["?"; channels.len()].join(",");
   let query = format!(
      "SELECT k, CAST(json_extract(CAST(v AS TEXT), '$.ack_message_id') AS TEXT) FROM read_states \
       WHERE k IN ({slots})"
   );
   let Ok(found) = sql(query, channels).await else {
      return;
   };
   for row in found.rows {
      if let [Cell::Text(channel), Cell::Text(message)] = row.as_slice()
         && let (Ok(channel), Ok(message)) = (channel.parse(), message.parse())
      {
         with(|state| state.read(channel, Some(message)));
      }
   }
}

async fn learn_channels() {
   let query = format!(
      "SELECT CAST(v AS TEXT) FROM channels WHERE json_extract(CAST(v AS TEXT), '$.type') IN \
       ({DM}, {GROUP_DM})"
   );
   match sql(query, Vec::new()).await {
      Ok(found) => {
         let channels = found.rows.iter().filter_map(|row| {
            match row.first()? {
               Cell::Text(text) => Value::parse(text),
               _ => None,
            }
         });
         with(|state| channels.for_each(|channel| state.learn(&channel)));
      },
      Err(err) => write(Level::Warn, &format!("reading channels: {err}")),
   }
}

/// Leaves out the next play of one of `sounds`, a JSON list's items, or with
/// none of them no more. Whether the host can.
fn skip_next(sounds: &str) -> bool {
   call(
      Surface::Audio.name(),
      AudioOp::SkipNext.name(),
      &format!("{{\"sounds\":[{sounds}],\"ms\":{PLAYING_MS}}}"),
   )
   .is_ok()
}

/// The sound Discord has for `message`: one for DMs, one for replies to the
/// account and one for the rest.
fn sound_of(message: &Value) -> &'static str {
   if unsigned(message, "guild_id").is_none() {
      return "message3";
   }
   let answered = message
      .get("referenced_message")
      .and_then(|answered| unsigned(&answered.get("author")?, "id"));
   if answered.is_some() && answered == current_user() {
      "message2"
   } else {
      "message1"
   }
}

async fn play(message: &Value) {
   if !notify::notifies(message).await {
      return;
   }
   let known = |name: &str| with(|state| state.sounds.iter().any(|sound| sound == name));
   let name = Some(sound_of(message))
      .filter(|name| known(name))
      .unwrap_or("message1");
   if let Err(err) = preview(SoundSource::Bundled(name.to_owned()), 100).await {
      write(Level::Warn, &format!("playing {name}: {}", err.name()));
   }
}

struct OnePingPerDm;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [rewrite, surfaces, discord_read],
   settings: Options,
   description: "If unread messages are sent by a user in DMs multiple times, you'll only receive one audio ping. Read the messages to reset the limit",
   version: "1.1.0",
   author: "ProffDea",
   min_sunbird: "2026.12.24.1700",
   tags: Hook,
)]
impl Plugin for OnePingPerDm {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let sounds = names()
         .map_err(|err| format!("no sounds here: {}", err.name()))?
         .into_iter()
         .filter(|name| {
            matches!(name.as_str(), "message1" | "message2" | "message3")
               || name.ends_with("_message1")
         })
         .collect();
      let mut hooks = vec![
         intercept(Hook::Arriving.into(), Event::MessageCreate.name(), all)?,
         subscribe(Hook::Arrived.into(), Event::MessageCreate.name(), all)?,
         subscribe(Hook::Ready.into(), Event::Ready.name(), all)?,
      ];
      for (hook, event) in [
         (Hook::Read, "MESSAGE_ACK"),
         (Hook::ChannelCreated, "CHANNEL_CREATE"),
         (Hook::Settings, "USER_GUILD_SETTINGS_UPDATE"),
         (Hook::Server, "GUILD_UPDATE"),
         (Hook::ThreadCreated, "THREAD_CREATE"),
         (Hook::ThreadChanged, "THREAD_MEMBER_UPDATE"),
         (Hook::ThreadsListed, "THREAD_LIST_SYNC"),
         (Hook::ThreadMembers, "THREAD_MEMBERS_UPDATE"),
         (Hook::ThreadGone, "THREAD_DELETE"),
      ] {
         match subscribe(hook.into(), event, all) {
            Ok(found) => hooks.push(found),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      let posts = |prefix: &str, suffix: Option<&str>| {
         Route {
            method:   Some(Method::Post),
            endpoint: Endpoint::Path(Pattern {
               prefix: prefix.to_owned(),
               suffix: suffix.map(str::to_owned),
            }),
         }
      };
      let reads = vec![
         observe(Hook::Ack.into(), &posts("/channels/", Some("/ack"))),
         observe(Hook::AckBulk.into(), &posts("/read-states/ack-bulk", None)),
      ];
      with(|state| {
         state.sounds = sounds;
         state.hooks = hooks;
         state.reads = reads;
         if Options::load().always_play_sound {
            state.hush();
         }
      });
      learn_channels().await;
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if key != OptionsKey::AlwaysPlaySound {
         return;
      }
      with(|state| {
         state.turn += 1;
         if options.always_play_sound {
            // Discord's own sound would come on top.
            state.hush();
         } else {
            state.silent.clear();
         }
      });
   }

   fn rewrite(_tag: Hook, payload: &Payload) -> rewrite_handler::Verdict {
      let options = Options::load();
      let message = payload.json();
      let me = current_user();
      with(|state| {
         let pings = state.may_ping(&message, &options, me);
         if options.always_play_sound {
            if !pings && let Some(id) = payload.id() {
               state.quiet.insert(id);
            }
         } else if !pings {
            if !state.skip() {
               state.turn += 1;
               state.hush();
               defer(Hook::Quiet.into(), state.turn);
            }
         } else if (state.skips || !state.silent.is_empty())
            && (unsigned(&message, "guild_id").is_none() || notify::could_notify(&message))
         {
            // The rest of a server's messages can wait, since they don't ping.
            state.hear();
         }
      });
      rewrite_handler::Verdict::Keep
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Quiet => {
            sleep(PLAYING_MS).await;
            with(|state| {
               if state.turn == id {
                  state.silent.clear();
               }
            });
         },
         Hook::Ready => {
            sleep(notify::CACHE_LAG_MS).await;
            notify::forget();
            learn_channels().await;
         },
         _ => {},
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::Arrived => {
            let quiet = payload
               .id()
               .is_some_and(|id| with(|state| state.quiet.remove(&id)));
            if Options::load().always_play_sound {
               if !quiet {
                  play(&payload.json()).await;
               }
            } else if with(|state| !state.unread.is_empty())
               && let Some(guild) = unsigned(&payload.json(), "guild_id")
            {
               // The next message of a DM here is held back.
               notify::learn(guild).await;
            }
         },
         Hook::Read => {
            let read = payload.json();
            if let Some(channel) = unsigned(&read, "channel_id") {
               with(|state| {
                  if !on(&read, "manual") {
                     state.read(channel, unsigned(&read, "message_id"));
                  } else if state.kinds.contains_key(&channel) {
                     let marked = unsigned(&read, "message_id").unwrap_or(0);
                     state.unread.entry(channel).or_insert(marked);
                  }
               });
            }
         },
         Hook::Ready => {
            let unread = unread_in(&payload.json());
            with(|state| state.unread = unread);
            notify::forget();
            notify::signed_in(&payload.json());
            // The settings may have changed on another device meanwhile.
            defer(Hook::Ready.into(), 0);
         },
         Hook::ChannelCreated => with(|state| state.learn(&payload.json())),
         Hook::Settings => notify::settings_changed(&payload.json()),
         Hook::Server => notify::server_changed(&payload.json()),
         Hook::ThreadCreated => notify::thread_created(&payload.json()),
         Hook::ThreadChanged => notify::thread_changed(&payload.json()),
         Hook::ThreadsListed => notify::threads_listed(&payload.json()),
         Hook::ThreadMembers => notify::thread_members(&payload.json()),
         Hook::ThreadGone => notify::thread_gone(&payload.json()),
         _ => {},
      }
   }

   async fn discord_response(tag: Hook, request: Request, status: u16, _body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      if tag == Hook::AckBulk {
         read_as_cached().await;
      } else if let Some((channel, message)) = acked(&request.path) {
         with(|state| state.read(channel, Some(message)));
      }
   }

   async fn account_switched(_user: u64) {
      // Read states are the account's own.
      with(|state| {
         state.unread.clear();
         state.quiet.clear();
      });
      notify::switched();
      learn_channels().await;
   }
}
