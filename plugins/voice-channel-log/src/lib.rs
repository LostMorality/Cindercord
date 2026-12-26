//! Port of Equicord's VoiceChannelLog by Sqaaakoi, thororen, verticalsync,
//! Moxxie, fres and Amy.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/voiceChannelLog

mod icons;
mod log;
mod view;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::ui_handler::Event;
use log::{
   App,
   Log,
   Person,
   What,
   text,
   unsigned,
};
use sunbird::plugin::{
   discord::get,
   files::{
      FileError,
      save,
      save_as,
   },
   gateway::{
      Filter,
      OwnVoice,
      Payload,
      Subscription,
      own_voice_state,
      subscribe,
   },
   host::{
      current_user,
      defer,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Button,
      ButtonStyle,
      Choice,
      Component,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      UiError,
      add_menu_action,
      mount,
      open_url,
   },
};
use sunbird_sdk::{
   AudioOp,
   Event as Dispatch,
   ProfileOp,
   Slot,
   Surface,
};
use view::{
   Press,
   View,
};

/// `Relationship::type` of a blocked user.
const BLOCKED: u64 = 2;
const VOICE: u64 = 2;
const STAGE: u64 = 13;
/// Discord writes a change to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;
/// Ids in one query.
const MARKS: usize = 500;

const HEADER: u32 = 8;
const MENU: u32 = 9;
const READY: u32 = 10;
const VOICES: u32 = 11;
const BLOCKS: u32 = 12;
const CHANNELS: u32 = 13;
const SOUNDS: u32 = 14;
const ACTIVITIES: u32 = 15;
const CALLS: u32 = 16;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum FileType {
   #[choice(value = ".ogg", label = ".ogg")]
   Ogg,
   #[choice(value = ".mp3", label = ".mp3")]
   Mp3,
   #[choice(value = ".wav", label = ".wav")]
   Wav,
}

impl FileType {
   const fn extension(self) -> &'static str {
      match self {
         Self::Ogg => ".ogg",
         Self::Mp3 => ".mp3",
         Self::Wav => ".wav",
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "logJoinLeave",
      title = "Log Join Leave",
      description = "Log when users join, leave, or move between voice channels.",
      default = true
   )]
   join_leave:     bool,
   #[setting(
      key = "logSoundboard",
      title = "Log Soundboard",
      description = "Log when users play soundboard sounds.",
      default = true
   )]
   soundboard:     bool,
   #[setting(
      key = "logMuteDeafen",
      title = "Log Mute Deafen",
      description = "Log when users are server muted or deafened.",
      default = true
   )]
   mute_deafen:    bool,
   #[setting(
      key = "logVideo",
      title = "Log Video",
      description = "Log when users turn their camera on or off.",
      default = true
   )]
   video:          bool,
   #[setting(
      key = "logStream",
      title = "Log Stream",
      description = "Log when users start or stop screensharing.",
      default = true
   )]
   stream:         bool,
   #[setting(
      key = "logActivity",
      title = "Log Activity",
      description = "Log when users start embedded activities.",
      default = true
   )]
   activity:       bool,
   #[setting(
      key = "ignoreBlockedUsers",
      title = "Ignore Blocked Users",
      description = "Do not log blocked users.",
      default = false
   )]
   ignore_blocked: bool,
   #[setting(
      key = "soundboardFileType",
      title = "Soundboard File Type",
      description = "File format for downloading soundboard sounds.",
      default = FileType::Ogg
   )]
   file_type:      FileType,
   #[setting(
      key = "marks:soundboardVolume",
      title = "",
      description = "0,0.1,0.2,0.3,0.4,0.5,0.6,0.7,0.8,0.9,1"
   )]
   _volume_marks:  (),
   #[setting(
      key = "soundboardVolume",
      title = "Soundboard Volume",
      description = "Preview volume for soundboard sounds (0 to disable).",
      min = 0.0,
      max = 1.0,
      step = 0.1,
      default = 0.5
   )]
   volume:         f64,
}

#[derive(Default)]
struct State {
   log:    Log,
   view:   Option<View>,
   header: Option<Mounted>,
   /// The servers' voice and stage channels, whose menus get the row.
   voices: HashSet<u64>,
   apps:   HashMap<u64, App>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
}

async fn rows(query: String, args: Vec<String>) -> Vec<Vec<Cell>> {
   match sql(query, args).await {
      Ok(found) => found.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading the cache: {err}"));
         Vec::new()
      },
   }
}

fn number(cell: Option<&Cell>) -> Option<u64> {
   match cell? {
      Cell::Text(text) => text.parse().ok(),
      Cell::Integer(value) => u64::try_from(*value).ok(),
      _ => None,
   }
}

fn json(cell: Option<&Cell>) -> Option<Value> {
   match cell? {
      Cell::Text(text) => Value::parse(text),
      _ => None,
   }
}

