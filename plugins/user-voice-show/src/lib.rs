//! Port of Vencord's UserVoiceShow by Nuckyz, LordElias and omaw.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/userVoiceShow

mod icons;
mod rooms;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use icons::Look;
use rooms::{
   Room,
   items,
   unsigned,
};
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
      voice_states,
   },
   host::{
      current_user,
      defer,
      sleep,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   ui::{
      Decorator,
      Glyph,
      GlyphArt,
      Piece,
      Place,
      Rendered,
      decorate,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsKind,
   DecorationsOp,
   Detail,
   Event,
   NoticesOp,
   PieceDetail,
   Pin,
   PinLayer,
   ProfileKind,
   ProfileOp,
   Surface,
   ToastKind,
   json_text,
   pin_ids,
   toast_args,
};

const HEADING: &str = "In Voice Chat";
const NO_ENTRY: &str = "You cannot join the user's Voice Channel";
const MUTED: u32 = 0xFF94_9BA4;
/// The boxes Discord draws icons in, in members' rows and message headers.
const MEMBER_BOX: f32 = 17.0;
const HEADER_BOX: f32 = 22.0;
/// How many people a tooltip names.
const NAMED: usize = 13;
/// A second click this soon after the first makes a double click.
const DOUBLE_CLICK_MS: u32 = 250;
/// Discord writes a change to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;
const DRAWN_MAX: usize = 8_192;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showInUserProfileModal",
      title = "Show In User Profile Modal",
      description = "Show a user's Voice Channel indicator in their profile next to the name",
      default = true
   )]
   profile:     bool,
   #[setting(
      key = "showInMemberList",
      title = "Show In Member List",
      description = "Show a user's Voice Channel indicator in the member and DMs list",
      default = true
   )]
   member_list: bool,
   #[setting(
      key = "showInMessages",
      title = "Show In Messages",
      description = "Show a user's Voice Channel indicator in messages",
      default = true
   )]
   messages:    bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Ready,
   Voice,
   Supplemental,
   Passive,
   GuildLeave,
   CallDelete,
   Channel,
   Roles,
   Member,
   Related,
   Unrelated,
   MemberList,
   Messages,
   Profile,
   Friend,
   /// Deferred: reads what isn't known of a channel.
   Learn,
   /// Deferred: reads a channel, or a server's channels, again once the cache
   /// has the change.
   Forget,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Call {
   guild:   Option<u64>,
   channel: u64,
   muted:   bool,
   deaf:    bool,
}

/// The indicator of one person.
#[derive(Clone, PartialEq, Eq)]
struct Shown {
   look:    Look,
   tooltip: String,
}

#[derive(Default)]
struct State {
   calls:    HashMap<u64, Call>,
   /// The channels read so far, `None` for those the cache lacks.
   rooms:    HashMap<u64, Option<Room>>,
   names:    HashMap<u64, String>,
   /// Channels about to be read.
   asked:    HashSet<u64>,
   /// People whose icon or tooltip may have changed, and the channels where
   /// everyone's may have.
   moved:    HashSet<u64>,
   touched:  HashSet<u64>,
   drawn:    HashSet<u64>,
   profiled: HashSet<u64>,
   members:  Option<Decorator>,
   headers:  Option<Decorator>,
   profile:  Vec<Listener>,
   tooltips: bool,
   /// Whom the friends page lists.
   related:  HashSet<u64>,
   /// The buttons on the friends page, by whose row they are on.
   pins:     HashMap<u64, (Shown, Listener)>,
   /// The channel of a click that may become a double click, and its number.
   clicked:  Option<(u64, u64)>,
   clicks:   u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
}

impl State {
   fn track(&mut self, user: u64, call: Option<Call>) {
      let before = match call {
         Some(call) => self.calls.insert(user, call),
         None => self.calls.remove(&user),
      };
      if before != call {
         self.moved.insert(user);
         let channel = |call: Option<Call>| call.map(|call| call.channel);
         if channel(before) != channel(call) {
            self
               .touched
               .extend([before, call].into_iter().filter_map(channel));
         }
      }
   }

