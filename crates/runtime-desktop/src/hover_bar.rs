//! Plugins' buttons in the bar Desktop shows over the message under the
//! pointer: wasm `ui.add-hover-button` and JS `phoenix.ui.addHoverBarButton`.
//!
//! The bar is a leyline node its render returns
//! ([`phoenix_sigs::locate::hover_bar`]). The render's detour adds one keyed
//! component per button after Discord's own, the same component node the
//! video poster's star is drawn through, whose closure draws a GPUI icon
//! button with the button's label as its tooltip.
//!
//! A press on a wasm button runs [`phoenix_runtime::wasm_action_press`] with
//! no child (and a conditional one asks
//! [`phoenix_runtime::wasm_action_asked`]), and a press on a JS one runs
//! [`crate::js::ui::press_hover_button`] (visibility from
//! [`crate::js::ui::hover_button_visible`]), both with the message's id and
//! channel, on a worker thread. Conditional buttons stay hidden until their
//! plugin answers, then the windows redraw.

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   IconSpec,
   UiRefusal,
   WasmHoverButton,
};
use phoenix_sigs::locate::{
   clickable,
   favorite_media::{
      POSTER_ELEMENT_CAP,
      PosterComponent,
      PosterStar,
   },
   hover_bar::HoverBar,
};

use crate::{
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      gpui_px,
      gpui_rems,
      h_row,
      push_any,
      push_div,
      raw_div,
      str_to_any,
      style_div,
      svg_any,
      write_any,
   },
   modal,
};

/// Who handles a button's press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
   Wasm,
   Js,
   /// One of the runtime's own tweaks.
   Native,
}

/// A button the bar draws.
#[derive(Clone, Debug)]
pub struct Button {
   pub id:          u64,
   pub plugin:      String,
   pub icon:        Option<IconSpec>,
   pub tooltip:     String,
   pub danger:      bool,
   pub priority:    i32,
   /// Asks its plugin per message before drawing.
   pub conditional: bool,
   pub owner:       Owner,
}

/// Whether this build's bar was hooked.
static READY: AtomicBool = AtomicBool::new(false);
/// Every plugin's button, in the order added.
static BUTTONS: Mutex<Vec<Button>> = Mutex::new(Vec::new());

type RenderFn = unsafe extern "C" fn(*const u8, usize, usize) -> usize;
type NodeFn = unsafe extern "C" fn() -> usize;
type ComponentFn = unsafe extern "C" fn(
   *mut u8,
   *const u8,
   usize,
   *mut gpui::RcInner,
   *const RcFnVtbl,
   usize,
) -> *mut u8;
type StringFn = unsafe extern "C" fn(*mut u8, *const u8, usize) -> *mut u8;
type IdComponentFn =
   unsafe extern "C" fn(*mut u8, *const u8, *mut gpui::RcInner, *const RcFnVtbl, usize) -> *mut u8;
type PushFn = unsafe extern "C" fn(usize, *mut u8) -> usize;

/// What the render's detour calls, from the locators.
struct Hooked {
   render:     RenderFn,
   message_id: usize,
   node_new:   NodeFn,
   component:  PosterComponent,
   push:       PushFn,
}

static HOOKED: OnceLock<Hooked> = OnceLock::new();
/// Mana's `Clickable`, which the buttons sit in for their tooltips.
static CLICKABLE: OnceLock<clickable::Clickable> = OnceLock::new();
/// The image hooks go through when `prepare` passes none.
static IMAGE: OnceLock<Image<'static>> = OnceLock::new();

/// Bytes a `Clickable` is built in.
const CLICKABLE_CAP: usize = 0x400;
/// `TooltipPlacement::Above`.
const TOOLTIP_ABOVE: u8 = 0;
const CURSOR_POINTING_HAND: u8 = 5;
/// Discord's bar icons are 20 px in 32 px squares.
const ICON_REMS: f32 = 1.25;
const PAD_REMS: f32 = 0.375;
/// How long a plugin's answer to "show on this message?" holds before it is
/// asked again.
const ANSWER_TTL: Duration = Duration::from_secs(5);
/// Answers kept before the cache starts over.
const MAX_ANSWERS: usize = 1024;
/// Presses the drawn buttons can still deliver: a frame's buttons for the one
/// hovered message, many times over.
const MAX_SLOTS: usize = 256;

