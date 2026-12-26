//! Port of Equicord's RecentDMSwitcher by mmeta.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/recentDMSwitcher

mod cache;
mod overlay;

use std::cell::RefCell;

use cache::Direct;
use exports::sunbird::plugin::ui_handler::Event;
use overlay::{
   Overlay,
   View,
};
use sunbird::plugin::{
   host::{
      defer,
      now,
      sleep,
   },
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      define_page,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Mounted,
      Shortcut,
      add_shortcut,
      current_place,
      keys_held,
      open_url,
      set_shortcut_repeat,
      toast,
   },
};
use sunbird_sdk::{
   NoticesOp,
   Surface,
   ToastKind,
   WindowKind,
   brief_toast_args,
   toast_args,
};

const STORAGE_KEY: &str = "RDMSwitch_history";
const CLEAR: &str = "clearRdms";
/// How often the open channel is checked where the host doesn't tell when it
/// changes, and where it does, in case one was missed.
const PLACE_POLL_MS: u32 = 250;
const TOLD_POLL_MS: u32 = 5000;
const KEYS_POLL_MS: u32 = 30;
/// How long after the last press the pick is taken where the system can't say
/// whether Ctrl is still held.
const NO_KEYS_MS: u64 = 800;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum VisualStyle {
   #[choice(value = "overlay", label = "Overlay (Alt+Tab style)")]
   Overlay,
   #[choice(value = "toast", label = "Toast (status message)")]
   Toast,
   #[choice(value = "off", label = "Off")]
   Off,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum OverlayMode {
   #[choice(value = "row", label = "Row of recent")]
   Row,
   #[choice(value = "current", label = "Current only")]
   Current,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "visualStyle",
      title = "Visual Style",
      description = "Visual indicator style while cycling",
      default = VisualStyle::Overlay
   )]
   visual_style:         VisualStyle,
   #[setting(
      key = "overlayMode",
      title = "Overlay Mode",
      description = "Overlay content",
      default = OverlayMode::Row
   )]
   overlay_mode:         OverlayMode,
   #[setting(
      key = "marks:amountOfUsers",
      title = "",
      description = "10,20,30,40,50"
   )]
   _amount_marks:        (),
   #[setting(
      key = "amountOfUsers",
      title = "Amount Of Users",
      description = "Number of users to show in overlay",
      min = 10.0,
      max = 50.0,
      step = 10.0,
      default = 20.0
   )]
   amount_of_users:      f64,
   #[setting(key = "marks:overlayRowLength", title = "", description = "3,4,5,6,7")]
   _row_marks:           (),
   #[setting(
      key = "overlayRowLength",
      title = "Overlay Row Length",
      description = "Number of recent DMs to show in row",
      min = 3.0,
      max = 7.0,
      step = 1.0,
      default = 5.0
   )]
   overlay_row_length:   f64,
   #[setting(
      key = "overlayShowAvatars",
      title = "Overlay Show Avatars",
      description = "Show avatars in overlay",
      default = true
   )]
   overlay_show_avatars: bool,
   #[setting(
      key = "marks:toastDurationMs",
      title = "",
      description = "300,500,600,800,1000,1500,2000"
   )]
   _duration_marks:      (),
   #[setting(
      key = "toastDurationMs",
      title = "Toast Duration Ms",
      description = "Toast hide delay (ms)",
      min = 300.0,
      max = 2000.0,
      step = 100.0,
      default = 600.0
   )]
   toast_duration_ms:    f64,
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "clamped to a slider's few steps first"
)]
fn whole(value: f64, least: f64, most: f64) -> usize {
   value.round().clamp(least, most) as usize
}

impl Options {
   fn amount(&self) -> usize {
      whole(self.amount_of_users, 10.0, 50.0)
   }

   fn toast_ms(&self) -> u32 {
      u32::try_from(whole(self.toast_duration_ms, 300.0, 2000.0)).unwrap_or(600)
   }

   fn per_page(&self) -> usize {
      match self.overlay_mode {
         OverlayMode::Row => whole(self.overlay_row_length, 3.0, 7.0),
         OverlayMode::Current => 1,
      }
   }
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Follow,
   Next,
   Previous,
   Overlay,
}