   fn end(&mut self, ended: impl Fn(&Call) -> bool) {
      let gone = self
         .calls
         .iter()
         .filter(|(_, call)| ended(call))
         .map(|(&user, _)| user)
         .collect::<Vec<_>>();
      for user in gone {
         self.track(user, None);
      }
   }

   /// Reads voice states wherever a payload carries them: a bare state, a
   /// `voice_states` list, a list of either, or a `guilds` list of those.
   fn read(&mut self, json: &Value, guild: Option<u64>) {
      match json.kind() {
         Kind::Array => {
            for item in json.items() {
               self.read(&item, guild);
            }
         },
         Kind::Object => {
            let guild = unsigned(json, "guild_id")
               .or_else(|| unsigned(json, "id"))
               .or(guild);
            if let Some(user) = unsigned(json, "user_id") {
               let call = call_of(json, guild);
               // Leaving one server's call can come after joining another's.
               let elsewhere = call.is_none()
                  && self
                     .calls
                     .get(&user)
                     .is_some_and(|call| call.guild != guild);
               if !elsewhere {
                  self.track(user, call);
               }
            }
            for states in items(json, "voice_states") {
               self.read(&states, guild);
            }
            for guild in items(json, "guilds") {
               self.read(&guild, None);
            }
         },
         _ => {},
      }
   }

   /// Has `channel` read soon.
   fn ask(&mut self, channel: u64) {
      if self.asked.insert(channel) {
         defer(Hook::Learn.into(), channel);
      }
   }

   /// What to show of `user`, `None` while they are in no channel the account
   /// can see, or while it isn't read yet.
   fn shown(&mut self, user: u64) -> Option<Shown> {
      let call = *self.calls.get(&user)?;
      let Some(room) = self.rooms.get(&call.channel) else {
         self.ask(call.channel);
         return None;
      };
      let room = room.as_ref().filter(|room| room.visible)?;
      let look = if !room.joinable {
         Look::Locked
      } else if call.deaf {
         Look::Deaf
      } else if call.muted {
         Look::Muted
      } else {
         Look::Speaker
      };
      let mut lines = vec![HEADING.to_owned()];
      if !room.name.is_empty() {
         lines.push(room.name.clone());
      }
      let people = voice_states(Some(call.channel));
      let mut names = Vec::new();
      let mut missing = false;
      for person in people.iter().take(NAMED) {
         match self.names.get(&person.user) {
            Some(name) if !name.is_empty() => names.push(name.clone()),
            Some(_) => {},
            None => missing = true,
         }
      }
      if missing {
         self.ask(call.channel);
      }
      if !names.is_empty() {
         let more = people.len().saturating_sub(NAMED);
         let more = if more > 0 {
            format!(" +{more}")
         } else {
            String::new()
         };
         lines.push(format!("{}{more}", names.join(", ")));
      }
      Some(Shown {
         look,
         tooltip: lines.join("\n"),
      })
   }

   fn remember_drawn(&mut self, user: u64) {
      if self.drawn.len() < DRAWN_MAX {
         self.drawn.insert(user);
      }
   }

   /// Whether `user` may be on screen, anyone once too many were to remember.
   fn may_show(&self, user: u64) -> bool {
      self.drawn.len() >= DRAWN_MAX || self.drawn.contains(&user)
   }

   fn redraw_all(&self) {
      for decorator in [&self.members, &self.headers].into_iter().flatten() {
         decorator.invalidate(None);
      }
   }