/// Hooks this build's bar, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   if !crate::X86_CODE {
      log::info!("hover bar: only hooked on x86-64 builds");
      return;
   }
   let bar = match crate::located::get("hover_bar::hover_bar", || {
      phoenix_sigs::locate::hover_bar::hover_bar(ix)
   }) {
      Ok(bar) => bar,
      Err(err) => {
         log::warn!("hover bar: {err}");
         return;
      },
   };
   let poster = match crate::located::FAVORITE_MEDIA
      .get(ix)
      .map(|found| found.poster)
   {
      Ok(Some(poster)) => poster,
      Ok(None) => {
         log::warn!("hover bar: no component node on this build");
         return;
      },
      Err(err) => {
         log::warn!("hover bar: component node: {err}");
         return;
      },
   };
   if poster.element_size == 0 || poster.element_size > POSTER_ELEMENT_CAP {
      log::warn!(
         "hover bar: a component is {:#x} bytes, past {POSTER_ELEMENT_CAP:#x}",
         poster.element_size
      );
      return;
   }
   install_tooltips(ix);
   let Some(image) = image() else {
      log::warn!("hover bar: no image to hook");
      return;
   };
   hook(image, &bar, &poster);
}

/// The runtime's image, else one read for this module.
fn image() -> Option<&'static Image<'static>> {
   if let Some(state) = phoenix_runtime::state() {
      return Some(&state.image);
   }
   if IMAGE.get().is_none() {
      match phoenix_runtime::target() {
         Ok(image) => {
            let _ = IMAGE.set(image);
         },
         Err(err) => log::warn!("hover bar: {err}"),
      }
   }
   IMAGE.get()
}

fn hook(image: &'static Image<'static>, bar: &HoverBar, poster: &PosterStar) {
   // SAFETY: runs from `prepare` before Discord's threads draw the bar; the
   // locator found the render as `fn(state, cx, flag) -> node`, which the
   // detour takes and forwards whole.
   let Some(render) = (unsafe {
      crate::hook::<RenderFn>(
         image,
         bar.render,
         render as *const () as usize,
         "hover bar: render hook failed",
      )
   }) else {
      return;
   };
   // SAFETY: the favorite media locator checked these three against the
   // video poster's own calls: `() -> node`, the keyed component, and its push.
   let hooked = unsafe {
      Hooked {
         render,
         message_id: bar.message_id,
         node_new: std::mem::transmute::<usize, NodeFn>(poster.node_new),
         component: poster.component,
         push: std::mem::transmute::<usize, PushFn>(poster.push),
      }
   };
   if HOOKED.set(hooked).is_err() {
      return;
   }
   READY.store(true, Ordering::Release);
   log::info!(
      "hover bar: hooked render @ {:#x} (message id +{:#x})",
      bar.render,
      bar.message_id
   );
}

/// Locates Mana's `Clickable` for [`with_tooltip`]; later calls are no-ops.
pub fn install_tooltips(ix: &crate::located::LazyIndex<'_>) {
   if CLICKABLE.get().is_some() {
      return;
   }
   let found =
      crate::located::get("clickable::clickable", || clickable::clickable(ix)).and_then(|found| {
         let div = gpui::layout().map(|layout| layout.div.size);
         if found.size > CLICKABLE_CAP
            || found.inner + found.inner_size > found.size
            || div != Some(found.inner_size)
         {
            return Err(format!(
               "Clickable is {:#x} bytes with a {:#x}-byte Div, not {div:x?}",
               found.size, found.inner_size
            ));
         }
         Ok(found)
      });
   match found {
      Ok(found) => {
         let _ = CLICKABLE.set(found);
      },
      Err(err) => log::warn!("hover bar: {err}, buttons have no tooltips"),
   }
}

pub fn ready() -> bool {
   READY.load(Ordering::Acquire)
}