/// The DMs being cycled through while Ctrl is held.
#[derive(Default)]
struct Cycle {
   /// None until the cache has answered.
   list:    Option<Vec<Direct>>,
   at:      usize,
   /// Steps pressed before the list was there.
   early:   isize,
   pressed: u64,
   overlay: Option<Overlay>,
   /// The user closed the overlay, which stays closed for this cycle.
   closed:  bool,
}

#[derive(Default)]
struct State {
   history: Vec<u64>,
   open:    Option<u64>,
   cycle:   Option<Cycle>,
   _keys:   Vec<Mounted>,
   changes: Option<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn save(history: &[u64]) {
   let ids = history
      .iter()
      .map(|id| format!("\"{id}\""))
      .collect::<Vec<_>>();
   if let Err(err) = storage::set(STORAGE_KEY, &format!("[{}]", ids.join(","))) {
      write(Level::Warn, &format!("saving the history: {}", err.name()));
   }
}

fn saved() -> Vec<u64> {
   storage::get(STORAGE_KEY)
      .and_then(|text| sunbird::plugin::json::Value::parse(&text))
      .map(|list| list.items().iter().filter_map(|id| id.unsigned()).collect())
      .unwrap_or_default()
}

impl State {
   fn push(&mut self, channel: u64) {
      self.history.retain(|known| *known != channel);
      self.history.insert(0, channel);
      self.history.truncate(Options::load().amount());
      save(&self.history);
   }

   /// Remembers the DM on screen when it is a new one.
   fn follow(&mut self) {
      let place = current_place();
      if place.channel == self.open || self.cycle.is_some() {
         return;
      }
      self.open = place.channel;
      if let Some(channel) = place.channel
         && place.guild.is_none()
      {
         self.push(channel);
      }
   }
}

impl Cycle {
   fn step(&mut self, by: isize) {
      let Some(list) = &self.list else {
         self.early += by;
         return;
      };
      let Ok(total) = isize::try_from(list.len()) else {
         return;
      };
      if total <= 1 || by == 0 {
         return;
      }
      self.at = self
         .at
         .cast_signed()
         .saturating_add(by)
         .rem_euclid(total)
         .cast_unsigned();
      self.show();
   }