   fn sync(&mut self, options: &Options) {
      let decorator = |old: Option<Decorator>, on: bool, hook: Hook, place: Decoration| {
         if !on {
            return None;
         }
         old.or_else(|| {
            decorate(hook.into(), place.name(), 0)
               .inspect_err(|err| {
                  write(
                     Level::Warn,
                     &format!("{} icons are off: {}", place.name(), err.name()),
                  );
               })
               .ok()
         })
      };
      self.members = decorator(
         self.members.take(),
         options.member_list,
         Hook::MemberList,
         Decoration::MemberName,
      );
      self.headers = decorator(
         self.headers.take(),
         options.messages,
         Hook::Messages,
         Decoration::AuthorName,
      );
      if let Some(headers) = &self.headers
         && let Err(err) = headers.set_pressable(true)
      {
         write(
            Level::Debug,
            &format!("icons in messages take no clicks: {}", err.name()),
         );
      }
      if !options.profile {
         self.profile.clear();
      } else if self.profile.is_empty() {
         self.profile = listen_profiles();
      }
   }

   /// Puts the buttons on the rows of the friends page.
   fn pin(&mut self, on: bool) {
      let wanted = if on {
         self
            .related
            .iter()
            .filter(|user| self.calls.contains_key(user))
            .copied()
            .collect::<Vec<_>>()
      } else {
         Vec::new()
      };
      let shown = wanted
         .into_iter()
         .filter_map(|user| Some((user, self.shown(user)?)))
         .collect::<HashMap<_, _>>();
      self
         .pins
         .retain(|user, (pinned, _)| shown.get(user) == Some(pinned));
      for (user, shown) in shown {
         if !self.pins.contains_key(&user)
            && let Some(listener) = pin_on(user, &shown)
         {
            self.pins.insert(user, (shown, listener));
         }
      }
   }
}

fn pin_on(user: u64, shown: &Shown) -> Option<Listener> {
   let svg = shown.look.svg(16.0);
   let pin = Pin {
      on: "friend",
      under: Some("friends-list"),
      ids: &[user],
      size: Some(20.0),
      padding: [8.0, 8.0],
      radius: 18.0,
      icon: &[PinLayer {
         svg:   &svg,
         color: None,
      }],
      color: Some("interactive-icon-default"),
      background: Some("background-mod-subtle"),
      tooltip: Some(&shown.tooltip),
      press: true,
      ..Pin::default()
   };
   listen(
      Hook::Friend.into(),
      Surface::Decorations.name(),
      DecorationsKind::Pin.name(),
      &pin.json(),
   )
   .ok()
}

/// Buttons under the name where the build draws them, which can be clicked,
/// else plain icons beside it.
fn listen_profiles() -> Vec<Listener> {
   let area = Surface::Profile.name();
   let under_name = call(area, ProfileOp::Places.name(), "null")
      .ok()
      .and_then(|places| Value::parse(&places))
      .is_some_and(|places| {
         places
            .items()
            .iter()
            .any(|place| place.text().as_deref() == Some("name"))
      });
   let kinds = if under_name {
      &[ProfileKind::Buttons, ProfileKind::Pressed][..]
   } else {
      &[ProfileKind::NicknameIcons][..]
   };
   kinds
      .iter()
      .filter_map(|kind| {
         listen(Hook::Profile.into(), area, kind.name(), "null")
            .inspect_err(|err| {
               write(
                  Level::Warn,
                  &format!("profile {}: {}", kind.name(), err.name()),
               );
            })
            .ok()
      })
      .collect()
}

/// The channel a voice state is in, none once it left.
fn call_of(state: &Value, guild: Option<u64>) -> Option<Call> {
   let flag = |key: &str| state.get(key).and_then(|flag| flag.boolean()) == Some(true);
   Some(Call {
      guild,
      channel: unsigned(state, "channel_id")?,
      muted: flag("self_mute") || flag("mute"),
      deaf: flag("self_deaf") || flag("deaf"),
   })
}