/// An id for a JS button or media lens, apart from wasm ones, which have the
/// top bit set.
pub fn next_js_id() -> u64 {
   static NEXT: AtomicU64 = AtomicU64::new(1);
   NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Adds `button`, or answers why the bar can't take it.
pub fn add(button: Button) -> Result<(), UiRefusal> {
   if !ready() {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   forget_answers(button.id);
   log::info!("hover bar: {} added {:?}", button.plugin, button.tooltip);
   {
      let mut buttons = BUTTONS.lock().unwrap_or_else(PoisonError::into_inner);
      buttons.retain(|held| held.id != button.id);
      buttons.push(button);
   }
   crate::accessories::invalidate_discord_windows();
   Ok(())
}

/// Wasm `ui.add-hover-button`.
pub fn added(button: &WasmHoverButton) -> Result<(), UiRefusal> {
   add(Button {
      id:          button.id,
      plugin:      button.plugin.clone(),
      icon:        button.row.icon.clone(),
      tooltip:     button.row.label.clone(),
      danger:      button.row.danger,
      priority:    button.priority,
      conditional: button.conditional,
      owner:       Owner::Wasm,
   })
}

pub fn removed(id: u64) {
   let removed = {
      let mut buttons = BUTTONS.lock().unwrap_or_else(PoisonError::into_inner);
      let before = buttons.len();
      buttons.retain(|button| button.id != id);
      buttons.len() != before
   };
   forget_answers(id);
   if removed && ready() {
      crate::accessories::invalidate_discord_windows();
   }
}

/// Every button, highest priority first.
pub fn buttons() -> Vec<Button> {
   let mut buttons = BUTTONS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone();
   buttons.sort_by_key(|button| std::cmp::Reverse(button.priority));
   buttons
}

/// The render's detour: Discord's bar, then the plugins' buttons after its own.
unsafe extern "C" fn render(state: *const u8, cx: usize, flag: usize) -> usize {
   let hooked = HOOKED
      .get()
      .expect("the detour only runs once HOOKED is set");
   // SAFETY: Discord's own arguments, forwarded whole.
   let bar = unsafe { (hooked.render)(state, cx, flag) };
   if bar == 0 || state.is_null() {
      return bar;
   }
   panic::catch_unwind(AssertUnwindSafe(|| {
      // SAFETY: `state` is the render's live state, whose message id the
      // locator found both renders read at `message_id`.
      let message = unsafe { state.add(hooked.message_id).cast::<u64>().read_unaligned() };
      if message == 0 {
         return bar;
      }
      // SAFETY: `bar` is the node the render just built and returned.
      unsafe { decorate(bar, message, hooked) }
   }))
   .unwrap_or(bar)
}

/// `bar` with a component node for each button shown on `message`.
///
/// # Safety
///
/// `bar` is a live node the hover bar render returned on this thread.
unsafe fn decorate(mut bar: usize, message: u64, hooked: &Hooked) -> usize {
   for button in buttons() {
      if !visible(&button, message) {
         continue;
      }
      let slot = remember(Press {
         button: button.id,
         owner: button.owner,
         message,
      });
      let Some(rc) = gpui::alloc_rc_u64(slot) else {
         return bar;
      };
      let key = format!("sunbird-hover-{}-{message}", button.id);
      let mut element = gpui::Scratch::<POSTER_ELEMENT_CAP>::zeroed();
      // SAFETY: the locator checked these; the component takes the Rc and the
      // fallback node, and the push moves the `element_size`-byte component,
      // within `element`, into the bar.
      bar = unsafe {
         let fallback = (hooked.node_new)();
         match hooked.component {
            PosterComponent::Str(component) => {
               std::mem::transmute::<usize, ComponentFn>(component)(
                  element.as_mut_ptr(),
                  key.as_ptr(),
                  key.len(),
                  rc,
                  &raw const COMPONENT_VTBL,
                  fallback,
               );
            },
            PosterComponent::Fallback { component, tag, .. } => {
               let Some(boxed_node) = gpui::alloc_box_usize(fallback) else {
                  continue;
               };
               let mut boxed = gpui::Scratch::<POSTER_ELEMENT_CAP>::zeroed();
               boxed
                  .as_mut_ptr()
                  .cast::<[u64; 2]>()
                  .write_unaligned([tag, boxed_node as u64]);
               std::mem::transmute::<usize, ComponentFn>(component)(
                  element.as_mut_ptr(),
                  key.as_ptr(),
                  key.len(),
                  rc,
                  &raw const COMPONENT_VTBL,
                  boxed.as_mut_ptr() as usize,
               );
            },
            PosterComponent::Id { key: make_id, component } => {
               let mut id = gpui::Scratch::<64>::zeroed();
               std::mem::transmute::<usize, StringFn>(make_id)(
                  id.as_mut_ptr(),
                  key.as_ptr(),
                  key.len(),
               );
               std::mem::transmute::<usize, IdComponentFn>(component)(
                  element.as_mut_ptr(),
                  id.as_ptr(),
                  rc,
                  &raw const COMPONENT_VTBL,
                  fallback,
               );
            },
         }
         (hooked.push)(bar, element.as_mut_ptr())
      };
   }
   bar
}

/// `Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>`'s vtable for a button's
/// component, whose `u64` is its press slot.
static COMPONENT_VTBL: RcFnVtbl = RcFnVtbl::for_u64(draw as *const c_void);

/// `Fn::call(&self, (&mut Window, &mut App)) -> AnyElement`.
unsafe extern "C" fn draw(
   out: *mut RawAnyElement,
   slot: *const u64,
   _window: usize,
   _app: usize,
) -> *mut RawAnyElement {
   let element = panic::catch_unwind(|| {
      // SAFETY: the Rc's payload, the slot `decorate` stored.
      let slot = unsafe { slot.read() };
      let press = recall(slot)?;
      let button = BUTTONS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .iter()
         .find(|button| button.id == press.button)
         .cloned()?;
      element(&button, slot)
   })
   .ok()
   .flatten();
   // Discord needs an element back.
   if let Some(element) = element.or_else(|| gpui::div_any(raw_div()?)) {
      // SAFETY: `out` is Discord's AnyElement return slot.
      unsafe { out.write(element) };
   }
   out
}

/// `button` drawn like the bar's own, pressing `slot`, with its label as a
/// tooltip where Mana's `Clickable` was found.
fn element(button: &Button, slot: u64) -> Option<RawAnyElement> {
   let cell = icon_button(button, slot)?;
   match CLICKABLE.get() {
      Some(found) => Some(tooltipped(cell, &button.id.to_string(), &button.tooltip, found)),
      None => gpui::div_any(cell),
   }
}

fn icon_button(button: &Button, slot: u64) -> Option<RawDiv> {
   let palette = crate::mana_theme::sunbird_palette();
   let color = crate::mana_theme::color_to_hsla(
      if button.danger {
         palette.danger
      } else {
         palette.icon
      },
      None,
   );
   let mut cell = h_row(0.0, false)?;
   style_div(&mut cell, |s| {
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
      s.lengths(&s.at.padding, gpui_rems(PAD_REMS));
   });
   if let Some(mut icon) = button
      .icon
      .as_ref()
      .and_then(crate::icons::path)
      .and_then(|path| svg_any(path, gpui_rems(ICON_REMS), color))
   {
      push_any(&mut cell, &mut icon);
   } else {
      let mut label = raw_div()?;
      style_div(&mut label, |s| {
         s.length(s.at.font_size, gpui_px(13.0));
         s.length(s.at.line_height, gpui_px(20.0));
         s.hsla(s.at.text_color, color);
      });
      let mut text = str_to_any(&button.tooltip)?;
      push_any(&mut label, &mut text);
      cell = push_div(cell, label);
   }
   // Slots start at 1, so the data pointer is never null.
   modal::listen_mouse_down(&mut cell, slot as *mut u8, &MOUSE_VTBL);
   Some(cell)
}

/// Whether [`with_tooltip`] can wrap anything.
pub fn has_tooltips() -> bool {
   CLICKABLE.get().is_some()
}

/// `cell` inside a Mana `Clickable` showing `tooltip` above it, or `None`
/// when no `Clickable` was located.
pub fn with_tooltip(cell: RawDiv, id: &str, tooltip: &str) -> Option<RawAnyElement> {
   CLICKABLE.get().map(|found| tooltipped(cell, id, tooltip, found))
}

/// `cell` inside a Mana `Clickable` labeled with `tooltip`, shown above it.
fn tooltipped(cell: RawDiv, id: &str, tooltip: &str, found: &clickable::Clickable) -> RawAnyElement {
   type NewFn = unsafe extern "C" fn(*mut u8, *const u8, usize, *mut gpui::SharedString) -> *mut u8;
   type IntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut u8) -> *mut RawAnyElement;
   let mut inner = std::mem::MaybeUninit::<RawAnyElement>::uninit();
   write_any(cell, inner.as_mut_ptr());
   let id = gpui::intern_str(&format!("sunbird-hover-{id}"));
   let mut label = gpui::SharedString::from_str(tooltip);
   let mut built = gpui::Scratch::<CLICKABLE_CAP>::zeroed();
   let mut out = std::mem::MaybeUninit::<RawAnyElement>::uninit();
   // SAFETY: `found` was located and checked at install: `new` builds a
   // `found.size`-byte `Clickable`, which `built` holds, taking the label;
   // its `Div`, as large as ours, sits in it at `found.inner`, the placement
   // byte at `found.tooltip`; and `into_any` consumes it.
   unsafe {
      let mut inner = inner.assume_init();
      let new = std::mem::transmute::<usize, NewFn>(found.new);
      let into_any = std::mem::transmute::<usize, IntoAnyFn>(found.into_any);
      new(built.as_mut_ptr(), id.as_ptr(), id.len(), &raw mut label);
      // The inner `Div` need not sit aligned, so it moves out and back.
      let at = built.as_mut_ptr().add(found.inner);
      let mut div = RawDiv::zeroed();
      ptr::copy_nonoverlapping(at, div.as_mut_ptr(), found.inner_size);
      push_any(&mut div, &mut inner);
      ptr::copy_nonoverlapping(div.as_mut_ptr(), at, found.inner_size);
      built.put(found.tooltip, TOOLTIP_ABOVE);
      into_any(out.as_mut_ptr(), built.as_mut_ptr());
      out.assume_init()
   }
}

/// A press on a button. It is zero-sized, so the press slot rides in its data
/// pointer, which GPUI never reads or frees.
static MOUSE_VTBL: RcFnVtbl = RcFnVtbl::zst(mouse_press as *const c_void);

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn mouse_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase != modal::PHASE_BUBBLE || !modal::hovered(hitbox, window) {
         return;
      }
      if let Some(press) = recall(data as u64) {
         // SAFETY: GPUI hands mouse listeners the live `&mut App`.
         unsafe { modal::stop_propagation(app) };
         let _ = worker().send(Job::Press(press));
      }
   });
}