   fn show(&mut self) {
      let Some(list) = &self.list else {
         return;
      };
      let options = Options::load();
      match options.visual_style {
         VisualStyle::Off => {},
         VisualStyle::Toast => {
            let text = format!("Switching to: {}", list[self.at].name);
            told(&brief_toast_args(
               &text,
               ToastKind::Message,
               options.toast_ms(),
            ), &text);
         },
         VisualStyle::Overlay if self.closed => {},
         VisualStyle::Overlay => {
            let view = View {
               list,
               picked: self.at,
               per_page: options.per_page(),
               pictures: options.overlay_show_avatars,
            };
            let shown = match &mut self.overlay {
               Some(overlay) => overlay.show(&view),
               None => Overlay::open(&view).map(|overlay| self.overlay = Some(overlay)),
            };
            if let Err(err) = shown {
               write(Level::Warn, &format!("no overlay: {}", err.name()));
            }
         },
      }
   }
}

/// Shows the toast in `args`, or a plain one of `text` where that is refused.
fn told(args: &str, text: &str) {
   if call(Surface::Notices.name(), NoticesOp::Toast.name(), args).is_err() {
      toast(text);
   }
}

fn go(channel: u64) {
   if let Err(err) = open_url(&format!("discord://-/channels/@me/{channel}")) {
      write(Level::Warn, &format!("opening the DM: {}", err.name()));
   }
}

fn picked() -> Option<u64> {
   STATE.with_borrow(|state| {
      let cycle = state.cycle.as_ref()?;
      Some(cycle.list.as_ref()?.get(cycle.at)?.channel)
   })
}

/// Whether Ctrl was let go since the last press.
fn let_go() -> bool {
   match keys_held() {
      Some(held) => !held.ctrl,
      None => {
         STATE.with_borrow(|state| {
            state
               .cycle
               .as_ref()
               .is_none_or(|cycle| now().saturating_sub(cycle.pressed) >= NO_KEYS_MS)
         })
      },
   }
}

fn end() {
   let selected = picked();
   let cycle = STATE.with_borrow_mut(|state| {
      let cycle = state.cycle.take();
      if let Some(selected) = selected {
         state.push(selected);
      }
      cycle
   });
   drop(cycle);
   if let Some(selected) = selected
      && current_place().channel != Some(selected)
   {
      go(selected);
   }
}

/// Starts a cycle with its first step, and stays until Ctrl is let go.
async fn cycle(by: isize) {
   let place = current_place();
   let mut ids = Vec::new();
   ids.extend(place.channel.filter(|_| place.guild.is_none()));
   STATE.with_borrow_mut(|state| {
      let known = state.history.iter().filter(|id| !ids.contains(id));
      ids.extend(known.copied().collect::<Vec<_>>());
      state.cycle = Some(Cycle {
         early: by,
         pressed: now(),
         ..Cycle::default()
      });
   });
   let list = cache::directs(&ids, Options::load().amount()).await;
   STATE.with_borrow_mut(|state| {
      if let Some(cycle) = &mut state.cycle {
         cycle.list = Some(list);
         cycle.step(cycle.early);
      }
   });
   let mut guild = place.guild;
   while !let_go() {
      let here = current_place().guild;
      if here != guild {
         guild = here;
         if let Some(target) = here.and_then(|_| picked()) {
            go(target);
         }
      }
      sleep(KEYS_POLL_MS).await;
   }
   end();
}

fn define_settings() {
   let mut page = Options::specs().to_vec();
   page.push(Field {
      key:         "line:clear".to_owned(),
      title:       "Testing utility: Clear RDMS list".to_owned(),
      description: None,
      kind:        FieldKind::Notice(false),
   });
   page.push(Field {
      key:         CLEAR.to_owned(),
      title:       "Clear RDMS History".to_owned(),
      // Its look, in a line's button.
      description: Some("critical".to_owned()),
      kind:        FieldKind::Basic(Kind::Button(None)),
   });
   define_page(&page);
}

struct RecentDmSwitcher;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   grants: [gateway, surfaces],
   description: "Ctrl+Tab between most recently used DMs (Ctrl+Shift+Tab reverse)",
   version: "1.0.0",
   min_sunbird: "2026.12.25.1200",
   author: "mmeta",
)]
impl Plugin for RecentDmSwitcher {
   async fn init() -> Result<(), String> {
      define_settings();
      let mut keys = Vec::new();
      for (hook, shift) in [(Hook::Next, false), (Hook::Previous, true)] {
         let shortcut = Shortcut {
            key: "tab".to_owned(),
            ctrl: true,
            shift,
            alt: false,
         };
         let held = add_shortcut(hook.into(), &shortcut)
            .map_err(|err| format!("Ctrl+Tab can't be used: {}", err.name()))?;
         if let Err(err) = set_shortcut_repeat(&held, true) {
            write(Level::Info, &format!("no repeats: {}", err.name()));
         }
         keys.push(held);
      }
      STATE.with_borrow_mut(|state| {
         state.history = saved();
         state._keys = keys;
         state.changes = listen(
            Hook::Follow.into(),
            Surface::Window.name(),
            WindowKind::ChannelChanged.name(),
            "null",
         )
         .ok();
      });
      defer(Hook::Follow.into(), 0);
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      loop {
         let told = STATE.with_borrow_mut(|state| {
            state.follow();
            state.changes.is_some()
         });
         sleep(if told { TOLD_POLL_MS } else { PLACE_POLL_MS }).await;
      }
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, _payload: String) {
      STATE.with_borrow_mut(State::follow);
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      let by = match (tag, event) {
         (Hook::Next, Event::Press) => 1,
         (Hook::Previous, Event::Press) => -1,
         (Hook::Overlay, Event::Dismissed) => {
            let overlay = STATE.with_borrow_mut(|state| {
               let cycle = state.cycle.as_mut()?;
               cycle.closed = true;
               cycle.overlay.take()
            });
            drop(overlay);
            return;
         },
         _ => return,
      };
      let running = STATE.with_borrow_mut(|state| {
         let running = state.cycle.as_mut();
         if let Some(cycle) = running {
            cycle.pressed = now();
            cycle.step(by);
            return true;
         }
         false
      });
      if !running {
         cycle(by).await;
      }
   }

   async fn setting_pressed(key: String) {
      if key == CLEAR {
         STATE.with_borrow_mut(|state| {
            state.history.clear();
            if let Some(cycle) = &mut state.cycle {
               cycle.list = Some(Vec::new());
               cycle.at = 0;
            }
         });
         save(&[]);
         let text = "Cleared RDMS history";
         told(&toast_args(text, ToastKind::Success), text);
      }
   }
}
