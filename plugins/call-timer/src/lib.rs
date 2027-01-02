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
      voice_states,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   json::{
      Kind,
      Value,
   },
   surfaces::call,
   ui::{
      Decorator,
      Glyph,
      GlyphArt,
      Panel,
      Piece,
      Rendered,
      UiError,
      UserPanel,
      VoiceStatus,
      add_user_panel,
      add_voice_status,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   Surface,
};

const ICON: &str = concat!(
   r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 455 455"><path d=""#,
   "M332.229,90.04l14.238-27.159l-26.57-13.93L305.67,76.087c-19.618-8.465-40.875-13.849-63.17-",
   "15.523V30h48.269V0H164.231v30H212.5v30.563c-22.295,1.674-43.553,7.059-63.171,15.523L135.103",
   ",48.95l-26.57,13.93l14.239,27.16C67.055,124.958,30,186.897,30,257.5C30,366.576,118.424,455,",
   "227.5,455S425,366.576,425,257.5C425,186.896,387.944,124.958,332.229,90.04z M355,272.5H212.5",
   r#"V130h30v112.5H355V272.5z"/></svg>"#
);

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
   format:             Format,
   #[setting(
      key = "allCallTimers",
      title = "All Call Timers",
      description = "Add call timer to all users in a server voice channel",
      default = false
   )]
   all_call_timers:    bool,
   #[setting(
      key = "showWithoutHover",
      title = "Show Without Hover",
      description = "Always show the timer without needing to hover",
      default = false
   )]
   show_without_hover: bool,
   #[setting(
      key = "showRoleColor",
      title = "Show Role Color",
      description = "Show the user's role color (if this plugin in enabled)",
      default = false
   )]
   show_role_color:    bool,
   #[setting(
      key = "trackSelf",
      title = "Track Self",
      description = "Also track yourself",
      default = false
   )]
   track_self:         bool,
   #[setting(
      key = "showSeconds",
      title = "Show Seconds",
      description = "Show seconds in the timer",
      default = false
   )]
   show_seconds:       bool,
   #[setting(
      key = "showInHoverCard",
      title = "Show In Hover Card",
      description = "Show how long a user has been connected when hovering over them in a voice channel",
      default = true
   )]
   show_in_hover_card: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, sunbird_sdk::Tag)]
enum Hook {
   Voice,
   /// Someone's row under a voice channel.
   Row,
   /// The card over their row.
   Card,
   /// Redraws the times on screen as they pass.
   Tick,
}

/// Where the own call's time goes.
enum Own {
   Status(VoiceStatus),
   /// A card above the user panel, on hosts whose status takes no text.
   Card(UserPanel),
}

impl Own {
   fn update(&self, time: Option<&str>) {
      match self {
         Self::Status(status) => status.update(time),
         Self::Card(card) => {
            let panel = time.map(|time| {
               Panel {
                  image:    None,
                  title:    "In call".to_owned(),
                  subtitle: time.to_owned(),
                  progress: None,
                  buttons:  Vec::new(),
               }
            });
            card.update(panel.as_ref());
         },
      }
   }
}

/// Someone in voice, as long as the plugin has known.
#[derive(Clone, Copy)]
struct Joined {
   channel: u64,
   guild:   Option<u64>,
   since:   u64,
}

/// Discord can send the voice server before or after the joining state.
/// A much later server change cannot confirm an old mute.
const JOIN_MS: u64 = 10_000;

struct Call {
   /// None while in no call.
   channel: Option<u64>,
   since:   u64,
   /// Guild or private channel still waiting for join confirmation.
   waiting: Option<u64>,
}

#[derive(Default)]
struct State {
   hooks:      Vec<Subscription>,
   decorators: Vec<(Hook, Decorator)>,
   own:        Option<Own>,
   me:         Option<u64>,
   /// Each signed-in account's READY session. A voice state for another
   /// session is another device's call.
   sessions:   HashMap<u64, String>,
   /// The last known call per logged-in account.
   calls:      HashMap<u64, Call>,
   /// Servers that arrived first, keyed by guild or private channel.
   servers:    HashMap<u64, u64>,
   /// Generation of the running tick loop, incremented when the shown call
   /// changes.
   tick:       u64,