/// What a drawn button presses: which button, on which message.
#[derive(Clone, Copy)]
struct Press {
   button:  u64,
   owner:   Owner,
   message: u64,
}

/// The presses the drawn buttons hold, by slot.
struct Slots {
   next: u64,
   held: VecDeque<(u64, Press)>,
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots {
   next: 1,
   held: VecDeque::new(),
});

/// A slot for `press`, reusing the one a button already holds on its message.
fn remember(press: Press) -> u64 {
   let mut slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(&(slot, _)) = slots
      .held
      .iter()
      .find(|(_, held)| held.button == press.button && held.message == press.message)
   {
      return slot;
   }
   let slot = slots.next;
   slots.next = slots.next.checked_add(1).unwrap_or(1);
   if slots.held.len() >= MAX_SLOTS {
      slots.held.pop_front();
   }
   slots.held.push_back((slot, press));
   slot
}

fn recall(slot: u64) -> Option<Press> {
   SLOTS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .held
      .iter()
      .find(|(held, _)| *held == slot)
      .map(|&(_, press)| press)
}

/// A plugin's answer to whether a button shows on a message.
struct Answer {
   shown:  Option<bool>,
   at:     Instant,
   asking: bool,
}

static ANSWERS: LazyLock<Mutex<HashMap<(u64, u64), Answer>>> = LazyLock::new(Mutex::default);

