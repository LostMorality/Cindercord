use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use sunbird::plugin::{
   gateway::{
      Filter,
      OwnVoice,
      Payload,
      Subscription,
      own_voice_state,
      subscribe,
      voice_states,
   },
   host::{
      current_user,
      defer,
      now,
      running_on,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   surfaces::call,
   types::Platform,
   ui::{
      Decorator,
      Glyph,
      GlyphArt,
      Piece,
      Rendered,
      add_profile_section,
   },
};
use sunbird_sdk::{
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   ProfileCard,
   Surface,
};

const STORAGE_KEY: &str = "VoiceStats_totals";
const SAVE_INTERVAL_MS: u32 = 30_000;
const HEADING: &str = "Voice Time";
const MICROPHONE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#fff"><path d="M12 1a4 4 0 0 0-4 4v6a4 4 0 0 0 8 0V5a4 4 0 0 0-4-4Z"/><path d="M19 11a1 1 0 0 0-2 0 5 5 0 0 1-10 0 1 1 0 1 0-2 0 7 7 0 0 0 6 6.92V21a1 1 0 1 0 2 0v-3.08A7 7 0 0 0 19 11Z"/></svg>"##;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Heading,
   Time,
   Save,
   Tick,
}

#[derive(Default)]
struct State {
   picks_cards: bool,
   hooks:     Vec<Subscription>,
   sections:  Vec<Decorator>,
   /// Seconds with each user, up to the start of a session still going on.
   totals:    HashMap<u64, u64>,
   /// When each user in the call was last counted.
   sessions:  HashMap<u64, u64>,
   tracked:   Option<u64>,
   /// The call you were in on another device when the plugin started, which
   /// counts only once you join it again.
   elsewhere: Option<u64>,
   /// Grows with each call, which ends the save loop of the one before.
   call:      u64,
   /// Users in the call whose profile was drawn since the last tick.
   drawn:     HashSet<u64>,
   ticking:   bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

impl State {
   /// Whole seconds since `user` was last counted, which it then is now.
   fn count(&mut self, user: u64, now: u64) {
      if let Some(started) = self.sessions.get_mut(&user) {
         *self.totals.entry(user).or_default() += now.saturating_sub(*started) / 1000;
         *started = now;
      }
   }

   fn count_all(&mut self, now: u64) {
      for user in self.sessions.keys().copied().collect::<Vec<_>>() {
         self.count(user, now);
      }
   }

   fn seconds(&self, user: u64) -> u64 {
      let live = self
         .sessions
         .get(&user)
         .map_or(0, |started| now().saturating_sub(*started) / 1000);
      self.totals.get(&user).copied().unwrap_or(0) + live
   }

   fn save(&self) {
      let totals = self
         .totals
         .iter()
         .map(|(user, seconds)| format!("\"{user}\":{seconds}"))
         .collect::<Vec<_>>();
      if let Err(err) = storage::set(STORAGE_KEY, &format!("{{{}}}", totals.join(","))) {
         write(Level::Error, &format!("saving voice times: {err:?}"));
      }
   }

   fn stop(&mut self, now: u64) {
      if self.tracked.take().is_none() {
         return;
      }
      self.count_all(now);
      let left = self.sessions.drain().map(|(user, _)| user).collect::<Vec<_>>();
      self.save();
      self.redraw(left);
   }

   fn start(&mut self, channel: u64, me: u64, now: u64) {
      self.tracked = Some(channel);
      self.call += 1;
      let others = others(channel, me);
      self.sessions.extend(others.iter().map(|user| (*user, now)));
      self.redraw(others);
      defer(Hook::Save.into(), self.call);
   }

   /// Brings the sessions in line with who is in your call now.
   fn follow(&mut self, me: u64) {
      let now = now();
      let channel = match own_voice_state() {
         OwnVoice::Joined(state) if state.this_client || self.elsewhere != Some(state.channel) => {
            self.elsewhere = None;
            Some(state.channel)
         },
         OwnVoice::Joined(_) => None,
         OwnVoice::Outside | OwnVoice::Unknown => {
            self.elsewhere = None;
            None
         },
      };
      if channel != self.tracked {
         self.stop(now);
         if let Some(channel) = channel {
            self.start(channel, me, now);
         }
         return;
      }
      let Some(channel) = channel else {
         return;
      };
      let others = others(channel, me);
      let joined = others
         .iter()
         .copied()
         .filter(|user| !self.sessions.contains_key(user))
         .collect::<Vec<_>>();
      let left = self
         .sessions
         .keys()
         .copied()
         .filter(|user| !others.contains(user))
         .collect::<Vec<_>>();
      self.sessions.extend(joined.iter().map(|user| (*user, now)));
      for user in &left {
         self.count(*user, now);
         self.sessions.remove(user);
      }
      if !left.is_empty() {
         self.save();
      }
      self.redraw(joined.into_iter().chain(left));
   }

