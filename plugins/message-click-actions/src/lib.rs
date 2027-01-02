//! Port of Equicord's MessageClickActions by V, Key, ZcraftElite and omaw.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/messageClickActions
//!
//! The original acts as the button comes up. Discord's own reply and edit can
//! only start from an input here, so those start with the press.

mod act;
mod mute;
mod options;
mod permissions;
mod picker;

use std::cell::RefCell;

use act::Clicked;
use exports::sunbird::plugin::{
   discord_write_handler,
   ui_handler::Event,
};
use options::{
   Action,
   Keys,
};
use permissions::{
   Room,
   SEND_MESSAGES,
};
use sunbird::plugin::{
   discord::Request,
   entities::{
      Body,
      Message,
   },
   host::{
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
   surfaces::{
      Listener,
      listen,
   },
   types::{
      Place,
      Platform,
   },
   ui::{
      Gesture,
      Mounted,
      Shortcut,
      add_double_tap,
      add_message_click,
      add_shortcut,
   },
};
use sunbird_sdk::Surface;

const CLICK: u32 = 0;
const TAP: u32 = 1;
/// A click came up somewhere in Discord's window.
const RELEASED: u32 = 2;
/// The Delete key.
const DELETE_KEY: u32 = 3;
/// `deferred`: reads what the account may do in a channel.
const ROOM: u32 = 4;
/// `deferred`: acts on a press where releases aren't told.
const PRESSED: u32 = 5;
/// `deferred`: puts the quote of a double click in the message box.
const QUOTE: u32 = 6;
/// Changes of the message box and replies as they open, and messages going out.
pub const DRAFTS: u32 = 7;
pub const SENDING: u32 = 8;

/// How soon and how near a third click follows a double click.
const TRIPLE_MS: u64 = 500;
const TRIPLE_PX: f64 = 4.0;
/// How long the Delete key counts as down after it was last heard of, where
/// its release isn't told.
const KEY_MS: u64 = 1_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Single {
   #[choice(value = "NONE", label = "None")]
   None,
   #[choice(value = "DELETE", label = "Delete")]
   Delete,
   #[choice(value = "COPY_LINK", label = "Copy Link")]
   CopyLink,
   #[choice(value = "COPY_ID", label = "Copy ID")]
   CopyId,
   #[choice(value = "COPY_CONTENT", label = "Copy Content")]
   CopyContent,
   #[choice(value = "COPY_USER_ID", label = "Copy User ID")]
   CopyUserId,
   #[choice(value = "EDIT", label = "Edit")]
   Edit,
   #[choice(value = "REPLY", label = "Reply")]
   Reply,
   #[choice(value = "REACT", label = "React")]
   React,
   #[choice(value = "OPEN_THREAD", label = "Open Thread")]
   OpenThread,
   #[choice(value = "OPEN_TAB", label = "Open Tab")]
   OpenTab,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum DoubleOwn {
   #[choice(value = "NONE", label = "None")]
   None,
   #[choice(value = "DELETE", label = "Delete")]
   Delete,
   #[choice(value = "REPLY", label = "Reply")]
   Reply,
   #[choice(value = "EDIT", label = "Edit")]
   Edit,
   #[choice(value = "QUOTE", label = "Quote")]
   Quote,
   #[choice(value = "COPY_CONTENT", label = "Copy Content")]
   CopyContent,
   #[choice(value = "COPY_LINK", label = "Copy Link")]
   CopyLink,
   #[choice(value = "COPY_ID", label = "Copy ID")]
   CopyId,
   #[choice(value = "COPY_USER_ID", label = "Copy User ID")]
   CopyUserId,
   #[choice(value = "REACT", label = "React")]
   React,
   #[choice(value = "PIN", label = "Pin")]
   Pin,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum DoubleOthers {
   #[choice(value = "NONE", label = "None")]
   None,
   #[choice(value = "DELETE", label = "Delete")]
   Delete,
   #[choice(value = "REPLY", label = "Reply")]
   Reply,
   #[choice(value = "QUOTE", label = "Quote")]
   Quote,
   #[choice(value = "COPY_CONTENT", label = "Copy Content")]
   CopyContent,
   #[choice(value = "COPY_LINK", label = "Copy Link")]
   CopyLink,
   #[choice(value = "COPY_ID", label = "Copy ID")]
   CopyId,
   #[choice(value = "COPY_USER_ID", label = "Copy User ID")]
   CopyUserId,
   #[choice(value = "REACT", label = "React")]
   React,
   #[choice(value = "PIN", label = "Pin")]
   Pin,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Modifier {
   #[choice(value = "NONE", label = "None")]
   None,
   #[choice(value = "SHIFT", label = "Shift")]
   Shift,
   #[choice(value = "CTRL", label = "Ctrl")]
   Ctrl,
   #[choice(value = "ALT", label = "Alt")]
   Alt,
}

/// What a single click can need, more than the clicks after it.
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Held {
   #[choice(value = "BACKSPACE", label = "Backspace")]
   Backspace,
   #[choice(value = "DELETE", label = "Delete")]
   Delete,
   #[choice(value = "NONE", label = "None")]
   None,
   #[choice(value = "SHIFT", label = "Shift")]
   Shift,
   #[choice(value = "CTRL", label = "Ctrl")]
   Ctrl,
   #[choice(value = "ALT", label = "Alt")]
   Alt,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "singleClickAction",
      title = "Single Click Action",
      description = "Action on single click (your messages)",
      default = Single::Delete
   )]
   single_click_action:           Single,
   #[setting(
      key = "singleClickModifier",
      title = "Single Click Modifier",
      description = "Modifier required for single click action (your messages)",
      default = Held::Backspace
   )]
   single_click_modifier:         Held,
   #[setting(
      key = "singleClickOthersAction",
      title = "Single Click Others Action",
      description = "Action on single click (others' messages)",
      default = Single::Delete
   )]
   single_click_others_action:    Single,
   #[setting(
      key = "singleClickOthersModifier",
      title = "Single Click Others Modifier",
      description = "Modifier required for single click action (others' messages)",
      default = Held::Backspace
   )]
   single_click_others_modifier:  Held,
   #[setting(
      key = "doubleClickAction",
      title = "Double Click Action",
      description = "Action on double-click (your messages)",
      default = DoubleOwn::Edit
   )]
   double_click_action:           DoubleOwn,
   #[setting(
      key = "doubleClickOthersAction",
      title = "Double Click Others Action",
      description = "Action on double-click (others' messages)",
      default = DoubleOthers::Reply
   )]
   double_click_others_action:    DoubleOthers,
   #[setting(
      key = "doubleClickModifier",
      title = "Double Click Modifier",
      description = "Modifier required for double-click action",
      default = Modifier::None
   )]
   double_click_modifier:         Modifier,
   #[setting(
      key = "tripleClickAction",
      title = "Triple Click Action",
      description = "Action on triple-click",
      default = Single::React
   )]
   triple_click_action:           Single,
   #[setting(
      key = "tripleClickModifier",
      title = "Triple Click Modifier",
      description = "Modifier required for triple-click action",
      default = Modifier::None
   )]
   triple_click_modifier:         Modifier,
   #[setting(
      key = "reactEmoji",
      title = "Select Emoji For Reactions",
      description = "Emoji to use for react actions.",
      default = "💀"
   )]
   react_emoji:                   String,
   #[setting(
      key = "addAdditionalReacts",
      title = "Add Additional Reacts",
      description = "Also add additional configured reaction emojis",
      default = false
   )]
   add_additional_reacts:         bool,
   #[setting(
      key = "additionalReactEmojis",
      title = "Select Additional Emojis",
      description = "Additional emojis to add when using React action (comma/newline separated, \
                     max 8)",
      default = "",
      multiline
   )]
   additional_react_emojis:       String,
   #[setting(
      key = "disableInDms",
      title = "Disable In Dms",
      description = "Disable all click actions in direct messages",
      default = false
   )]
   disable_in_dms:                bool,
   #[setting(
      key = "disableInSystemDms",
      title = "Disable In System Dms",
      description = "Disable all click actions in system DMs",
      default = true
   )]
   disable_in_system_dms:         bool,
   #[setting(
      key = "clickTimeout",
      title = "Click Timeout",
      description = "Timeout to distinguish double/triple clicks (ms)",
      default = 300.0
   )]
   click_timeout:                 f64,
   #[setting(
      key = "doubleClickHoldThreshold",
      title = "Double Click Hold Threshold",
      description = "Max hold time for double-click actions (ms). Holding longer allows text \
                     selection",
      default = 150.0
   )]
   double_click_hold_threshold:   f64,
   #[setting(
      key = "deferDoubleClickForTriple",
      title = "Defer Double Click For Triple",
      description = "Delay double-click to allow triple-click actions (disables triple-click when \
                     off)",
      default = false
   )]
   defer_double_click_for_triple: bool,
   #[setting(
      key = "selectionHoldTimeout",
      title = "Selection Hold Timeout",
      description = "Timeout to allow text selection (ms)",
      default = 300.0
   )]
   selection_hold_timeout:        f64,
   #[setting(
      key = "quoteWithReply",
      title = "Quote With Reply",
      description = "When quoting, also reply to the message",
      default = true
   )]
   quote_with_reply:              bool,
   #[setting(
      key = "useSelectionForQuote",
      title = "Use Selection For Quote",
      description = "When quoting, use selected text if available",
      default = false
   )]
   use_selection_for_quote:       bool,
}