/// Whether `button` shows on `message`: always for an unconditional one, else
/// the plugin's last answer, asking again off this thread once it is stale.
fn visible(button: &Button, message: u64) -> bool {
   if !button.conditional {
      return true;
   }
   let key = (button.id, message);
   let now = Instant::now();
   let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(answer) = answers.get(&key)
      && (answer.asking || now.duration_since(answer.at) < ANSWER_TTL)
   {
      return answer.shown.unwrap_or(false);
   }
   if answers.len() >= MAX_ANSWERS {
      answers.clear();
   }
   let shown = answers.get(&key).and_then(|answer| answer.shown);
   answers.insert(key, Answer {
      shown,
      at: now,
      asking: true,
   });
   drop(answers);
   let _ = worker().send(Job::Ask(Press {
      button: button.id,
      owner: button.owner,
      message,
   }));
   shown.unwrap_or(false)
}

fn answered(press: Press, shown: bool) {
   let changed = {
      let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(answer) = answers.get_mut(&(press.button, press.message)) else {
         return;
      };
      let changed = answer.shown != Some(shown);
      answer.shown = Some(shown);
      answer.at = Instant::now();
      answer.asking = false;
      drop(answers);
      changed
   };
   if changed {
      crate::accessories::invalidate_discord_windows();
   }
}