   fn redraw(&self, users: impl IntoIterator<Item = u64>) {
      // Every section of a profile draws again with any one of them.
      if let Some(section) = self.sections.first() {
         for user in users {
            section.invalidate(Some(user));
         }
      }
   }
}

fn others(channel: u64, me: u64) -> Vec<u64> {
   voice_states(Some(channel))
      .into_iter()
      .map(|state| state.user)
      .filter(|user| *user != me)
      .collect()
}

/// Hears of each event the host reads the voice states from.
fn follow_calls() -> Result<Vec<Subscription>, String> {
   let all = Filter {
      channel: None,
      guild:   None,
      author:  None,
   };
   let mut hooks = vec![subscribe(0, Event::VoiceStateUpdate.name(), all)?];
   // Some builds lack the rest.
   for event in [
      Event::Ready,
      Event::ReadySupplemental,
      Event::GuildCreate,
      Event::GuildDelete,
      Event::VoiceStateUpdateBatch,
      Event::PassiveUpdateV2,
      Event::CallCreate,
      Event::CallDelete,
   ] {
      match subscribe(0, event.name(), all) {
         Ok(hook) => hooks.push(hook),
         Err(err) => {
            write(
               Level::Warn,
               &format!("{} is not tracked: {err:?}", event.name()),
            );
         },
      }
   }
   Ok(hooks)
}

fn load() -> HashMap<u64, u64> {
   storage::get(STORAGE_KEY)
      .and_then(|saved| Value::parse(&saved))
      .map(|saved| saved.entries())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|(user, seconds)| Some((user.parse().ok()?, seconds.unsigned()?)))
      .collect()
}

fn format_duration(seconds: u64) -> String {
   let (h, m, s) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
   if h > 0 {
      format!("{h}h {m}m {s}s")
   } else if m > 0 {
      format!("{m}m {s}s")
   } else {
      format!("{s}s")
   }
}

/// Redraws the profiles of people in the call each second. A redraw that
/// reaches a profile puts its user back in `drawn`, so this ends with them.
async fn tick() {
   loop {
      sleep(1000).await;
      let going = STATE.with_borrow_mut(|state| {
         let drawn = std::mem::take(&mut state.drawn);
         state.ticking = !drawn.is_empty();
         state.redraw(drawn);
         state.ticking
      });
      if !going {
         return;
      }
   }
}

async fn save_while_in(call: u64) {
   loop {
      sleep(SAVE_INTERVAL_MS).await;
      let going = STATE.with_borrow_mut(|state| {
         let going = state.tracked.is_some() && state.call == call;
         if going {
            state.count_all(now());
            state.save();
         }
         going
      });
      if !going {
         return;
      }
   }
}

/// Whether a piece can keep to one kind of profile card here.
fn picks_cards() -> bool {
   call(
      Surface::Decorations.name(),
      DecorationsOp::Supports.name(),
      "null",
   )
   .map(DecorationParts::new)
   .unwrap_or_default()
   .has(DecorationPart::Cards)
}

/// The time beside its microphone, which the panel by a direct message goes
/// without.
fn time(seconds: u64) -> Vec<Piece> {
   let microphone = Glyph {
      art:   GlyphArt::Svg(MICROPHONE.to_owned()),
      color: None,
      uri:   None,
   };
   let piece = |text, icons| {
      Piece {
         text,
         color: None,
         icons,
      }
   };
   let text = format_duration(seconds);
   let detail = Detail {
      pieces: &[
         PieceDetail {
            cards: &[ProfileCard::Popout, ProfileCard::Modal],
            ..PieceDetail::default()
         },
         PieceDetail::default(),
      ],
      ..Detail::default()
   };
   let split = STATE.with_borrow(|state| state.picks_cards)
      && call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      )
      .is_ok();
   if split {
      vec![piece(String::new(), vec![microphone]), piece(text, Vec::new())]
   } else {
      vec![piece(text, vec![microphone])]
   }
}

struct VoiceStats;

#[sunbird_sdk::plugin(
   grants: [gateway, surfaces],
   description: "Shows how long you've spent in voice with each user in their profile",
   version: "1.1.0",
   min_sunbird: "2026.12.24.1700",
   author: "Moowi",
   tags: Hook,
)]
impl Plugin for VoiceStats {
   async fn init() -> Result<(), String> {
      let refused = |err: sunbird::plugin::ui::UiError| {
         format!("no section on profiles here: {}", err.name())
      };
      let time = add_profile_section(Hook::Time.into(), HEADING, 1).map_err(refused)?;
      let mut sections = vec![time];
      // Desktop draws a section without its title.
      if !matches!(running_on(), Platform::Android | Platform::Ios) {
         sections.push(add_profile_section(Hook::Heading.into(), HEADING, 0).map_err(refused)?);
      }
      let hooks = follow_calls()?;
      STATE.with_borrow_mut(|state| {
         state.totals = load();
         state.picks_cards = picks_cards();
         state.hooks = hooks;
         state.sections = sections;
         if let OwnVoice::Joined(own) = own_voice_state()
            && !own.this_client
         {
            state.elsewhere = Some(own.channel);
         }
         if let Some(me) = current_user() {
            state.follow(me);
         }
      });
      Ok(())
   }

   fn stopping() {
      STATE.with_borrow_mut(|state| state.stop(now()));
   }

   async fn gateway_event(_tag: Hook, _payload: &Payload) {
      if let Some(me) = current_user() {
         STATE.with_borrow_mut(|state| state.follow(me));
      }
   }

   async fn account_switched(user: u64) {
      STATE.with_borrow_mut(|state| state.follow(user));
   }

   async fn deferred(tag: Hook, call: u64) {
      match tag {
         Hook::Save => save_while_in(call).await,
         Hook::Tick => tick().await,
         Hook::Heading | Hook::Time => {},
      }
   }

   fn render(tag: Hook, user: u64) -> Option<Rendered> {
      let seconds = STATE.with_borrow_mut(|state| {
         if state.sessions.contains_key(&user) {
            state.drawn.insert(user);
            if !state.ticking {
               state.ticking = true;
               defer(Hook::Tick.into(), 0);
            }
         }
         state.seconds(user)
      });
      if seconds == 0 {
         return None;
      }
      let pieces = if tag == Hook::Heading {
         vec![Piece {
            text:  HEADING.to_owned(),
            color: None,
            icons: Vec::new(),
         }]
      } else {
         time(seconds)
      };
      Some(Rendered { pieces, tint: None })
   }
}