fn ids(rows: &[Vec<Cell>]) -> impl Iterator<Item = u64> {
   rows.iter().filter_map(|row| number(row.first()))
}

/// Reads whom the account blocks.
async fn learn_blocked() {
   let found = rows(
      format!(
         "SELECT k FROM relationships WHERE json_extract(CAST(v AS TEXT), '$.type') = {BLOCKED}"
      ),
      Vec::new(),
   )
   .await;
   STATE.with_borrow_mut(|state| state.log.blocked = ids(&found).collect());
}

/// Reads which channels of servers are for voice.
async fn learn_voices() {
   let found = rows(
      format!(
         "SELECT substr(k, -20) FROM channels WHERE json_extract(CAST(v AS TEXT), '$.type') IN \
          ({VOICE}, {STAGE})"
      ),
      Vec::new(),
   )
   .await;
   STATE.with_borrow_mut(|state| state.voices.extend(ids(&found)));
}

fn own_channel() -> Option<Option<u64>> {
   match own_voice_state() {
      OwnVoice::Unknown => None,
      OwnVoice::Outside => Some(None),
      OwnVoice::Joined(state) => Some(state.this_client.then_some(state.channel)),
   }
}

/// Has the header button there only during a call.
fn sync_header() {
   STATE.with_borrow_mut(|state| {
      if state.log.own.is_none() {
         state.header = None;
         return;
      }
      if state.header.is_some() {
         return;
      }
      let button = Component::Button(Button {
         label:    "Voice Channel Logs".to_owned(),
         icon:     Some(Icon::Svg(icons::LOG.to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      });
      match Node::create(HEADER, &button).and_then(|node| mount(Slot::HeaderActions.name(), &node))
      {
         Ok(mounted) => state.header = Some(mounted),
         Err(err) => write(Level::Info, &format!("no header button: {}", err.name())),
      }
   });
}

/// Reads the people `channel`'s log is about who aren't known yet.
async fn meet(channel: u64, guild: Option<u64>) {
   let missing = STATE.with_borrow(|state| {
      state
         .log
         .of(channel)
         .iter()
         .map(|entry| entry.user)
         .filter(|user| !state.log.people.contains_key(user))
         .collect::<HashSet<_>>()
   });
   let missing = missing.into_iter().collect::<Vec<_>>();
   for part in missing.chunks(MARKS) {
      let marks = vec!["?"; part.len()].join(",");
      let users = rows(
         format!("SELECT k, CAST(v AS TEXT) FROM users WHERE k IN ({marks})"),
         part.iter().map(|user| format!("{user:020}")).collect(),
      )
      .await;
      let art = match guild {
         Some(guild) => {
            rows(
               format!(
                  "SELECT substr(k, 22), json_extract(CAST(v AS TEXT), '$.avatar') FROM members \
                   WHERE k IN ({marks})"
               ),
               part
                  .iter()
                  .map(|user| format!("{guild:020}:{user:020}"))
                  .collect(),
            )
            .await
         },
         None => Vec::new(),
      };
      STATE.with_borrow_mut(|state| {
         for row in &users {
            if let (Some(user), Some(about)) = (number(row.first()), json(row.get(1))) {
               state.log.people.insert(user, Person::read(&about));
            }
         }
         for row in &art {
            if let (Some(guild), Some(user), Some(Cell::Text(hash))) =
               (guild, number(row.first()), row.get(1))
            {
               state.log.server_art.insert((guild, user), hash.clone());
            }
         }
      });
   }
}

/// Shows what is new in the open dialog.
async fn redraw() {
   let Some((channel, guild)) = STATE.with_borrow(|state| {
      let view = state.view.as_ref()?;
      Some((view.channel, view.guild))
   }) else {
      return;
   };
   meet(channel, guild).await;
   STATE.with_borrow_mut(|state| {
      if let Some(view) = &mut state.view
         && let Err(err) = view.draw(&state.log)
      {
         write(Level::Warn, &format!("drawing the log: {}", err.name()));
      }
   });
}

async fn open(channel: u64) {
   let found = rows(
      "SELECT CAST(v AS TEXT) FROM channels WHERE k LIKE ? LIMIT 1".to_owned(),
      vec![format!("%{channel:020}")],
   )
   .await;
   let Some(about) = found.first().and_then(|row| json(row.first())) else {
      return;
   };
   let guild = unsigned(&about, "guild_id");
   let name = text(&about, "name").unwrap_or_default();
   meet(channel, guild).await;
   let old = STATE.with_borrow_mut(|state| state.view.take());
   drop(old);
   STATE.with_borrow_mut(|state| {
      match View::open(channel, guild, &name, &state.log) {
         Ok(view) => state.view = Some(view),
         Err(err) => write(Level::Warn, &format!("opening the log: {}", err.name())),
      }
   });
}

async fn app(id: u64) -> App {
   if let Some(known) = STATE.with_borrow(|state| state.apps.get(&id).cloned()) {
      return known;
   }
   let about = match get(format!("/applications/{id}/public")).await {
      Ok(response) if response.status == 200 => Value::parse(&response.body),
      _ => None,
   };
   let Some(about) = about else {
      return App {
         id,
         name: Some(log::UNKNOWN.to_owned()),
         icon: None,
      };
   };
   let app = App {
      id,
      name: Some(text(&about, "name").unwrap_or_else(|| log::UNKNOWN.to_owned())),
      icon: text(&about, "icon"),
   };
   STATE.with_borrow_mut(|state| state.apps.insert(id, app.clone()));
   app
}

fn play(sound: &str) {
   let volume = Options::load().volume * 100.0;
   if volume <= 0.0 {
      return;
   }
   let args = format!(
      r#"{{"url":"https://cdn.discordapp.com/soundboard-sounds/{sound}","volume":{volume}}}"#
   );
   if let Err(err) = call(Surface::Audio.name(), AudioOp::Play.name(), &args) {
      write(Level::Warn, &format!("playing a sound: {}", err.name()));
   }
}

async fn save_sound(sound: &str) -> Result<(), String> {
   let response = fetch(Request {
      method:  Method::Get,
      url:     format!("https://cdn.discordapp.com/soundboard-sounds/{sound}"),
      headers: Vec::new(),
      body:    None,
   })
   .await
   .map_err(String::from)?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   let name = format!("{sound}{}", Options::load().file_type.extension());
   match save_as(name.clone()).await {
      Ok(Some(file)) => {
         file
            .write(response.body)
            .await
            .map_err(|err| err.name().to_owned())
      },
      Ok(None) => Ok(()),
      Err(FileError::NotOnThisPlatform) => save(name, response.body).await.map(drop),
      Err(err) => Err(err.name().to_owned()),
   }
}

fn open_profile(user: u64, guild: Option<u64>) -> Result<(), UiError> {
   let args = guild.map_or_else(
      || format!(r#"{{"user":"{user}"}}"#),
      |guild| format!(r#"{{"user":"{user}","guild":"{guild}"}}"#),
   );
   call(Surface::Profile.name(), ProfileOp::Open.name(), &args).map(drop)
}

async fn press(press: Press, at: usize) {
   let Some((user, guild, what)) = STATE.with_borrow(|state| {
      let view = state.view.as_ref()?;
      let entry = state.log.of(view.channel).get(at)?;
      Some((entry.user, view.guild, entry.what.clone()))
   }) else {
      return;
   };
   match (press, what) {
      (Press::Profile, _) => {
         if let Err(err) = open_profile(user, guild) {
            write(Level::Warn, &format!("opening a profile: {}", err.name()));
         }
      },
      (Press::Play, What::Sound { id, .. }) => play(&id),
      (Press::Save, What::Sound { id, .. }) => {
         if let Err(err) = save_sound(&id).await {
            write(Level::Warn, &format!("saving a sound: {err}"));
         }
      },
      (Press::Activity, What::Activity(app) | What::ActivityStop(app)) => {
         close();
         let url = format!("discord://-/application-directory/{}", app.id);
         if let Err(err) = open_url(&url) {
            write(Level::Warn, &format!("opening an activity: {}", err.name()));
         }
      },
      _ => {},
   }
}

fn close() {
   let old = STATE.with_borrow_mut(|state| state.view.take());
   drop(old);
}

/// Takes in a voice state, of server `guild` where it names none itself.
fn heard_voice(options: &Options, state: &Value, guild: Option<u64>) {
   let Some(user) = unsigned(state, "user_id") else {
      return;
   };
   let me = current_user();
   STATE.with_borrow_mut(|all| {
      if me == Some(user) {
         if let Some(own) = own_channel() {
            all.log.pick(options, user, own);
         }
      } else {
         let guild = unsigned(state, "guild_id").or(guild);
         all.log.voice(options, user, guild, state);
      }
   });
}

/// Starts over with the account in front.
fn begin() {
   STATE.with_borrow_mut(|state| {
      state
         .log
         .begin(&Options::load(), current_user(), own_channel().flatten());
   });
   sync_header();
}

struct VoiceChannelLog;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_read, http, files, surfaces],
   description: "Logs voice channel activity including joins, leaves, soundboard, mute, camera, screenshare, and more.",
   version: "1.0.0",
   author: "Sqaaakoi, thororen, verticalsync, Moxxie, fres, Amy",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for VoiceChannelLog {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      for (tag, event) in [
         (READY, Dispatch::Ready.name()),
         (READY, Dispatch::ReadySupplemental.name()),
         (READY, Dispatch::GuildCreate.name()),
         (VOICES, Dispatch::VoiceStateUpdate.name()),
         (VOICES, Dispatch::VoiceStateUpdateBatch.name()),
         (BLOCKS, Dispatch::RelationshipAdd.name()),
         (BLOCKS, Dispatch::RelationshipUpdate.name()),
         (BLOCKS, Dispatch::RelationshipRemove.name()),
         (CHANNELS, Dispatch::ChannelCreate.name()),
         (CHANNELS, Dispatch::ChannelUpdate.name()),
         (CALLS, Dispatch::CallCreate.name()),
         (CALLS, "PASSIVE_UPDATE_V2"),
         (SOUNDS, "VOICE_CHANNEL_EFFECT_SEND"),
         (ACTIVITIES, "EMBEDDED_ACTIVITY_UPDATE_V2"),
      ] {
         match subscribe(tag, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      HOOKS.set(hooks);
      match add_menu_action(MENU, MenuTarget::Channel, &MenuAction {
         row:         Choice {
            label:  "View Voice Channel Logs".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      }) {
         Ok(action) => ACTION.set(Some(action)),
         Err(err) => write(Level::Warn, &format!("no menu row: {}", err.name())),
      }
      begin();
      learn_blocked().await;
      learn_voices().await;
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      sleep(CACHE_LAG_MS).await;
      learn_voices().await;
   }

   async fn account_switched(_user: u64) {
      begin();
      learn_blocked().await;
      learn_voices().await;
      redraw().await;
   }

   async fn gateway_event(tag: u32, payload: &Payload) {
      let event = payload.json();
      let options = Options::load();
      match tag {
         READY => {
            STATE.with_borrow_mut(|state| {
               state.log.seed(None);
               if let Some(people) = event.get("relationships") {
                  state.log.blocked = people
                     .items()
                     .iter()
                     .filter(|person| unsigned(person, "type") == Some(BLOCKED))
                     .filter_map(|person| unsigned(person, "id"))
                     .collect();
               }
            });
            defer(READY, 0);
            return;
         },
         VOICES => {
            // A batch is a list of states, or an object holding one.
            let list = event
               .get("voice_states")
               .map_or_else(|| event.items(), |states| states.items());
            if unsigned(&event, "user_id").is_some() {
               heard_voice(&options, &event, None);
            } else {
               let guild = unsigned(&event, "guild_id");
               for state in &list {
                  heard_voice(&options, state, guild);
               }
            }
            sync_header();
         },
         CALLS => {
            STATE.with_borrow_mut(|state| state.log.seed(None));
            return;
         },
         BLOCKS => {
            let Some(user) = unsigned(&event, "id") else {
               return;
            };
            let gone = payload.event() == Dispatch::RelationshipRemove.name();
            let kind = unsigned(&event, "type");
            STATE.with_borrow_mut(|state| {
               match kind {
                  Some(BLOCKED) if !gone => {
                     state.log.blocked.insert(user);
                  },
                  // An update can leave the kind out when it stays.
                  None if !gone => {},
                  _ => {
                     state.log.blocked.remove(&user);
                  },
               }
            });
            return;
         },
         CHANNELS => {
            if let (Some(id), Some(VOICE | STAGE)) =
               (unsigned(&event, "id"), unsigned(&event, "type"))
            {
               STATE.with_borrow_mut(|state| state.voices.insert(id));
            }
            return;
         },
         SOUNDS => STATE.with_borrow_mut(|state| state.log.sound(&options, &event)),
         ACTIVITIES => {
            let Some(id) = STATE.with_borrow_mut(|state| {
               let activity = state.log.activity(&options, &event)?;
               state.log.log_activity(&activity);
               Some(activity.app)
            }) else {
               return;
            };
            let app = app(id).await;
            STATE.with_borrow_mut(|state| state.log.name_activity(&app));
         },
         _ => {},
      }
      redraw().await;
   }

   fn menu_action_visible(_tag: u32, _target: MenuTarget, id: u64) -> bool {
      STATE.with_borrow(|state| state.voices.contains(&id))
   }

   async fn menu_action(_tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      open(id).await;
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (HEADER, Event::Press) => {
            if let Some(channel) = STATE.with_borrow(|state| state.log.own) {
               open(channel).await;
            }
         },
         (view::CLEAR, Event::Press) => {
            STATE.with_borrow_mut(|state| {
               if let Some(view) = &state.view {
                  state.log.clear(view.channel);
               }
            });
            redraw().await;
         },
         (view::ROOT, Event::Dismissed) => close(),
         (tag, Event::Press) => {
            if let Some((kind, at)) = Press::read(tag) {
               press(kind, at).await;
            }
         },
         _ => {},
      }
   }
}