struct Press {
   clicked: Clicked,
   keys:    Keys,
   double:  bool,
   /// Whether the action started with the press already.
   started: bool,
}

/// A double click a third one can follow.
struct Doubled {
   clicked: Clicked,
   at:      u64,
   spot:    Option<(f64, f64)>,
}

#[derive(Default)]
struct State {
   held:         Vec<Mounted>,
   releases:     Option<Listener>,
   delete_key:   Option<Mounted>,
   delete_until: u64,
   pressed:      Option<Press>,
   quoted:       Option<Clicked>,
   doubled:      Option<Doubled>,
   presses:      u32,
   last_press:   u64,
   /// A second press followed the first in time.
   second:       Option<u64>,
   double_fired: bool,
   /// Go up to call off the single and the double click that wait.
   single:       u64,
   double:       u64,
}

impl State {
   fn reset(&mut self) {
      self.presses = 0;
      self.second = None;
   }

   fn down(&mut self, timeout: u64) {
      let now = now();
      if self.presses > 0 && now.saturating_sub(self.last_press) < timeout {
         self.single += 1;
         self.second = Some(now);
      }
      self.presses += 1;
      self.last_press = now;
   }

   fn keys(&self) -> Keys {
      Keys::now(now() < self.delete_until)
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<T>(act: impl FnOnce(&mut State) -> T) -> T {
   STATE.with_borrow_mut(act)
}

fn ms(value: f64) -> u64 {
   value.clamp(0.0, 60_000.0) as u64
}

async fn wait(value: f64) {
   sleep(value.clamp(0.0, 60_000.0) as u32).await;
}

fn off_limits(room: Room, options: &Options) -> bool {
   options.disable_in_dms && room.dm || options.disable_in_system_dms && room.system_dm
}

/// Notes a press, for the release to act on.
fn press(clicked: Clicked, options: &Options, double: bool) -> Keys {
   let (keys, told) = with(|state| {
      state.down(ms(options.click_timeout));
      let keys = state.keys();
      state.pressed = Some(Press {
         clicked,
         keys,
         double,
         started: false,
      });
      (keys, state.releases.is_some())
   });
   if !told {
      defer(PRESSED, 0);
   }
   keys
}

fn started() {
   with(|state| {
      if let Some(press) = &mut state.pressed {
         press.started = true;
      }
   });
}

async fn released(spot: Option<(f64, f64)>) {
   let options = Options::load();
   let Some(press) = with(|state| state.pressed.take()) else {
      clicked_again(spot, &options).await;
      return;
   };
   let channel = press.clicked.channel;
   let at = now();
   let room = match permissions::room(ROOM, channel) {
      Some(room) => room,
      None => permissions::learn(channel).await,
   };
   if off_limits(room, &options) {
      return;
   }
   let held_long = with(|state| {
      let long = at.saturating_sub(state.last_press) > ms(options.selection_hold_timeout);
      if long {
         state.reset();
      }
      long
   });
   if held_long {
      return;
   }
   if press.double {
      double(press, at, spot, room, &options).await;
   } else {
      single(press, room, &options).await;
   }
}

async fn double(press: Press, at: u64, spot: Option<(f64, f64)>, room: Room, options: &Options) {
   let (own, keys) = (press.clicked.own, press.keys);
   let defers = options.defers(own, keys);
   let (quick, turn) = with(|state| {
      let threshold = ms(options.double_click_hold_threshold);
      let quick = state
         .second
         .is_none_or(|second| at.saturating_sub(second) < threshold);
      state.double_fired = true;
      state.single += 1;
      state.double += 1;
      state.doubled = Some(Doubled {
         clicked: press.clicked.clone(),
         at,
         spot,
      });
      state.reset();
      (quick, state.double)
   });
   let bound = options.double(own);
   let Some(action) = bound.action else {
      return;
   };
   if press.clicked.deleted || press.started || !quick || !options.doubles(own, keys) || !room.allows(SEND_MESSAGES) {
      return;
   }
   if defers {
      wait(options.click_timeout).await;
      if with(|state| state.double != turn) {
         return;
      }
   }
   let silent = keys.shift && bound.needs != Held::Shift;
   if let Some(gesture) = act::gesture(action, &press.clicked, room, options, silent) {
      act::start(&press.clicked, gesture);
   }
   act::run(action, &press.clicked, room, options).await;
}

async fn single(press: Press, room: Room, options: &Options) {
   let own = press.clicked.own;
   let bound = options.single(own);
   let waits = options.doubles(own, press.keys) && bound.needs == Held::None;
   let turn = with(|state| {
      state.double_fired = false;
      state.single += 1;
      state.single
   });
   if waits {
      wait(options.click_timeout).await;
      if with(|state| state.single != turn) {
         return;
      }
   }
   let lone = with(|state| {
      let lone = !state.double_fired && state.second.is_none();
      state.reset();
      lone
   });
   let Some(action) = bound.action else {
      return;
   };
   if press.started || !lone || !press.keys.press(bound.needs) {
      return;
   }
   let silent = press.keys.shift && bound.needs != Held::Shift;
   if let Some(gesture) = act::gesture(action, &press.clicked, room, options, silent) {
      act::start(&press.clicked, gesture);
   }
   act::run(action, &press.clicked, room, options).await;
}

/// A click on no message's first or second press: the third one, when it comes
/// right after a double click in the same spot.
async fn clicked_again(spot: Option<(f64, f64)>, options: &Options) {
   let Some(doubled) = with(|state| state.doubled.take()) else {
      return;
   };
   let near = match (doubled.spot, spot) {
      (Some((x, y)), Some((again_x, again_y))) => {
         (x - again_x).abs() <= TRIPLE_PX && (y - again_y).abs() <= TRIPLE_PX
      },
      _ => false,
   };
   if !near
      || now().saturating_sub(doubled.at) > TRIPLE_MS
      || !options.defer_double_click_for_triple
   {
      return;
   }
   let clicked = doubled.clicked;
   let room = permissions::room(ROOM, clicked.channel).unwrap_or_default();
   if off_limits(room, options) {
      return;
   }
   let keys = with(|state| {
      state.double += 1;
      state.double_fired = false;
      state.reset();
      state.keys()
   });
   let bound = options.triple();
   let Some(action) = bound.action.filter(|_| keys.press(bound.needs)) else {
      return;
   };
   let silent = keys.shift && bound.needs != Held::Shift;
   if let Some(gesture) = act::gesture(action, &clicked, room, options, silent) {
      act::start(&clicked, gesture);
   }
   act::run(action, &clicked, room, options).await;
}

/// Follows the Delete key while a click needs it.
fn watch_delete_key(options: &Options) {
   with(|state| {
      if !options.needs_delete_key() {
         state.delete_key = None;
         state.delete_until = 0;
      } else if state.delete_key.is_none() {
         let key = Shortcut {
            key:   "delete".to_owned(),
            ctrl:  false,
            shift: false,
            alt:   false,
         };
         match add_shortcut(DELETE_KEY, &key) {
            Ok(held) => state.delete_key = Some(held),
            Err(err) => write(Level::Warn, &format!("no Delete key: {}", err.name())),
         }
      }
   });
}

struct MessageClickActions;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write, http, rewrite, surfaces],
   settings: Options,
   description: "Customize click actions on messages.",
   version: "1.1.0",
   author: "V, Key, ZcraftElite, omaw",
   min_sunbird: "2027.01.02.0130",
)]
impl Plugin for MessageClickActions {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      options.show();
      let clicks = add_message_click(CLICK).map_err(|err| err.name())?;
      let taps = add_double_tap(TAP).map_err(|err| err.name())?;
      let releases = listen(RELEASED, Surface::Window.name(), "click", "null")
         .inspect_err(|err| {
            write(
               Level::Warn,
               &format!("clicks act as they go down, no third ones: {}", err.name()),
            );
         })
         .ok();
      with(|state| {
         state.held = vec![clicks, taps];
         state.releases = releases;
      });
      watch_delete_key(&options);
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::AddAdditionalReacts => options.show(),
         OptionsKey::ReactEmoji => _ = picker::show_boxes(&options),
         OptionsKey::SingleClickModifier | OptionsKey::SingleClickOthersModifier => {
            watch_delete_key(&options);
         },
         _ => {},
      }
   }

   fn message_clicked(_tag: u32, message: &Message) -> bool {
      let Some(clicked) = Clicked::of(message) else {
         return false;
      };
      let options = Options::load();
      let keys = press(clicked.clone(), &options, false);
      // Read by the time a second click needs it.
      let room = permissions::room(ROOM, clicked.channel);
      let bound = options.single(clicked.own);
      let lone = with(|state| state.second.is_none());
      let waits = bound.needs == Held::None;
      let Some(action) = bound
         .action
         .filter(|_| lone && !waits && keys.press(bound.needs))
      else {
         return false;
      };
      if let Some(room) = room {
         if off_limits(room, &options) {
            return false;
         }
         let silent = keys.shift && bound.needs != Held::Shift;
         if let Some(gesture) = act::gesture(action, &clicked, room, &options, silent) {
            act::start(&clicked, gesture);
            started();
         }
      }
      // Else the click would focus the message box, where the held key types.
      true
   }

   fn double_tapped(_tag: u32, message: &Message) -> Option<Gesture> {
      let clicked = Clicked::of(message)?;
      let options = Options::load();
      let keys = press(clicked.clone(), &options, true);
      let room = permissions::room(ROOM, clicked.channel)?;
      let own = clicked.own;
      if clicked.deleted
         || off_limits(room, &options)
         || !options.doubles(own, keys)
         || options.defers(own, keys)
         || !room.allows(SEND_MESSAGES)
      {
         return None;
      }
      let bound = options.double(own);
      let action = bound.action?;
      let silent = keys.shift && bound.needs != Held::Shift;
      let gesture = act::gesture(action, &clicked, room, &options, silent)?;
      started();
      if action == Action::Quote {
         let id = clicked.id;
         with(|state| state.quoted = Some(clicked));
         defer(QUOTE, id);
      }
      Some(gesture)
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         ROOM => _ = permissions::learn(id).await,
         PRESSED => released(None).await,
         QUOTE => {
            if let Some(clicked) = with(|state| state.quoted.take()) {
               act::run(Action::Quote, &clicked, Room::default(), &Options::load()).await;
            }
         },
         _ => {},
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      match tag {
         RELEASED => {
            let spot = Value::parse(&payload).and_then(|payload| {
               let at = |key: &str| payload.get(key)?.number();
               Some((at("x")?, at("y")?))
            });
            released(spot).await;
         },
         DRAFTS => mute::draft_changed(&payload),
         _ => {},
      }
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag == DRAFTS {
         mute::opening(&payload)
      } else {
         None
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      if picker::event(tag, &event).await || tag != DELETE_KEY {
         return;
      }
      with(|state| {
         match event {
            Event::Press if matches!(running_on(), Platform::Windows) => {
               state.delete_until = u64::MAX;
            },
            Event::Press => state.delete_until = now() + KEY_MS,
            Event::Dismissed => state.delete_until = 0,
            _ => {},
         }
      });
   }

   fn discord_request(
      _tag: u32,
      _request: Request,
      body: &Body,
   ) -> discord_write_handler::RequestVerdict {
      mute::outgoing(body);
      discord_write_handler::RequestVerdict::Keep
   }
}