fn forget_answers(button: u64) {
   ANSWERS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|&(id, _), _| id != button);
}

#[derive(Clone, Copy)]
enum Job {
   Ask(Press),
   Press(Press),
}

/// The message's JSON as the row or menu last read it, else its ids, and its
/// channel: the JSON's, else the channel whose message box was drawn last.
fn message_of(message: u64) -> (String, u64) {
   let json = crate::context_menu::menu_message(message)
      .or_else(|| crate::rows::json(message).map(|json| json.to_string()));
   let channel = json
      .as_deref()
      .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
      .and_then(|value| {
         match value.get("channel_id")? {
            serde_json::Value::String(id) => id.parse().ok(),
            serde_json::Value::Number(id) => id.as_u64(),
            _ => None,
         }
      })
      .or_else(crate::composer::input::drawn_channel)
      .unwrap_or(0);
   let json = json.unwrap_or_else(|| {
      #[derive(serde::Serialize)]
      struct Ids {
         id:         String,
         channel_id: String,
      }
      serde_json::to_string(&Ids {
         id:         message.to_string(),
         channel_id: channel.to_string(),
      })
      .unwrap_or_default()
   });
   (json, channel)
}

fn worker() -> &'static mpsc::Sender<Job> {
   static WORKER: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
   WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<Job>();
      let spawned = std::thread::Builder::new()
         .name("sunbird-hover-bar".to_owned())
         .spawn(move || {
            while let Ok(job) = rx.recv() {
               let _ = panic::catch_unwind(AssertUnwindSafe(|| run(job)));
            }
         });
      if let Err(err) = spawned {
         log::error!("hover bar: no worker thread: {err}");
      }
      tx
   })
}

fn run(job: Job) {
   match job {
      Job::Ask(press) => {
         let (json, channel) = message_of(press.message);
         let shown = match press.owner {
            Owner::Native => Some(crate::file_download::shows(&json)),
            Owner::Wasm => phoenix_runtime::wasm_action_asked(press.button, &json),
            Owner::Js => {
               phoenix_runtime::engine().map(|engine| {
                  crate::js::ui::hover_button_visible(&engine, press.button, press.message, channel)
               })
            },
         };
         answered(press, shown.unwrap_or(false));
      },
      Job::Press(press) => {
         let (json, channel) = message_of(press.message);
         match press.owner {
            Owner::Native => crate::file_download::pressed(&json),
            Owner::Wasm => phoenix_runtime::wasm_action_press(press.button, None, &json),
            Owner::Js => {
               if let Some(engine) = phoenix_runtime::engine() {
                  crate::js::ui::press_hover_button(&engine, press.button, press.message, channel);
               }
            },
         }
      },
   }
}