/// Draws again what changed since the last time.
fn flush() {
   let options = Options::load();
   let refreshed = STATE.with_borrow_mut(|state| {
      let touched = std::mem::take(&mut state.touched);
      let mut moved = std::mem::take(&mut state.moved);
      moved.extend(
         state
            .calls
            .iter()
            .filter(|(_, call)| touched.contains(&call.channel))
            .map(|(&user, _)| user),
      );
      for user in moved.iter().filter(|&&user| state.may_show(user)) {
         for decorator in [&state.members, &state.headers].into_iter().flatten() {
            decorator.invalidate(Some(*user));
         }
      }
      state.pin(options.member_list);
      moved.retain(|user| state.profiled.remove(user));
      moved
   });
   for user in refreshed {
      let _ = call(
         Surface::Profile.name(),
         ProfileOp::Refresh.name(),
         &format!(r#"{{"user":"{user}"}}"#),
      );
   }
}

async fn learn(channel: u64) {
   let account = current_user();
   if !STATE.with_borrow(|state| state.rooms.contains_key(&channel)) {
      let mut room = rooms::read(channel).await;
      if room.is_none() {
         sleep(CACHE_LAG_MS).await;
         room = rooms::read(channel).await;
      }
      // What another account may see says nothing of this one, which asks
      // again.
      if current_user() == account {
         STATE.with_borrow_mut(|state| state.rooms.insert(channel, room));
      }
   }
   let missing = STATE.with_borrow(|state| {
      voice_states(Some(channel))
         .iter()
         .take(NAMED)
         .map(|person| person.user)
         .filter(|user| !state.names.contains_key(user))
         .collect::<Vec<_>>()
   });
   // Names are the same for every account.
   let names = rooms::names(&missing).await;
   STATE.with_borrow_mut(|state| {
      state.names.extend(names);
      state.asked.remove(&channel);
      state.touched.insert(channel);
   });
   flush();
}

async fn learn_related() {
   let account = current_user();
   let related = rooms::relationships().await;
   if current_user() != account {
      return;
   }
   STATE.with_borrow_mut(|state| state.related = related.into_iter().collect());
   flush();
}

/// A click on the icon of someone in `channel` opens it, a moment later so a
/// double click can stand for something else.
async fn click(channel: u64) {
   let (double, number) = STATE.with_borrow_mut(|state| {
      let double = state
         .clicked
         .take()
         .is_some_and(|(last, _)| last == channel);
      state.clicks += 1;
      if !double {
         state.clicked = Some((channel, state.clicks));
      }
      (double, state.clicks)
   });
   let room = STATE.with_borrow(|state| state.rooms.get(&channel).cloned().flatten());
   let Some(room) = room else {
      return;
   };
   if double {
      if !room.joinable {
         let args = toast_args(NO_ENTRY, ToastKind::Critical);
         if call(Surface::Notices.name(), NoticesOp::Toast.name(), &args).is_err() {
            toast(NO_ENTRY);
         }
         return;
      }
   } else {
      sleep(DOUBLE_CLICK_MS).await;
      let still = STATE.with_borrow_mut(|state| {
         state
            .clicked
            .take_if(|clicked| *clicked == (channel, number))
            .is_some()
      });
      if !still {
         return;
      }
   }
   let server = room
      .guild
      .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   if let Err(err) = open_url(&format!("discord://-/channels/{server}/{channel}")) {
      write(Level::Warn, &format!("opening a channel: {}", err.name()));
   }
}

fn unavailable(json: &Value) -> bool {
   json.get("unavailable").and_then(|flag| flag.boolean()) == Some(true)
}

/// Voice changes in servers that are not open, as deltas.
fn passive(state: &mut State, json: &Value) -> Option<()> {
   let guild = unsigned(json, "guild_id")?;
   for voice in items(json, "updated_voice_states") {
      state.read(&voice, Some(guild));
   }
   for user in items(json, "removed_voice_states") {
      if let Some(user) = user.unsigned()
         && state
            .calls
            .get(&user)
            .is_some_and(|call| call.guild == Some(guild))
      {
         state.track(user, None);
      }
   }
   Some(())
}

/// Where everyone is already, without who is muted.
fn seed() {
   STATE.with_borrow_mut(|state| {
      for voice in voice_states(None) {
         state.track(
            voice.user,
            Some(Call {
               guild:   voice.guild,
               channel: voice.channel,
               muted:   false,
               deaf:    false,
            }),
         );
      }
   });
}

struct UserVoiceShow;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Shows an indicator when a user is in a Voice Channel",
   version: "1.0.1",
   author: "Nuckyz, LordElias, omaw",
   min_sunbird: "2026.12.25.1200",
   tags: Hook,
   settings: Options,
)]
impl Plugin for UserVoiceShow {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![subscribe(
         Hook::Voice.into(),
         Event::VoiceStateUpdate.name(),
         all,
      )?];
      for (hook, event) in [
         (Hook::Ready, Event::Ready.name()),
         (Hook::Supplemental, Event::ReadySupplemental.name()),
         (Hook::Voice, Event::GuildCreate.name()),
         (Hook::Voice, Event::VoiceStateUpdateBatch.name()),
         (Hook::Voice, Event::CallCreate.name()),
         (Hook::Passive, Event::PassiveUpdateV2.name()),
         (Hook::GuildLeave, Event::GuildDelete.name()),
         (Hook::CallDelete, Event::CallDelete.name()),
         (Hook::Channel, Event::ChannelUpdate.name()),
         (Hook::Roles, "GUILD_ROLE_UPDATE"),
         (Hook::Roles, "GUILD_ROLE_DELETE"),
         (Hook::Member, Event::GuildMemberUpdate.name()),
         (Hook::Related, Event::RelationshipAdd.name()),
         (Hook::Unrelated, Event::RelationshipRemove.name()),
      ] {
         match subscribe(hook.into(), event, all) {
            Ok(subscription) => hooks.push(subscription),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      HOOKS.set(hooks);
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      seed();
      STATE.with_borrow_mut(|state| {
         state.tooltips = parts.has(DecorationPart::Tooltip);
         state.sync(&Options::load());
      });
      learn_related().await;
      Ok(())
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Learn => learn(id).await,
         Hook::Ready => {
            sleep(CACHE_LAG_MS).await;
            learn_related().await;
         },
         Hook::Forget => {
            sleep(CACHE_LAG_MS).await;
            STATE.with_borrow_mut(|state| {
               let gone = state
                  .rooms
                  .iter()
                  .filter(|(channel, room)| {
                     **channel == id || room.as_ref().is_some_and(|room| room.guild == Some(id))
                  })
                  .map(|(&channel, _)| channel)
                  .collect::<Vec<_>>();
               for channel in &gone {
                  state.rooms.remove(channel);
               }
               state.touched.extend(gone);
            });
            flush();
         },
         _ => {},
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      match tag {
         Hook::Ready => return defer(Hook::Ready.into(), 0),
         Hook::Channel => {
            if let Some(id) = unsigned(&json, "id")
               && STATE.with_borrow(|state| state.rooms.contains_key(&id))
            {
               defer(Hook::Forget.into(), id);
            }
            return;
         },
         Hook::Member
            if json.get("user").and_then(|user| unsigned(&user, "id")) != current_user() =>
         {
            return;
         },
         Hook::Member | Hook::Roles => {
            if let Some(guild) = unsigned(&json, "guild_id") {
               defer(Hook::Forget.into(), guild);
            }
            return;
         },
         _ => {},
      }
      STATE.with_borrow_mut(|state| {
         match tag {
            Hook::Voice => state.read(&json, None),
            Hook::Supplemental => {
               // Every server's calls as of login, so it replaces what a
               // reconnect missed.
               state.end(|call| call.guild.is_some());
               state.read(&json, None);
            },
            Hook::Passive => {
               passive(state, &json);
            },
            // An outage marks a guild or call unavailable while it goes on.
            Hook::GuildLeave if !unavailable(&json) => {
               if let Some(guild) = unsigned(&json, "id") {
                  state.end(|call| call.guild == Some(guild));
               }
            },
            Hook::CallDelete if !unavailable(&json) => {
               if let Some(channel) = unsigned(&json, "channel_id") {
                  state.end(|call| call.channel == channel);
               }
            },
            Hook::Related => state.related.extend(unsigned(&json, "id")),
            Hook::Unrelated => {
               if let Some(user) = unsigned(&json, "id") {
                  state.related.remove(&user);
               }
            },
            _ => {},
         }
      });
      flush();
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| {
         state.rooms.clear();
         state.related.clear();
         state.redraw_all();
      });
      learn_related().await;
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      let (shown, tooltips) = STATE.with_borrow_mut(|state| {
         state.remember_drawn(id);
         Some((state.shown(id)?, state.tooltips))
      })?;
      let piece = PieceDetail {
         tooltip: tooltips.then_some(&*shown.tooltip),
         color: Some("interactive-icon-default"),
         ..PieceDetail::default()
      };
      let detail = Detail {
         pieces: &[piece],
         ..Detail::default()
      };
      let themed = call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      )
      .is_ok();
      let side = if tag == Hook::Messages {
         HEADER_BOX
      } else {
         MEMBER_BOX
      };
      Some(Rendered {
         pieces: vec![Piece {
            text:  String::new(),
            // Only hosts that take no theme color need one.
            color: (!themed).then_some(MUTED),
            icons: vec![Glyph {
               art:   GlyphArt::Svg(shown.look.svg(side)),
               color: (tag == Hook::Messages && !themed).then_some(MUTED),
               uri:   None,
            }],
         }],
         tint:   None,
      })
   }

   fn surface_filter(tag: Hook, _area: String, kind: String, payload: String) -> Option<String> {
      if tag != Hook::Profile {
         return None;
      }
      let user = unsigned(&Value::parse(&payload)?, "user")?;
      let shown = STATE.with_borrow_mut(|state| {
         state.profiled.insert(user);
         state.shown(user)
      })?;
      let (icon, tooltip) = (json_text(&shown.look.svg(16.0)), json_text(&shown.tooltip));
      Some(if kind == ProfileKind::Buttons.name() {
         format!(
            r#"[{{"id":"voice","label":"","icon":{icon},"place":"name","size":16,"gap":4,"tooltip":{tooltip}}}]"#
         )
      } else {
         format!(r#"[{{"icon":{icon},"tooltip":{tooltip}}}]"#)
      })
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      let users = match tag {
         Hook::Friend => pin_ids(&payload),
         Hook::Profile => {
            let Some(pressed) = Value::parse(&payload) else {
               return;
            };
            let field = |key: &str| pressed.get(key).and_then(|field| field.text());
            if field("what").as_deref() != Some("button")
               || field("id").as_deref() != Some("voice")
               || field("mouse").as_deref() == Some("right")
            {
               return;
            }
            unsigned(&pressed, "user").into_iter().collect()
         },
         _ => return,
      };
      let channel = STATE.with_borrow(|state| {
         let call = |user: &u64| {
            (tag == Hook::Profile || state.pins.contains_key(user))
               .then(|| state.calls.get(user))
               .flatten()
         };
         users.iter().find_map(call).map(|call| call.channel)
      });
      if let Some(channel) = channel {
         click(channel).await;
      }
   }

   async fn ui_event(tag: Hook, event: UiEvent, place: Place) {
      if tag != Hook::Messages || !matches!(event, UiEvent::Press) {
         return;
      }
      let channel = place
         .channel
         .and_then(|user| STATE.with_borrow(|state| Some(state.calls.get(&user)?.channel)));
      if let Some(channel) = channel {
         click(channel).await;
      }
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| state.sync(&options));
      flush();
      if key == OptionsKey::Profile {
         let _ = call(Surface::Profile.name(), ProfileOp::Refresh.name(), "null");
      }
   }
}