   joined:    HashMap<u64, Joined>,
   /// Discord's own word on when someone connected, in milliseconds.
   connected: HashMap<u64, (u64, u64)>,
   /// Where everyone was before the event at hand.
   seen:      HashMap<u64, u64>,
   /// Whether the first list of everyone in voice was taken in. The ones
   /// after it come from opening a server, not from people joining.
   listed:    bool,
   /// The times on screen as they were last drawn.
   drawn:     HashMap<(Hook, u64), String>,
   ticking:   bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// Equicord's `formatDurationMs`: without `seconds` the hours and minutes
/// always show.
fn format(ms: u64, style: Format, with_seconds: bool) -> String {
   let human = style == Format::Human;
   let seconds = ms / 1000;
   let (days, hours) = (seconds / 86_400, seconds / 3600 % 24);
   let (minutes, seconds) = (seconds / 60 % 60, seconds % 60);
   let unit = |count: u64, name: &str| {
      if human {
         format!("{count}{name}")
      } else {
         format!("{count:02}")
      }
   };
   let mut parts = Vec::new();
   if days > 0 {
      parts.push(if human {
         format!("{days}d")
      } else {
         days.to_string()
      });
   }
   if hours > 0 || !parts.is_empty() || !with_seconds {
      parts.push(unit(hours, "h"));
   }
   if minutes > 0 || !parts.is_empty() || !human {
      parts.push(unit(minutes, "m"));
   }
   if with_seconds {
      parts.push(unit(seconds, "s"));
   }
   parts.join(if human { " " } else { ":" })
}

/// Equicord's `formatDuration`, whose days always stand apart.
fn elapsed(ms: u64, style: Format) -> String {
   const DAY: u64 = 86_400_000;
   let days = ms / DAY;
   if days == 0 {
      return format(ms, style, true);
   }
   // A day more keeps its empty hours and minutes in.
   let rest = format(ms % DAY + DAY, style, true);
   let rest = rest.split_once([' ', ':']).map_or("", |(_, rest)| rest);
   format!("{days}d {rest}")
}

fn active_user(state: &State) -> Option<u64> {
   current_user().or(state.me)
}

/// What `hook` shows for `user` now.
fn text(state: &State, hook: Hook, user: u64, options: &Options) -> Option<String> {
   let passed = |since| now().saturating_sub(since);
   match hook {
      Hook::Row => {
         let joined = state.joined.get(&user)?;
         (options.track_self || Some(user) != active_user(state))
            .then(|| format(passed(joined.since), options.format, options.show_seconds))
      },
      Hook::Card => {
         let &(_, since) = state.connected.get(&user)?;
         Some(format!("In voice for {}", elapsed(passed(since), options.format)))
      },
      Hook::Voice | Hook::Tick => None,
   }
}

/// Puts the timers where the settings want them.
fn place(options: &Options) {
   let wanted = [
      (Hook::Row, Decoration::VoiceUser, options.all_call_timers),
      (Hook::Card, Decoration::VoiceCard, options.show_in_hover_card),
   ];
   // The ones there now go first, so none draws twice.
   drop(STATE.with_borrow_mut(|state| {
      state.drawn.clear();
      std::mem::take(&mut state.decorators)
   }));
   let decorators = wanted
      .into_iter()
      .filter(|&(.., on)| on)
      // Hosts and builds without the place refuse it.
      .filter_map(|(hook, at, _)| Some((hook, decorate(hook.into(), at.name(), 0).ok()?)))
      .collect();
   STATE.with_borrow_mut(|state| state.decorators = decorators);
}

/// Draws `hook` again for `user`, or for everyone.
fn redraw(state: &State, hook: Option<Hook>, user: Option<u64>) {
   for (at, decorator) in &state.decorators {
      if hook.is_none_or(|hook| hook == *at) {
         decorator.invalidate(user);
      }
   }
}

/// Takes in one person's move to `channel`, or out of voice.
fn moved(state: &mut State, user: u64, channel: Option<u64>, guild: Option<u64>) {
   let Some(channel) = channel else {
      // Leaving one server's call can be told after joining another's.
      if state.joined.get(&user).is_none_or(|joined| joined.guild == guild) {
         state.joined.remove(&user);
         state.connected.remove(&user);
         state.seen.remove(&user);
      }
      return;
   };
   if state.seen.insert(user, channel) != Some(channel) {
      state.joined.insert(user, Joined {
         channel,
         guild,
         since: now(),
      });
   }
}

/// Takes in a list of everyone in voice. The first counts as everyone joining
/// now, and one of `passive`, a server not open, tells who came and went there.
fn list(state: &mut State, passive: Option<u64>) {
   let everyone = voice_states(None);
   let seen = everyone
      .iter()
      .map(|one| (one.user, one.channel))
      .collect::<HashMap<_, _>>();
   state.joined.retain(|user, _| seen.contains_key(user));
   state
      .connected
      .retain(|user, (channel, _)| seen.get(user) == Some(channel));
   for one in &everyone {
      let takes = !state.listed || passive.is_some() && one.guild == passive;
      let known = state.joined.get(&one.user);
      if takes && known.is_none_or(|joined| joined.channel != one.channel) {
         state.joined.insert(one.user, Joined {
            channel: one.channel,
            guild:   one.guild,
            since:   now(),
         });
      }
   }
   state.listed |= !everyone.is_empty();
   state.seen = seen;
}

/// Takes in when the people of a list Discord sent connected.
fn connections(state: &mut State, json: &Value) {
   for server in json.get("guilds").map(|list| list.items()).unwrap_or_default() {
      connections(state, &server);
   }
   // Some batches are the list itself.
   let lists = ["voice_states", "updated_voice_states"]
      .into_iter()
      .filter_map(|key| json.get(key))
      .map(|list| list.items())
      .chain((json.kind() == Kind::Array).then(|| json.items()));
   for one in lists.flatten() {
      let id = |key: &str| one.get(key).and_then(|id| id.unsigned());
      if let (Some(user), Some(channel), Some(at)) =
         (id("user_id"), id("channel_id"), id("connected_at"))
      {
         state.connected.insert(user, (channel, at * 1000));
      }
   }
}

/// Takes in one person's voice state, and when they connected if it says so.
fn person(state: &mut State, json: &Value) {
   let id = |key: &str| json.get(key).and_then(|id| id.unsigned());
   let Some(user) = id("user_id") else {
      return;
   };
   let channel = id("channel_id");
   moved(state, user, channel, id("guild_id"));
   state.listed = true;
   if let Some(channel) = channel {
      if let Some(at) = id("connected_at") {
         state.connected.insert(user, (channel, at * 1000));
      } else if state
         .connected
         .get(&user)
         .is_some_and(|(at, _)| *at != channel)
      {
         state.connected.remove(&user);
      }
   }
   redraw(state, None, Some(user));
}

fn sync_display(state: &mut State) -> Option<(u64, u64)> {
   state.tick += 1;
   let started = active_user(state)
      .and_then(|me| state.calls.get(&me))
      .filter(|call| call.channel.is_some() && call.waiting.is_none())
      .map(|call| call.since);
   if let Some(since) = started {
      Some((state.tick, since))
   } else {
      if let Some(own) = &state.own {
         own.update(None);
      }
      None
   }
}

fn id(json: &Value, field: &str) -> Option<u64> {
   json.get(field)?.unsigned()
}

/// Updates one voice state entry and returns `(tick, since)` if the shown
/// timer should start or restart.
fn update_voice(state: &mut State, entry: &Value, guild: Option<u64>) -> Option<(u64, u64)> {
   let user = id(entry, "user_id")?;
   let front = active_user(state);
   if Some(user) != front && !state.sessions.contains_key(&user) {
      return None;
   }
   let channel = id(entry, "channel_id");
   let session = entry.get("session_id").and_then(|id| id.text());
   // You have one voice state, so a call another device took ends this one.
   let known = state.sessions.get(&user);
   let channel = if session.is_some()
      && known.is_some_and(|known| session.as_deref() != Some(known.as_str()))
   {
      None
   } else {
      channel
   };
   let before = state.calls.get(&user);
   if before.is_some_and(|call| call.channel == channel) {
      return None;
   }
   // The first state seen can be a mute in a call that already ran.
   let since = now();
   let waiting = guild.or(channel).filter(|place| {
      before.is_none()
         && channel.is_some()
         && state
            .servers
            .remove(place)
            .is_none_or(|at| since.abs_diff(at) >= JOIN_MS)
   });
   state.calls.insert(user, Call {
      channel,
      since,
      waiting,
   });
   if Some(user) != front {
      return None;
   }
   sync_display(state)
}

fn joined(state: &mut State, place: u64) -> Option<(u64, u64)> {
   let at = now();
   if let Some(call) = state
      .calls
      .values_mut()
      .find(|call| call.waiting == Some(place) && at.abs_diff(call.since) < JOIN_MS)
   {
      call.waiting = None;
      return sync_display(state);
   }
   state.servers.retain(|_, time| at.abs_diff(*time) < JOIN_MS);
   state.servers.insert(place, at);
   None
}

async fn run_timer(tick: u64, since: u64) {
   while STATE.with_borrow(|state| {
      let live = state.tick == tick;
      if live && let Some(own) = &state.own {
         let time = format(now().saturating_sub(since), Options::load().format, true);
         own.update(Some(&time));
      }
      live
   }) {
      let wait = 1000 - now().saturating_sub(since) % 1000;
      sleep(u32::try_from(wait).unwrap_or(1000)).await;
   }
}

struct CallTimer;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Add call timers for all users in voice channels and in the connection status.",
   version: "0.5.1",
   min_sunbird: "2027.01.02.0130",
   author: "pieter0101",
   settings: Options,
   tags: Hook,
)]
impl Plugin for CallTimer {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let own = match add_voice_status() {
         Ok(status) => Own::Status(status),
         Err(UiError::NotOnThisPlatform | UiError::NotFoundInThisBuild) => {
            Own::Card(add_user_panel(None)?)
         },
         Err(err) => return Err(err.into()),
      };
      let mut hooks = Vec::new();
      for event in [Event::Ready, Event::VoiceStateUpdate] {
         hooks.push(subscribe(Hook::Voice.into(), event.name(), all)?);
      }
      // Some builds lack the rest.
      for event in [
         Event::ReadySupplemental,
         Event::GuildCreate,
         Event::GuildDelete,
         Event::VoiceStateUpdateBatch,
         Event::VoiceServerUpdate,
         Event::PassiveUpdateV2,
         Event::CallDelete,
      ] {
         hooks.extend(subscribe(Hook::Voice.into(), event.name(), all));
      }
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.own = Some(own);
         state.me = current_user();
         list(state, None);
      });
      place(&Options::load());
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      place(&options);
   }

   async fn account_switched(user: u64) {
      let next = STATE.with_borrow_mut(|state| {
         state.me = Some(user);
         list(state, None);
         redraw(state, None, None);
         sync_display(state)
      });
      if let Some((tick, since)) = next {
         run_timer(tick, since).await;
      }
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      let options = Options::load();
      let (text, start) = STATE.with_borrow_mut(|state| {
         let text = text(state, tag, id, &options)?;
         state.drawn.insert((tag, id), text.clone());
         let start = !std::mem::replace(&mut state.ticking, true);
         Some((text, start))
      })?;
      if start {
         defer(Hook::Tick.into(), 0);
      }
      let icon = tag == Hook::Row && !options.show_without_hover;
      let role = tag == Hook::Row && !icon && options.show_role_color;
      if icon || role {
         let detail = Detail {
            pieces: &[PieceDetail {
               tooltip: icon.then_some(&*text),
               color: role.then_some("role"),
               ..PieceDetail::default()
            }],
            ..Detail::default()
         };
         let _ = call(
            Surface::Decorations.name(),
            DecorationsOp::Detail.name(),
            &detail.json(),
         );
      }
      Some(Rendered {
         pieces: vec![Piece {
            text:  if icon { String::new() } else { text },
            color: None,
            icons: if icon {
               vec![Glyph {
                  art:   GlyphArt::Svg(ICON.to_owned()),
                  color: None,
                  uri:   None,
               }]
            } else {
               Vec::new()
            },
         }],
         tint:   None,
      })
   }

   /// Redraws each time on screen once it reads differently. What went off
   /// screen is not drawn again, so the loop ends with the last of them.
   async fn deferred(_tag: Hook, _id: u64) {
      /// Looks that found nothing drawn. The draws one asks for may only come
      /// after the next.
      const IDLE: u32 = 3;
      let mut idle = 0;
      loop {
         sleep(1000 - u32::try_from(now() % 1000).unwrap_or(0)).await;
         let options = Options::load();
         let on = STATE.with_borrow_mut(|state| {
            let stale = state
               .drawn
               .iter()
               .filter(|((hook, user), was)| {
                  text(state, *hook, *user, &options).as_ref() != Some(*was)
               })
               .map(|(at, _)| *at)
               .collect::<Vec<_>>();
            for at in stale {
               state.drawn.remove(&at);
               redraw(state, Some(at.0), Some(at.1));
            }
            idle = if state.drawn.is_empty() { idle + 1 } else { 0 };
            state.ticking = idle < IDLE;
            state.ticking
         });
         if !on {
            return;
         }
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let json = payload.json();
      let event = payload.event();
      if event == Event::Ready.name() {
         let me = json
            .get("user")
            .and_then(|user| user.get("id"))
            .and_then(|id| id.unsigned());
         let session = json.get("session_id").and_then(|id| id.text());
         STATE.with_borrow_mut(|state| {
            if let Some(me) = me {
               if state.me.is_none() {
                  state.me = Some(me);
               }
               if let Some(session) = session {
                  state.sessions.insert(me, session);
               }
            }
            // Reconnecting ends no call. What did end is in the list after it.
            if !state.listed {
               list(state, None);
               redraw(state, None, None);
            }
         });
         return;
      }

      let one = event == Event::VoiceStateUpdate.name();
      let batch = event == Event::VoiceStateUpdateBatch.name();
      let next = STATE.with_borrow_mut(|state| {
         let guild = id(&json, "guild_id");
         if event == Event::VoiceServerUpdate.name() {
            return joined(state, guild.or_else(|| id(&json, "channel_id"))?);
         }
         if one {
            person(state, &json);
            return update_voice(state, &json, guild);
         }
         let passive = guild.filter(|_| event == Event::PassiveUpdateV2.name());
         list(state, passive);
         connections(state, &json);
         redraw(state, None, None);
         if !batch {
            return None;
         }
         let states = json.get("voice_states").map_or_else(
            || {
               // Some batches are the list itself.
               if json.kind() == Kind::Array {
                  json.items()
               } else {
                  Vec::new()
               }
            },
            |states| states.items(),
         );
         let mut next = None;
         for entry in states {
            if let Some(found) = update_voice(state, &entry, id(&entry, "guild_id").or(guild)) {
               next = Some(found);
            }
         }
         next
      });
      if let Some((tick, since)) = next {
         run_timer(tick, since).await;
      }
   }
}
