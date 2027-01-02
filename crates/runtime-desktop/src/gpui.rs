//! Native GPUI / Mana widget bindings for Desktop Phoenix User Settings.
//!
//! Resolves `Discord.exe`'s own compiled GPUI (`Div`, `StyleRefinement`,
//! `AnyElement`, `SharedString`) and Mana (`Switch`, `Button`, `TextBlock`,
//! `ActionRow`) builders from unique string anchors during [`crate::prepare`] —
//! no hardcoded addresses and no webview overlay. All controls render natively
//! inside Discord's GPUI render tree with native sidebar pages, rounded
//! bordered cards, collapsible plugin settings dropdowns, and native select
//! dropdowns.

use std::{
   cell::Cell,
   collections::{
      HashMap,
      HashSet,
   },
   ffi::c_void,
   mem::MaybeUninit,
   ptr,
   slice,
   str,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_runtime::{
   DecorationHit,
   notices::{
      self,
      LICENSES,
   },
   plugin_list::matches_query,
   plugin_shelf::Show,
   update::{
      self,
      Listed,
   },
};
use phoenix_sigs::{
   layout,
   locate::{
      self,
      gpui::Gpui,
      gpui_layout::{
         GpuiLayout,
         StyleOffsets,
         TextLine,
      },
      modal::ListenerPush,
      select,
      svg::{
         SvgBuilders,
         svg_builders,
      },
      vec_push::VecPush,
   },
};

mod catalog;
mod changelog;
mod chrome;
mod equicord_tab;
mod general;
pub mod hosted;
mod markup;
mod page;
pub mod plugin_page;
pub mod plugins;
pub mod themes;
mod ui_elements;

pub use markup::VersionLook;
pub use equicord_tab::turn_off_failed as turn_off_failed_equicord;

use crate::{
   modal::{
      ModalButton,
      ModalSection,
      PageModalSpec,
   },
   sret_wrap,
};

/// `gpui::SharedString` (24 bytes): tag `0x18` is `Static(&'static str)` and
/// `0x19` is `Arc<str>`, the `ArcInner` at `ptr` with the bytes at `+0x10`.
/// A smaller tag is the length of up to 23 bytes stored inline after it.
/// Not `Copy`: a heap one must reach Discord exactly once, which drops it.
#[repr(C)]
pub struct SharedString {
   pub tag: u8,
   _pad:    [u8; 7],
   pub ptr: *const u8,
   pub len: usize,
}

impl SharedString {
   /// `Static(&'static str)` discriminant.
   pub const STATIC: u8 = 0x18;
   /// `Arc<str>` discriminant.
   pub const ARC: u8 = 0x19;

   pub const fn from_static(s: &'static str) -> Self {
      Self {
         tag:  Self::STATIC,
         _pad: [0; 7],
         ptr:  s.as_ptr(),
         len:  s.len(),
      }
   }

   /// Where the text of the `SharedString` at `at` lies, read without
   /// touching the text: inline after its tag, a static's own, or an
   /// `Arc<str>`'s after its two counts. `None` for a tag no `SharedString`
   /// has, or a null or misaligned pointer.
   ///
   /// # Safety
   /// `at` is readable for a `SharedString`'s 24 bytes, aligned or not.
   pub unsafe fn text_at(at: *const u8) -> Option<(*const u8, usize)> {
      // SAFETY: the caller's 24 readable bytes; a copy owns nothing to drop.
      let string = unsafe { at.cast::<Self>().read_unaligned() };
      match string.tag {
         len @ 0..Self::STATIC => Some((at.wrapping_add(1), len.into())),
         Self::STATIC if !string.ptr.is_null() => Some((string.ptr, string.len)),
         Self::ARC if !string.ptr.is_null() && string.ptr.addr().is_multiple_of(8) => {
            Some((string.ptr.wrapping_add(16), string.len))
         },
         _ => None,
      }
   }

   /// An `Arc<str>` on Discord's heap, which Discord frees with the element
   /// it moves into. Interned only before the builders resolve.
   pub fn from_str(s: &str) -> Self {
      let Some(sym) = SYMBOLS.get() else {
         return Self::from_static(intern(s));
      };
      // SAFETY: Discord's own allocator, with the layout `Arc<str>`'s drop
      // frees: two counts, then the bytes, padded to 8.
      let inner = unsafe { (sym.alloc_or_oom)(8, (16 + s.len()).next_multiple_of(8)) };
      if inner.is_null() {
         return Self::from_static(intern(s));
      }
      // SAFETY: `inner` holds `16 + s.len()` bytes, aligned to 8.
      unsafe {
         inner.cast::<[usize; 2]>().write_unaligned([1, 1]);
         ptr::copy_nonoverlapping(s.as_ptr(), inner.add(16), s.len());
      }
      Self {
         tag:  Self::ARC,
         _pad: [0; 7],
         ptr:  inner.cast_const(),
         len:  s.len(),
      }
   }
}

/// Process-lifetime strings for element IDs and badge URLs, which Discord
/// borrows as `&'static str`. Only bounded sets of strings belong here.
static INTERNED: LazyLock<Mutex<HashSet<&'static str>>> =
   LazyLock::new(|| Mutex::new(HashSet::new()));

pub fn intern_str(s: &str) -> &'static str {
   intern(s)
}

/// What [`intern_str`] gave out for `s`, which this never keeps itself.
pub fn interned_str(s: &str) -> Option<&'static str> {
   INTERNED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(s)
      .copied()
}

/// Whether `len` bytes at `ptr` are a string [`intern_str`] gave out.
pub fn interned(ptr: *const u8, len: usize) -> bool {
   INTERNED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .any(|text| text.as_ptr() == ptr && text.len() == len)
}

fn intern(s: &str) -> &'static str {
   let mut set = INTERNED.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(&existing) = set.get(s) {
      return existing;
   }
   let leaked: &'static str = Box::leak(s.to_owned().into_boxed_str());
   set.insert(leaked);
   leaked
}

/// A zeroed buffer at least as large as the Discord struct built in it, whose
/// size is decoded at startup and checked against `N` by `sigs`.
#[repr(C, align(16))]
pub struct Scratch<const N: usize>([u8; N]);

impl<const N: usize> Scratch<N> {
   pub const fn zeroed() -> Self {
      Self([0; N])
   }

   pub const fn as_ptr(&self) -> *const u8 {
      self.0.as_ptr()
   }

   pub const fn bytes(&self) -> &[u8; N] {
      &self.0
   }

   pub const fn as_mut_ptr(&mut self) -> *mut u8 {
      self.0.as_mut_ptr()
   }

   /// Writes `value` at `at`, or nothing if it would not fit.
   pub fn put<T>(&mut self, at: usize, value: T) {
      if at + size_of::<T>() <= N {
         // SAFETY: in bounds of `self.0`, checked above.
         unsafe {
            self
               .0
               .as_mut_ptr()
               .add(at)
               .cast::<T>()
               .write_unaligned(value);
         }
      }
   }
}

type PushFn = unsafe extern "C" fn(*mut c_void, *mut u8);
type GrowFn = unsafe extern "C" fn(*mut c_void);

/// Appends to one of Discord's `Vec<T>`s the way its builder does.
#[derive(Clone, Copy)]
pub enum VecPusher {
   Function(PushFn),
   Inline { grow: GrowFn, size: usize },
}

impl VecPusher {
   /// # Safety
   ///
   /// `found` was located in the running image.
   pub unsafe fn new(found: VecPush) -> Self {
      // SAFETY: the caller's; both are functions of these ABIs in the image.
      unsafe {
         match found {
            VecPush::Function { push, .. } => {
               Self::Function(std::mem::transmute::<usize, PushFn>(push))
            },
            VecPush::Inline { grow, size } => {
               Self::Inline {
                  grow: std::mem::transmute::<usize, GrowFn>(grow),
                  size,
               }
            },
         }
      }
   }

   /// Moves the item at `item` onto the end of `vec`.
   ///
   /// # Safety
   ///
   /// `vec` is a live `Vec` of the located push's items, and `item` holds one.
   pub unsafe fn push(self, vec: *mut c_void, item: *mut u8) {
      match self {
         // SAFETY: the caller's.
         Self::Function(push) => unsafe { push(vec, item) },
         Self::Inline { grow, size } => {
            let raw = vec.cast::<crate::discord::RawVec>();
            // SAFETY: `vec` is a live `[cap, ptr, len]` `Vec` of `size`-byte
            // items, and after `grow_one` it has room past `len`.
            unsafe {
               if (*raw).len == (*raw).cap {
                  grow(vec);
               }
               ptr::copy_nonoverlapping(item, (*raw).ptr.add((*raw).len * size), size);
               (*raw).len += 1;
            }
         },
      }
   }
}

type ListenerPushFn = unsafe extern "C" fn(*mut c_void, *mut u8, *const RcFnVtbl);

/// Appends the boxed listener `(data, vtable)` to one of an `Interactivity`'s
/// `Vec<Box<dyn ..>>`s the way Discord's own listener setters do.
///
/// # Safety
///
/// `push` was located in the running image for this kind of `Vec`, `vec` is
/// one live, and `vtable` takes `data` as its `self`.
pub unsafe fn push_listener(
   push: ListenerPush,
   vec: *mut c_void,
   data: *mut u8,
   vtable: *const RcFnVtbl,
) {
   match push {
      // SAFETY: the caller's; `push(vec, data, vtable)` moves the box in.
      ListenerPush::Call(push) => unsafe {
         std::mem::transmute::<usize, ListenerPushFn>(push)(vec, data, vtable);
      },
      ListenerPush::Grow(grow) => {
         let mut boxed = [data as usize, vtable as usize];
         // SAFETY: the caller's; the `Vec` holds two-word boxes and `grow`
         // is its `grow_one`.
         unsafe {
            VecPusher::new(VecPush::Inline {
               grow,
               size: size_of_val(&boxed),
            })
            .push(vec, boxed.as_mut_ptr().cast());
         }
      },
   }
}

/// Whether `vec` reads as the `Vec` of two-word boxes a push extends: no more
/// items than room, a capacity whose bytes fit an allocation, and a buffer
/// aligned for them (dangling while it holds none). A push past a capacity it
/// trusts writes outside the buffer.
pub fn holds_listeners(vec: *const u8) -> bool {
   // SAFETY: `vec` points into the live `Interactivity` the caller read it
   // from, at a `[cap, ptr, len]` the locator found there.
   unsafe { holds_items(vec, 2 * size_of::<usize>()) }
}

/// Whether `vec` reads as a `Vec` of `size`-byte items, as
/// [`holds_listeners`] says for its boxes.
///
/// # Safety
///
/// `vec` points at three readable words.
pub unsafe fn holds_items(vec: *const u8, size: usize) -> bool {
   // SAFETY: the caller's.
   let held = unsafe { vec.cast::<crate::discord::RawVec>().read_unaligned() };
   held.len <= held.cap
      && held
         .cap
         .checked_mul(size)
         .is_some_and(|bytes| isize::try_from(bytes).is_ok())
      && !held.ptr.is_null()
      && held.ptr.addr().is_multiple_of(align_of::<usize>())
}

pub type RawDiv = Scratch<{ layout::DIV_CAP }>;
type RawSwitch = Scratch<{ layout::SCRATCH_CAP }>;
/// A GPUI `ElementId`, 0x28 bytes, padded to [`Scratch`]'s alignment.
pub type ElementIdBuf = Scratch<0x30>;
pub type RawButton = Scratch<{ layout::SCRATCH_CAP }>;

#[repr(C, align(8))]
pub struct RawAnyElement([u8; layout::ANY_ELEMENT]);

#[cfg(arm64_desktop)]
impl RawAnyElement {
   pub const fn zeroed() -> Self {
      Self([0; layout::ANY_ELEMENT])
   }
}

#[repr(C)]
pub struct RcInner {
   strong:    usize,
   weak:      usize,
   action_id: u64,
}

impl RcInner {
   /// Where an `Rc`'s value starts, up to sixteen bytes' alignment.
   #[cfg(x86_desktop)]
   pub const VALUE: usize = std::mem::offset_of!(Self, action_id);
}

/// An `Rc<u64>` whose counts never reach zero, so Discord never frees it:
/// for when Discord's allocator isn't located (macOS, whose Rust heap may be
/// its own malloc zone). Leaks 24 bytes.
pub fn pinned_rc_u64(value: u64) -> *mut RcInner {
   Box::into_raw(Box::new(RcInner {
      strong:    usize::MAX / 4,
      weak:      usize::MAX / 4,
      action_id: value,
   }))
}

#[repr(C)]
pub struct RcFnVtbl {
   pub drop_in_place: *const c_void,
   pub size:          usize,
   pub align:         usize,
   pub call_once:     *const c_void,
   pub call_mut:      *const c_void,
   pub call:          *const c_void,
   pub extra:         *const c_void,
}

impl RcFnVtbl {
   /// A closure over `size` bytes aligned to `align` that GPUI copies into its
   /// `Rc` and never drops, called through `call` in every `Fn*` slot.
   pub const fn sized(call: *const c_void, size: usize, align: usize) -> Self {
      Self {
         drop_in_place: ptr::null(),
         size,
         align,
         call_once: call,
         call_mut: call,
         call,
         extra: ptr::null(),
      }
   }

   /// A closure over one `u64`, like an action id.
   pub const fn for_u64(call: *const c_void) -> Self {
      Self::sized(call, size_of::<u64>(), align_of::<u64>())
   }

   /// A zero-sized closure, whose data pointer GPUI never reads or frees.
   pub const fn zst(call: *const c_void) -> Self {
      Self {
         drop_in_place: noop_drop as *const c_void,
         ..Self::sized(call, 0, 1)
      }
   }
}

// SAFETY: vtables contain only function pointers and plain integers.
unsafe impl Sync for RcFnVtbl {}
// SAFETY: as above, nothing in it is tied to a thread.
unsafe impl Send for RcFnVtbl {}

static SWITCH_FN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(switch_callback as *const c_void);
static BUTTON_FN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(button_callback as *const c_void);
static SELECT_FN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(select_callback as *const c_void);

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum BtnVariant {
   Primary         = 0,
   Secondary       = 1,
   /// Solid red, where `Critical` is only tinted.
   CriticalPrimary = 2,
   Critical        = 3,
   /// Green.
   Active          = 4,
   OverlayPrimary  = 5,
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum BtnSize {
   Small  = 1,
   Medium = 2,
}

/// Encodes `Some(Length::Definite(DefiniteLength::Fraction(1.0)))` (`w_full` /
/// `h_full`) in GPUI's `StyleRefinement`.
pub const W_FULL: u64 = 0x3F80_0000_0000_0002;

/// Encodes `Some(Length::Auto)`.
pub const LENGTH_AUTO: u64 = 0xFFFF_FFFF;
/// The tag [`LENGTH_AUTO`] is written with.
pub const LENGTH_AUTO_TAG: u32 = 0xFFFF_FFFF;

/// `Option<Display>`'s `None` variant of taffy's `Display { Block, Flex, Grid,
/// None }`.
pub const DISPLAY_NONE: u8 = 3;
/// GPUI's `Display::Flex`.
pub const DISPLAY_FLEX: u8 = 1;

/// Encodes `Some(AbsoluteLength::Pixels(px))` in GPUI's `StyleRefinement`.
pub fn gpui_px(px: f32) -> u64 {
   u64::from(px.to_bits()) << 32
}

/// Encodes `Some(AbsoluteLength::Rems(rems))`, which follows the window's rem
/// size and so Discord's zoom, as its own chat bar icons do.
pub fn gpui_rems(rems: f32) -> u64 {
   (u64::from(rems.to_bits()) << 32) | 1
}

/// `px` at Discord's 100% zoom, where a rem is 16px, as rems that follow the
/// zoom like Discord's own message text.
pub fn zoomed(px: f32) -> u64 {
   gpui_rems(px / 16.0)
}

/// `px` at Discord's zoom alone. Outside its settings pages, rems carry the
/// chat font size too, which its own dialogs and server list leave out.
pub fn at_zoom(px: f32) -> u64 {
   gpui_px(crate::headers::zoom_px(px))
}

/// Encodes `Some(Length::Definite(DefiniteLength::Fraction(f)))`, a share of
/// the parent like [`W_FULL`].
pub fn fraction(f: f32) -> u64 {
   (u64::from(f.to_bits()) << 32) | 2
}

/// `CursorStyle::PointingHand`.
pub const CURSOR_POINTING_HAND: u8 = 5;
/// `Position::Absolute`.
pub const POSITION_ABSOLUTE: u8 = 1;

/// A press on a plain element made clickable by [`Builder::clickable`]. It is
/// zero-sized, so the action's id plus one rides in its data pointer, which
/// GPUI never reads or frees.
static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(element_press as *const c_void);

pub const unsafe extern "C" fn noop_drop(_data: *mut u8) {}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn element_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE
         && crate::modal::hovered(hitbox, window)
         && let Some(action) = lookup_action((data as u64).wrapping_sub(1))
      {
         run(action, window.cast_mut().cast(), app.cast());
         crate::settings::refresh();
      }
   });
}
type DivNewFn = unsafe extern "C" fn(*mut RawDiv, *const c_void) -> *mut RawDiv;
type DivMutFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv) -> *mut RawDiv;
type DivStyleMutFn = unsafe extern "C" fn(*mut RawDiv) -> *mut u8;
type DivChildDivFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *mut RawDiv) -> *mut RawDiv;
type DivChildBtnFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *mut RawButton) -> *mut RawDiv;
type DivIntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut RawDiv) -> *mut RawAnyElement;
type DivPushAnyFn = unsafe extern "C" fn(*mut c_void, *mut RawAnyElement);
type StrIntoAnyFn =
   unsafe extern "C" fn(*mut RawAnyElement, *mut SharedString) -> *mut RawAnyElement;
type TextBlockFn =
   unsafe extern "C" fn(*mut RawDiv, *const SharedString, *const SharedString) -> *mut RawDiv;
type SwitchNewFn = unsafe extern "C" fn(*mut RawSwitch, *const u8, usize, u8) -> *mut RawSwitch;
type SwitchIntoDivFn = unsafe extern "C" fn(*mut RawDiv, *mut RawSwitch) -> *mut RawDiv;
type ButtonNewFn =
   unsafe extern "C" fn(*mut RawButton, *const u8, usize, *const SharedString) -> *mut RawButton;
type ActionRowFn = unsafe extern "C" fn(
   *mut RawDiv,
   *const SharedString,
   *const SharedString,
   *mut RawButton,
) -> *mut RawDiv;
/// Discord's `alloc_or_oom(align: usize, size: usize) -> *mut u8`.
pub type AllocOrOomFn = unsafe extern "C" fn(usize, usize) -> *mut u8;
#[cfg(x86_desktop)]
type StyleDefaultFn = unsafe extern "C" fn(*mut u8) -> *mut u8;

struct GpuiSymbols {
   caller_loc:       *const c_void,
   div_new:          DivNewFn,
   div_flex:         DivMutFn,
   div_flex_col:     DivMutFn,
   div_style_mut:    DivStyleMutFn,
   div_child_div:    DivChildDivFn,
   div_child_button: DivChildBtnFn,
   div_into_any:     DivIntoAnyFn,
   /// Raw Discord address of `Div::into_any_element` (before `sret_caller`
   /// wrapping on arm64), for sibling locators like `crate::modal`.
   div_into_any_raw: usize,
   div_push_any:     Option<DivPushAnyFn>,
   str_into_any:     Option<StrIntoAnyFn>,
   text_block:       TextBlockFn,
   switch_new:       SwitchNewFn,
   switch_into_div:  SwitchIntoDivFn,
   button_new:       ButtonNewFn,
   action_row:       ActionRowFn,
   alloc_or_oom:     AllocOrOomFn,
   /// The hover box's slot and `StyleRefinement::default`, where not
   /// inlined.
   #[cfg(x86_desktop)]
   hover_style:      Option<(usize, Option<StyleDefaultFn>)>,
   layout:           GpuiLayout,
}

// SAFETY: function pointers and static `.rdata` `Location` pointer in
// `Discord.exe`.
unsafe impl Send for GpuiSymbols {}
unsafe impl Sync for GpuiSymbols {}

static SYMBOLS: OnceLock<GpuiSymbols> = OnceLock::new();

// ---------------------------------------------------------------------------
// Interactive UI state (tabs, filters, collapsible dropdowns, open selects)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
   Plugins,
   Themes,
   Catalog,
   Equicord,
   General,
   Updater,
   Changelog,
}

impl Tab {
   pub(crate) const ALL: [Self; 7] = [
      Self::General,
      Self::Plugins,
      Self::Themes,
      Self::Catalog,
      Self::Equicord,
      Self::Updater,
      Self::Changelog,
   ];

   pub(crate) const fn title(self) -> &'static str {
      match self {
         Self::General => "Cindercord",
         Self::Plugins => "Plugins",
         Self::Themes => "Themes",
         Self::Catalog => "Plugin Catalog",
         Self::Equicord => "Equicord",
         Self::Updater => "Updater",
         Self::Changelog => "Changelog",
      }
   }

   /// Safe mode leaves the saved theme off for this session.
   pub(crate) fn shown(self) -> bool {
      self != Self::Themes || !phoenix_runtime::safe_mode()
   }

   /// The tab, or General in place of one that is hidden.
   fn or_general(self) -> Self {
      if self.shown() { self } else { Self::General }
   }

   pub(crate) const fn id(self) -> &'static str {
      match self {
         Self::General => "sunbird-settings",
         Self::Plugins => "sunbird-plugins",
         Self::Themes => "sunbird-themes",
         Self::Catalog => "sunbird-catalog",
         Self::Equicord => "sunbird-equicord",
         Self::Updater => "sunbird-updater",
         Self::Changelog => "sunbird-changelog",
      }
   }
}

pub fn selected_tab() -> Tab {
   UI_STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .tab
      .or_general()
}

pub fn select_tab(tab: Tab) {
   UI_STATE.lock().unwrap_or_else(PoisonError::into_inner).tab = tab;
}

/// Which themes the Themes tab lists, as Equicord's filter offers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeFilter {
   All,
   Online,
   Local,
   Enabled,
   Disabled,
}

impl ThemeFilter {
   const ALL: [Self; 5] = [
      Self::All,
      Self::Online,
      Self::Local,
      Self::Enabled,
      Self::Disabled,
   ];

   const fn label(self) -> &'static str {
      match self {
         Self::All => "Show All",
         Self::Online => "Online Themes",
         Self::Local => "Local Themes",
         Self::Enabled => "Enabled",
         Self::Disabled => "Disabled",
      }
   }

   const fn keeps(self, online: bool, enabled: bool) -> bool {
      match self {
         Self::All => true,
         Self::Online => online,
         Self::Local => !online,
         Self::Enabled => enabled,
         Self::Disabled => !enabled,
      }
   }
}

#[derive(Clone)]
#[expect(
   clippy::struct_excessive_bools,
   reason = "each bool is one independent dropdown's open state"
)]
struct UiState {
   tab:                 Tab,
   filter:              Show,
   filter_open:         bool,
   /// The tags a plugin must all have to be listed.
   tags:                Vec<&'static str>,
   tags_open:           bool,
   theme_filter:        ThemeFilter,
   theme_filter_open:   bool,
   catalog_filter:      Option<CatalogGroup>,
   catalog_filter_open: bool,
   catalog_installed:   Installed,
   #[cfg(any(windows, target_os = "linux"))]
   manifest_open:       bool,
}


/// Whether the catalog lists the plugins that are already installed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Installed {
   Shown,
   Hidden,
}

/// The catalog's plugins by desktop support.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogGroup {
   Desktop,
   Partial,
   Other,
}

impl Default for UiState {
   fn default() -> Self {
      Self {
         tab:                 Tab::General,
         filter:              Show::All,
         filter_open:         false,
         tags:                Vec::new(),
         tags_open:           false,
         catalog_filter:      None,
         catalog_filter_open: false,
         catalog_installed:   Installed::Shown,
         theme_filter:        ThemeFilter::All,
         theme_filter_open:   false,
         #[cfg(any(windows, target_os = "linux"))]
         manifest_open:       false,
      }
   }
}

static UI_STATE: LazyLock<Mutex<UiState>> = LazyLock::new(|| Mutex::new(UiState::default()));

/// Turns every plugin in `names` this platform can run on or off.
fn set_plugins(names: &[String], on: bool) {
   for plugin in phoenix_runtime::plugins() {
      if names.contains(&plugin.name)
         && plugin.state.supported()
         && plugin.state.is_on() != on
         && !phoenix_runtime::is_api_plugin(&plugin.name)
      {
         phoenix_runtime::set_enabled(&plugin.name, on);
      }
   }
   crate::modal::force_redraw();
}

#[derive(Clone)]
enum Action {
   SetTab(Tab),
   SetFilter(Show),
   ToggleFilterMenu,
   /// Ticks or unticks a tag the Plugins tab filters by.
   ToggleTag(&'static str),
   ToggleTagMenu,
   CloseTagMenu,
   /// Opens the window that hides plugins' buttons.
   OpenUiElements,
   SetCatalogFilter(Option<CatalogGroup>),
   ToggleCatalogFilterMenu,
   /// The catalog's Hide Installed tick box, with what a press sets.
   SetCatalogInstalled(Installed),
   OpenPlugin(String),
   ToggleStaff,
   ToggleDeveloperMode,
   SetStartupSetting(fn(&mut crate::config::LauncherConfig, bool)),
   SetTrayIcon,
   SetWideComposer,
   SetThemeUpdates,
   /// The Prerelease Channel switch, which `channel_gate` may hold back.
   SetPrerelease,
   ChannelStep(ChannelStep),
   ReloadAll,
   /// Enable All, with the names of the plugins listed.
   EnablePlugins(Arc<[String]>),
   /// Turns every plugin off once the user confirms it.
   AskDisableAll,
   OpenDevTools,
   OpenRepo,
   OpenLicenses,
   CheckUpdates,
   ApplyUpdates,
   RestartSunbird,
   RestartWithoutPlugins,
   /// Asks for a PNG to show as the app's icon.
   ChooseAppIcon,
   /// Goes back to the install's own icon, or to Discord's.
   ResetAppIcon(crate::config::AppIcon),
   #[cfg(any(windows, target_os = "linux"))]
   DiscordUpdate(DiscordStep),
   RefreshCatalog,
   TogglePlugin(String),
   EditPluginCode(String),
   OpenInstallUrl,
   InstallFromFile,
   ExportPlugins,
   ImportPlugins,
   InstallCatalog(String),
   /// A plugin a repository lists: the repository's index URL and the name.
   InstallFromRepo(String, String),
   AddRepository,
   RemoveRepository(String),
   ToggleTheme(String),
   ImportThemeFile,
   ImportThemeUrl,
   DeleteTheme(String),
   /// Opens a theme's file in the system's text editor.
   EditTheme(String),
   /// Opens a theme's `@param` settings.
   ThemeSettings(String),
   ToggleIconPack(String),
   /// Opens an icon pack's settings.
   OpenIconPack(String),
   /// Uninstalls an icon pack.
   DeleteIconPack(String),
   OpenThemesFolder,
   SetThemeFilter(ThemeFilter),
   ToggleThemeFilterMenu,
   /// Pins a theme to the top of the list, or unpins it.
   PinTheme(String),
   /// Shows a theme's file in the file manager.
   RevealTheme(String),
   /// Opens a theme's website or Discord invite in the browser.
   OpenThemeLink(String),
   OpenPluginsFolder,
   EquicordFilter(equicord_tab::Filter),
   EquicordFilterMenu,
   EquicordRefresh,
   /// Installs the plugins switched on in the Electron mods on this PC.
   EquicordBringOver,
   /// Install, update or "Try anyway" on an Equicord card, by plugin name.
   EquicordInstall(String),
   EquicordRemove(String),
   EquicordToggle(String),
   /// The label of a running build; pressing it does nothing.
   EquicordBusy,
   /// A native `Select`'s options, picked by index.
   Choose(Vec<Self>),
}

/// What the channel switch's prompt buttons do.
#[derive(Clone, Copy)]
enum ChannelStep {
   Download,
   Cancel,
}

/// What the Discord row's button does.
#[cfg(any(windows, target_os = "linux"))]
#[derive(Clone, Copy)]
enum DiscordStep {
   Check,
   Download,
   Cancel,
   Restart,
   RefreshManifests,
   SelectManifest(usize),
   ToggleManifestMenu,
   InstallSelected,
   CustomManifest,
}

static ACTIONS: LazyLock<Mutex<Vec<Action>>> = LazyLock::new(|| Mutex::new(Vec::new()));

fn register_action(action: Action) -> u64 {
   let mut list = ACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
   let id = list.len() as u64;
   list.push(action);
   id
}

fn lookup_action(id: u64) -> Option<Action> {
   let list = ACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
   usize::try_from(id)
      .ok()
      .and_then(|idx| list.get(idx).cloned())
}

/// Rust ABI like the `Fn::call` slot it fills: on Linux `extern "C"` would
/// assume the caller widened `checked`, which Rust callers do not.
unsafe fn switch_callback(
   self_ptr: *const u64,
   checked: u8,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if self_ptr.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to `RcInner.action_id` inside our `Rc<dyn
      // Fn>`.
      let id = unsafe { *self_ptr };
      let on = checked != 0;
      let Some(action) = lookup_action(id) else {
         return;
      };
      match action {
         Action::ToggleStaff => phoenix_runtime::set_staff_enabled(on),
         Action::ToggleDeveloperMode => {
            if on {
               general::confirm_developer_mode();
            } else {
               crate::config::update(|config| config.developer_mode = false);
               std::thread::spawn(crate::config::save_or_report);
               log::info!("sunbird developer mode disabled");
            }
            crate::settings::refresh();
         },
         Action::SetStartupSetting(set) => {
            crate::config::update(|config| set(config, on));
            // The login entry is the registry or a file, so it is written off
            // Discord's UI thread.
            std::thread::spawn(crate::config::save_or_report);
            // The channel switch shows a restart row once it differs.
            crate::settings::refresh();
         },
         Action::SetThemeUpdates => {
            crate::config::update(|config| config.update_themes = on);
            std::thread::spawn(crate::config::save_switch_or_report);
            crate::settings::refresh();
         },
         Action::SetWideComposer => {
            crate::config::update(|config| config.wide_composer = on);
            std::thread::spawn(crate::config::save_switch_or_report);
            crate::composer::room::refresh();
            crate::settings::refresh();
         },
         Action::SetTrayIcon => {
            crate::config::update(|config| config.tray_icon = on);
            std::thread::spawn(crate::config::save_switch_or_report);
            phoenix_ui_desktop::set_tray_icon(on);
            crate::settings::refresh();
         },
         Action::SetPrerelease => {
            crate::channel_gate::request(if on {
               phoenix_runtime::update::Channel::Prerelease
            } else {
               phoenix_runtime::update::Channel::Stable
            });
            // Redrawn either way, so a held-back switch shows off again.
            crate::settings::refresh();
         },
         Action::TogglePlugin(name) => phoenix_runtime::set_enabled(&name, on),
         Action::EquicordToggle(name) => equicord_tab::toggle(name, on),
         Action::ToggleTheme(file) => themes::toggle(file, on),
         Action::ToggleIconPack(folder) => themes::toggle_icon_pack(folder, on),
         Action::SetCatalogInstalled(_) => {
            UI_STATE
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .catalog_installed = if on {
               Installed::Hidden
            } else {
               Installed::Shown
            };
            crate::settings::refresh();
         },
         _ => {},
      }
   });
}

/// A native `Select`'s `on_change(&self, &value, window, app)`, its value
/// the picked option's index.
unsafe fn select_callback(
   self_ptr: *const u64,
   value: *const SharedString,
   window: *mut c_void,
   app: *mut c_void,
) {
   if self_ptr.is_null() || value.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to `RcInner.action_id`, and `value` is the
      // `SharedString` Discord lends for this call.
      let (id, value) = unsafe { (*self_ptr, shared_str(value)) };
      let Some(Action::Choose(options)) = lookup_action(id) else {
         return;
      };
      if let Some(pick) = value.and_then(|at| options.get(at.parse::<usize>().ok()?).cloned()) {
         run(pick, window, app);
      }
   });
}

unsafe extern "C" fn button_callback(
   self_ptr: *const u64,
   _event: *const c_void,
   window: *mut c_void,
   app: *mut c_void,
) {
   if self_ptr.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to `RcInner.action_id` inside our `Rc<dyn
      // Fn>`.
      let id = unsafe { *self_ptr };
      if let Some(action) = lookup_action(id) {
         run(action, window, app);
      }
   });
}

/// Runs a pressed button's or element's action. `window` and `app` are the
/// live GPUI handles from the callback; actions that do not open a page or
/// touch GPUI pass null for both.
#[expect(clippy::too_many_lines, reason = "one arm per action")]
fn run(action: Action, window: *mut c_void, app: *mut c_void) {
   let _ = std::panic::catch_unwind(move || {
      match action {
         Action::SetTab(tab) => {
            select_tab(tab);
            crate::settings::back_to_top();
         },
         Action::SetFilter(filter) => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            ui.filter = filter;
            ui.filter_open = false;
         },
         Action::ToggleFilterMenu => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            ui.filter_open = !ui.filter_open;
         },
         Action::ToggleTag(tag) => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(at) = ui.tags.iter().position(|&held| held == tag) {
               ui.tags.remove(at);
            } else {
               ui.tags.push(tag);
               ui.tags.sort_unstable();
            }
         },
         Action::ToggleTagMenu => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            ui.tags_open = !ui.tags_open;
         },
         Action::CloseTagMenu => {
            UI_STATE
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .tags_open = false;
         },
         Action::SetThemeFilter(filter) => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            ui.theme_filter = filter;
            ui.theme_filter_open = false;
         },
         Action::ToggleThemeFilterMenu => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            ui.theme_filter_open = !ui.theme_filter_open;
         },
         Action::SetCatalogFilter(group) => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            ui.catalog_filter = group;
            ui.catalog_filter_open = false;
         },
         Action::ToggleCatalogFilterMenu => {
            let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
            ui.catalog_filter_open = !ui.catalog_filter_open;
         },
         Action::SetCatalogInstalled(installed) => {
            UI_STATE
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .catalog_installed = installed;
         },
         Action::OpenPlugin(name) => plugin_page::open(&name, window, app),
         Action::ReloadAll => phoenix_runtime::reload_all(),
         Action::EnablePlugins(names) => set_plugins(&names, true),
         Action::AskDisableAll => plugins::ask_disable_all(),
         Action::OpenUiElements => ui_elements::open(),
         Action::OpenDevTools => phoenix_ui_desktop::open_devtools(),
         Action::OpenRepo => {
            if let Err(err) = phoenix_ui_desktop::open_url(update::SITE) {
               log::warn!("cindercord: open {}: {err}", update::SITE);
            }
         },
         Action::OpenLicenses => open_notices(),
         Action::ChannelStep(ChannelStep::Download) => crate::channel_gate::download(),
         Action::ChannelStep(ChannelStep::Cancel) => crate::channel_gate::cancel(),
         Action::CheckUpdates => update::check_now(),
         Action::ApplyUpdates => {
            crate::notices::dismiss_update();
            update::apply();
         },
         Action::RestartSunbird => crate::restart_after_update(),
         // Restarting exits the process, so it runs off Discord's UI thread.
         Action::RestartWithoutPlugins => {
            std::thread::spawn(crate::safe_mode::restart_without_plugins);
         },
         Action::ChooseAppIcon => crate::app_icon::choose(),
         Action::ResetAppIcon(to) => crate::app_icon::reset(to),
         #[cfg(any(windows, target_os = "linux"))]
         Action::DiscordUpdate(step) => general::run_discord_step(step),
         Action::RefreshCatalog => {
            update::fetch_catalog();
            phoenix_runtime::repos::fetch_all(true);
         },
         Action::AddRepository => open_add_repository(),
         Action::RemoveRepository(url) => {
            if let Err(err) = phoenix_runtime::repos::remove(&url) {
               log::warn!("sunbird settings: remove repository {url}: {err}");
               phoenix_ui_desktop::toast(&format!("Could not remove repository: {err}"));
            }
         },
         Action::EquicordFilter(filter) => equicord_tab::set_filter(filter),
         Action::EquicordFilterMenu => equicord_tab::toggle_filter_menu(),
         Action::EquicordRefresh => equicord_tab::press_refresh(),
         Action::EquicordBringOver => equicord_tab::press_bring_over(),
         Action::EquicordInstall(plugin) => equicord_tab::press_install(&plugin),
         Action::EquicordRemove(plugin) => equicord_tab::press_remove(&plugin),
         Action::EditPluginCode(name) => {
            let Some(source) = phoenix_runtime::source(&name) else {
               phoenix_ui_desktop::toast(&format!("Could not read source for {name}"));
               return;
            };
            crate::modal::open_code_editor(name, source);
         },
         Action::OpenInstallUrl => {
            crate::modal::open_install_url();
         },
         Action::InstallFromFile => {
            std::thread::spawn(|| {
               let Some((file_name, bytes)) = phoenix_ui_desktop::pick_plugin_file() else {
                  return;
               };
               match phoenix_runtime::install_file(&file_name, bytes) {
                  Ok(installed) => {
                     log::info!("sunbird settings: {installed} from {file_name}");
                     phoenix_ui_desktop::toast(&installed.to_string());
                     crate::settings::refresh();
                  },
                  Err(err) => {
                     log::warn!("sunbird settings: install file {file_name}: {err}");
                     phoenix_ui_desktop::toast(&format!("Install failed: {err}"));
                  },
               }
            });
         },
         Action::ExportPlugins => plugins::export_list(),
         Action::ImportPlugins => {
            std::thread::spawn(plugins::import_list);
         },
         Action::ImportThemeFile => themes::import_file(),
         Action::ImportThemeUrl => themes::import_url(),
         Action::DeleteTheme(file) => themes::confirm_delete(&file),
         Action::EditTheme(file) => themes::edit(&file),
         Action::ThemeSettings(file) => themes::open_settings(file),
         Action::OpenIconPack(folder) => themes::open_icon_pack(&folder),
         Action::DeleteIconPack(folder) => themes::confirm_delete_icon_pack(&folder),
         Action::OpenThemesFolder => themes::open_folder(),
         Action::PinTheme(file) => themes::toggle_pin(file),
         Action::RevealTheme(file) => themes::reveal(file),
         Action::OpenThemeLink(url) => themes::open_link(&url),
         Action::OpenPluginsFolder => plugins::open_folder(),
         Action::InstallCatalog(name) => {
            std::thread::spawn(move || announce_install(&name, update::install_listed(&name)));
         },
         Action::InstallFromRepo(repo, name) => {
            std::thread::spawn(move || install_from_repo(&repo, &name));
         },
         _ => {},
      }
   });
}

/// Opens the NOTICE file, part by part, with a button per licence text.
fn open_notices() {
   let mut sections = notices::notice_parts()
      .into_iter()
      .map(|(heading, texts)| {
         ModalSection::Text {
            title: (!heading.is_empty()).then_some(heading),
            text:  texts.join("\n"),
         }
      })
      .collect::<Vec<_>>();
   sections.push(ModalSection::Buttons {
      title:   Some("Full license texts".to_owned()),
      buttons: LICENSES
         .iter()
         .enumerate()
         .map(|(index, license)| {
            ModalButton {
               label:    license.name.to_owned(),
               icon:     None,
               size:     None,
               danger:   false,
               primary:  false,
               look: None,
               on_press: Arc::new(move || open_license(index)),
            }
         })
         .collect(),
   });
   crate::modal::open_page(PageModalSpec {
      title: "Open-source licenses".to_owned(),
      sections,
      frames: Vec::new(),
   });
}

/// Opens licence `index` of [`LICENSES`], word for word and laid out as its
/// file is, with a way back to the list.
fn open_license(index: usize) {
   let Some(license) = LICENSES.get(index) else {
      return;
   };
   crate::modal::open_page(PageModalSpec {
      title:    license.name.to_owned(),
      sections: vec![
         ModalSection::Buttons {
            title:   None,
            buttons: vec![ModalButton {
               label:    "All licenses".to_owned(),
               icon:     None,
               size:     None,
               danger:   false,
               primary:  false,
               look: None,
               on_press: Arc::new(open_notices),
            }],
         },
         ModalSection::Code {
            title:     None,
            text:      license.text.to_owned(),
            monospace: true,
            highlight: false,
         },
      ],
      frames:   Vec::new(),
   });
}

/// Asks for a plugin repository to add to the catalog.
fn open_add_repository() {
   crate::modal::open_prompt(crate::modal::Prompt {
      title:     "Plugin repository: an https:// index URL or a GitHub owner/repo".to_owned(),
      submit:    "Add",
      on_submit: Arc::new(confirm_repository),
   });
}

/// Asks before adding repository `text`, since its plugins run with the
/// user's Discord session and nobody has checked them.
fn confirm_repository(text: String) {
   use crate::modal::{
      ModalButton,
      ModalSection,
      PageModalSpec,
   };

   let page_id = Arc::new(OnceLock::<u64>::new());
   let close_id = Arc::clone(&page_id);
   let body = format!(
      "Plugins from {text} run inside Discord as you: they can read your messages, send messages \
       and change your account. Cindercord does not review them.\n\nAdd it only if you trust \
       whoever runs it."
   );
   let id = crate::modal::open_page(PageModalSpec {
      title:    "Add this repository?".to_owned(),
      sections: vec![
         ModalSection::Text {
            title: Some("Unreviewed plugins".to_owned()),
            text:  body,
         },
         ModalSection::Footer(vec![ModalButton {
            label:    "Add Repository".to_owned(),
            icon:     None,
            size:     None,
            danger:   true,
            primary:  false,
            look: None,
            on_press: Arc::new(move || {
               if let Some(&id) = close_id.get() {
                  crate::modal::close_page(id);
               }
               let text = text.clone();
               std::thread::spawn(move || {
                  match phoenix_runtime::repos::add(&text) {
                     Ok(url) => {
                        let label = phoenix_runtime::repos::label(&url);
                        phoenix_ui_desktop::toast(&format!("Added repository {label}"));
                     },
                     Err(err) => {
                        log::warn!("sunbird settings: add repository: {err}");
                        phoenix_ui_desktop::toast(&format!("Could not add repository: {err}"));
                     },
                  }
               });
            }),
         }]),
      ],
      frames:   Vec::new(),
   });
   let _ = page_id.set(id);
}

/// Installs plugin `name` as repository `repo` last listed it.
fn install_from_repo(repo: &str, name: &str) {
   let Some(item) = phoenix_runtime::repos::find(repo, name) else {
      phoenix_ui_desktop::toast(&format!("{name} is no longer in that repository"));
      return;
   };
   announce_install(name, update::install_item(&item));
}

/// Logs and toasts how a catalog install of `name` went.
fn announce_install(
   name: &str,
   result: Result<phoenix_runtime::installer::Installed, phoenix_runtime::Error>,
) {
   match result {
      Ok(installed) => {
         log::info!("sunbird settings: {installed}");
         phoenix_ui_desktop::toast(&installed.to_string());
      },
      Err(err) => {
         log::warn!("sunbird settings: install {name}: {err}");
         phoenix_ui_desktop::toast(&format!("Install failed: {err}"));
      },
   }
}

/// Whether [`locate()`] resolved the builders.
pub fn located() -> bool {
   SYMBOLS.get().is_some()
}

/// Resolves Discord's native GPUI / Mana widget builders from unique string
/// anchors. Safe to call from `DllMain` (`prepare()`).
pub fn locate(ix: &crate::located::LazyIndex<'_>) -> bool {
   if SYMBOLS.get().is_some() {
      return true;
   }

   // arm64 builders returning through `x8` are thunked to take the slot first.
   let found = crate::located::GPUI.get(ix).and_then(|gpui| {
      let layout = crate::located::GPUI_LAYOUTS.get(ix)?;
      let callable = Gpui {
         div_new: sret_wrap(gpui.div_new)?,
         div_flex: sret_wrap(gpui.div_flex)?,
         div_flex_col: sret_wrap(gpui.div_flex_col)?,
         div_child_div: sret_wrap(gpui.div_child_div)?,
         div_child_button: sret_wrap(gpui.div_child_button)?,
         div_into_any: sret_wrap(gpui.div_into_any)?,
         str_into_any: gpui.str_into_any.map(sret_wrap).transpose()?,
         text_block: sret_wrap(gpui.text_block)?,
         switch_new: sret_wrap(gpui.switch_new)?,
         switch_into_div: sret_wrap(gpui.switch_into_div)?,
         button_new: sret_wrap(gpui.button_new)?,
         action_row: sret_wrap(gpui.action_row)?,
         ..gpui
      };
      Ok((callable, layout, gpui.div_into_any))
   });
   #[cfg(x86_desktop)]
   let hover_style = found.as_ref().ok().and_then(|(gpui, layout, _)| {
      match crate::located::get("gpui::hover_style", || locate::gpui::hover_style(ix, gpui, layout)) {
         Ok(hover) => {
            // SAFETY: the locator found the constructor with its return slot first.
            let init = hover
               .default
               .map(|init| unsafe { std::mem::transmute::<usize, StyleDefaultFn>(init) });
            Some((hover.slot, init))
         },
         Err(err) => {
            log::warn!("desktop gpui: {err}, leaving hover styling off");
            None
         },
      }
   });
   let (
      Gpui {
         caller_loc,
         div_new,
         div_flex,
         div_flex_col,
         div_style_mut,
         div_child_div,
         div_child_button,
         div_into_any,
         div_push_any,
         str_into_any,
         text_block,
         switch_new,
         switch_into_div,
         button_new,
         action_row,
         alloc_or_oom,
         ..
      },
      found_layout,
      div_into_any_raw,
   ) = match found {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop gpui: {err}, leaving the settings page and accessories off");
         return false;
      },
   };

   // SAFETY: the builders were found by their call order and cross-checked,
   // their layouts match `layout`, and they have these Rust-ABI signatures.
   let symbols = unsafe {
      GpuiSymbols {
         caller_loc:       caller_loc as *const c_void,
         div_new:          std::mem::transmute::<usize, DivNewFn>(div_new),
         div_flex:         std::mem::transmute::<usize, DivMutFn>(div_flex),
         div_flex_col:     std::mem::transmute::<usize, DivMutFn>(div_flex_col),
         div_style_mut:    std::mem::transmute::<usize, DivStyleMutFn>(div_style_mut),
         div_child_div:    std::mem::transmute::<usize, DivChildDivFn>(div_child_div),
         div_child_button: std::mem::transmute::<usize, DivChildBtnFn>(div_child_button),
         div_into_any:     std::mem::transmute::<usize, DivIntoAnyFn>(div_into_any),
         div_into_any_raw,
         div_push_any:     div_push_any
            .map(|addr| std::mem::transmute::<usize, DivPushAnyFn>(addr)),
         str_into_any:     str_into_any
            .map(|addr| std::mem::transmute::<usize, StrIntoAnyFn>(addr)),
         text_block:       std::mem::transmute::<usize, TextBlockFn>(text_block),
         switch_new:       std::mem::transmute::<usize, SwitchNewFn>(switch_new),
         switch_into_div:  std::mem::transmute::<usize, SwitchIntoDivFn>(switch_into_div),
         button_new:       std::mem::transmute::<usize, ButtonNewFn>(button_new),
         action_row:       std::mem::transmute::<usize, ActionRowFn>(action_row),
         alloc_or_oom:     std::mem::transmute::<usize, AllocOrOomFn>(alloc_or_oom),
         #[cfg(x86_desktop)]
         hover_style,
         layout:           found_layout,
      }
   };
   let _ = SYMBOLS.set(symbols);
   log::info!(
      "desktop gpui: resolved native Mana builders (div={div_new:#x}, style={div_style_mut:#x}, \
       switch={switch_new:#x}, button={button_new:#x}, row={action_row:#x}, \
       push_any={div_push_any:#x?}, str_any={str_into_any:#x?})"
   );
   log::info!("desktop gpui: {found_layout:x?}");
   true
}

/// `div.f(..)` for a `Div` builder taking and returning it by value.
fn chain(f: DivMutFn, mut div: RawDiv) -> RawDiv {
   let mut out = RawDiv::zeroed();
   // SAFETY: `f` moves `div` into `out`, both buffers fit a `Div`.
   unsafe { f(&raw mut out, &raw mut div) };
   out
}

/// `size` bytes aligned to `align` from Discord's allocator, once the builders
/// are located.
pub fn host_alloc(size: usize, align: usize) -> Option<*mut u8> {
   // SAFETY: Discord's own `alloc_or_oom`, which aborts rather than return null.
   allocator().map(|alloc| unsafe { alloc(align, size) })
}

/// The `GpuiLayout` decoded from this `Discord.exe`.
pub fn layout() -> Option<&'static GpuiLayout> {
   SYMBOLS.get().map(|sym| &sym.layout)
}

/// Discord's `alloc_or_oom`, once the builders are located.
pub fn allocator() -> Option<AllocOrOomFn> {
   SYMBOLS.get().map(|sym| sym.alloc_or_oom)
}

pub fn alloc_or_oom_addr() -> Option<usize> {
   allocator().map(|alloc| alloc as usize)
}

/// `node_style(&node) -> &mut StyleRefinement`.
pub type NodeStyleFn = unsafe extern "C" fn(*const *mut c_void) -> *mut u8;

/// A `Div`'s `StyleRefinement`, written through the decoded field offsets.
pub struct Style {
   ptr:    *mut u8,
   pub at: &'static StyleOffsets,
}

impl Style {
   /// The `StyleRefinement` at `ptr`.
   ///
   /// # Safety
   /// `ptr` is a live `StyleRefinement` of `at.bytes` bytes.
   pub const unsafe fn at(ptr: *mut u8, at: &'static StyleOffsets) -> Self {
      Self { ptr, at }
   }

   /// The style of one of Discord's own nodes, which `getter` reads.
   ///
   /// # Safety
   /// `getter` is the one `header::node_style` located and `node` a live
   /// handle.
   pub unsafe fn of_node(getter: NodeStyleFn, node: *mut c_void) -> Option<Self> {
      let layout = layout()?;
      // SAFETY: the getter Discord's own setters call on a live handle,
      // returning its `StyleRefinement`, laid out as GPUI's.
      let ptr = unsafe { getter(&raw const node) };
      // SAFETY: `ptr` is that node's live `StyleRefinement`.
      (!ptr.is_null()).then(|| unsafe { Self::at(ptr, &layout.style) })
   }

   /// Fills the node of an icon with `hsla`, which marks where it is painted,
   /// and keeps the icon's size.
   pub fn mark_icon(&self, hsla: [f32; 4]) {
      self.solid_background(hsla);
      self.float(self.at.flex_shrink, 0.0);
   }

   /// Lays the node over its parent, from the parent's top left corner.
   pub fn cover(&self) {
      self.set(self.at.position, POSITION_ABSOLUTE);
      self.lengths(&[self.at.inset[0], self.at.inset[3]], gpui_px(0.0));
   }

   /// Lays the node's children out side by side.
   pub fn side_by_side(&self) {
      self.set(self.at.display, DISPLAY_FLEX);
   }

   /// A name loses a pixel as soon as it shrinks at all. Give its suffix
   /// almost all the negative space, leaving the name and icons intact.
   pub fn clip_name_suffix(&self) {
      const NOWRAP: u8 = 1;
      self.length(self.at.min_size[0], gpui_px(0.0));
      self.float(self.at.flex_shrink, 1e9);
      self.set(self.at.white_space, NOWRAP);
      self.set(self.at.overflow_x, OVERFLOW_HIDDEN);
   }

   fn put<T>(&self, field: usize, value: T) {
      if field + size_of::<T>() <= self.at.bytes {
         // SAFETY: `ptr` is the live `StyleRefinement` of `at.bytes` bytes that
         // `div_style_mut` returned, and the write is inside it.
         unsafe { self.ptr.add(field).cast::<T>().write_unaligned(value) };
      }
   }

   /// The `T` at `field`, as the `Div` has it.
   pub fn read<T: Copy>(&self, field: usize) -> Option<T> {
      (field + size_of::<T>() <= self.at.bytes).then(|| {
         // SAFETY: `ptr` is the live `StyleRefinement` of `at.bytes` bytes,
         // and the read is inside it.
         unsafe { self.ptr.add(field).cast::<T>().read_unaligned() }
      })
   }

   /// A field's bytes as [`Style::read`] took them from another `Div`, for
   /// fields that own nothing.
   pub fn raw<const N: usize>(&self, field: usize, bytes: [u8; N]) {
      self.put(field, bytes);
   }

   /// A one-byte enum field.
   pub fn set(&self, field: usize, value: u8) {
      self.put(field, value);
   }

   /// An `Option<Length>` or similar 8-byte field, [`gpui_px`] or [`W_FULL`].
   pub fn length(&self, field: usize, value: u64) {
      self.put(field, value);
   }

   pub fn lengths(&self, fields: &[usize], value: u64) {
      for &field in fields {
         self.length(field, value);
      }
   }

   /// `x` pixels of padding left and right, `y` top and bottom.
   pub fn pad_xy(&self, x: f32, y: f32) {
      self.lengths(&[self.at.padding[1], self.at.padding[3]], gpui_px(x));
      self.lengths(&[self.at.padding[0], self.at.padding[2]], gpui_px(y));
   }

   /// `Some(Hsla)`: a `u32` tag, then four `f32`s.
   pub fn hsla(&self, field: usize, hsla: [f32; 4]) {
      if field + 20 <= self.at.bytes {
         self.put(field, 1u32);
         self.put(field + 4, hsla);
      }
   }

   /// `Some(f32)`: a `u32` tag, then the value.
   pub fn float(&self, field: usize, value: f32) {
      if field + 8 <= self.at.bytes {
         self.put(field, 1u32);
         self.put(field + 4, value);
      }
   }

   /// `Some(UnderlineStyle)` or `Some(StrikethroughStyle)`, `thickness` pixels
   /// thick in the text's own color.
   pub fn text_line(&self, line: TextLine, thickness: f32) {
      self.put(line.at + line.color, [0u32; 5]);
      self.put(line.at + line.thickness, thickness);
      if let Some(wavy) = line.wavy {
         self.put(line.at + wavy, 0u8);
      }
   }

   /// [`Self::text_line`] in a color of its own.
   pub fn colored_text_line(&self, line: TextLine, thickness: f32, hsla: [f32; 4]) {
      self.text_line(line, thickness);
      self.hsla(line.at + line.color, hsla);
   }

   pub fn shared_string(&self, field: usize, value: SharedString) {
      self.put(field, value);
   }

   /// The color of a `Some(Background::Solid(hsla))`: tag `0`, a color space
   /// that is not `None`'s `2`.
   pub fn solid(&self) -> Option<[f32; 4]> {
      let field = self.at.background;
      (field + 0x18 <= self.at.bytes)
         .then(|| {
            // SAFETY: `ptr` is a live `StyleRefinement` of `at.bytes` bytes.
            unsafe { self.ptr.add(field).cast::<[u32; 6]>().read_unaligned() }
         })
         .filter(|words| words[0] == 0 && words[1] != 2)
         .map(|words| std::array::from_fn(|at| f32::from_bits(words[2 + at])))
   }

   /// `Some(Background::Solid(hsla))`: tag `0`, the color at `+8`, and zeroed
   /// gradient stops up to `+0x48`.
   pub fn solid_background(&self, hsla: [f32; 4]) {
      let field = self.at.background;
      if field + 0x48 <= self.at.bytes {
         self.put(field, 0u64);
         self.put(field + 8, hsla);
         self.put(field + 0x18, [0u64; 6]);
      }
   }

   /// `Some(Background::LinearGradient)` down from clear to `hsla`: tag `1`,
   /// then the angle and two stops of a color and a share of the way, past the
   /// unused solid color.
   pub fn fade_background(&self, hsla: [f32; 4]) {
      const DOWN: f32 = 180.0;
      let [h, s, l, _] = hsla;
      self.gradient_background(DOWN, [([h, s, l, 0.0], 0.0), (hsla, 1.0)]);
   }

   /// `Some(Background::LinearGradient)` at `angle` degrees through two stops.
   pub fn gradient_background(&self, angle: f32, stops: [([f32; 4], f32); 2]) {
      let field = self.at.background;
      if field + 0x48 <= self.at.bytes {
         self.put(field, gradient(angle, stops));
      }
   }
}

/// GPUI's `Background` as a linear gradient at `angle` degrees: tag `1`, then
/// the angle and two stops of a color and a share of the way, past the unused
/// solid color.
pub fn gradient(angle: f32, stops: [([f32; 4], f32); 2]) -> [u32; 0x48 / 4] {
   let mut words = [0; 0x48 / 4];
   words[0] = 1;
   words[6] = angle.to_bits();
   for (at, (color, share)) in [7, 12].into_iter().zip(stops) {
      for (word, value) in words[at..].iter_mut().zip(color.into_iter().chain([share])) {
         *word = value.to_bits();
      }
   }
   words
}

// ---------------------------------------------------------------------------
// Native GPUI / Mana Layout & Styling Helpers
// ---------------------------------------------------------------------------

struct Builder {
   sym:   &'static GpuiSymbols,
   theme: chrome::Theme,
   /// Encodes text and icon sizes given in px: [`gpui_px`], [`zoomed`] under
   /// messages and in the settings pages, or [`at_zoom`] in dialogs.
   size:  fn(f32) -> u64,
}

impl Builder {
   fn new(sym: &'static GpuiSymbols) -> Self {
      Self {
         sym,
         theme: chrome::Theme::live(),
         size: gpui_px,
      }
   }

   /// `self` with its text and icon sizes following Discord's zoom.
   fn zoomed(self) -> Self {
      Self {
         size: zoomed,
         ..self
      }
   }

   fn raw_div(&self) -> RawDiv {
      let mut d = RawDiv::zeroed();
      // SAFETY: constructs an empty GPUI `Div` into a buffer that fits it.
      unsafe { (self.sym.div_new)(&raw mut d, self.sym.caller_loc) };
      d
   }

   fn style_div(&self, div: &mut RawDiv, f: impl FnOnce(&Style)) {
      // SAFETY: exclusive access to a live Div.
      unsafe { self.restyle(div, f) };
   }

   unsafe fn restyle(&self, div: *mut RawDiv, f: impl FnOnce(&Style)) {
      // SAFETY: the caller's live Div owns its boxed StyleRefinement.
      let ptr = unsafe { (self.sym.div_style_mut)(div) };
      if !ptr.is_null() {
         f(&Style {
            ptr,
            at: &self.sym.layout.style,
         });
      }
   }

   fn v_stack(&self, gap_px: f32) -> RawDiv {
      let d = chain(self.sym.div_flex, self.raw_div());
      let mut d = chain(self.sym.div_flex_col, d);
      self.style_div(&mut d, |s| s.lengths(&s.at.gap, gpui_px(gap_px)));
      d
   }

   fn h_row(&self, gap_px: f32, space_between: bool) -> RawDiv {
      self.h_row_gap(gpui_px(gap_px), space_between)
   }

   fn h_row_gap(&self, gap: u64, space_between: bool) -> RawDiv {
      const ALIGN_CENTER: u8 = 4;
      const JUSTIFY_SPACE_BETWEEN: u8 = 6;
      let mut d = chain(self.sym.div_flex, self.raw_div());
      self.style_div(&mut d, |s| {
         s.lengths(&s.at.gap, gap);
         s.set(s.at.align_items, ALIGN_CENTER);
         if space_between {
            s.set(s.at.justify_content, JUSTIFY_SPACE_BETWEEN);
         }
      });
      d
   }

   /// Rounded bordered card container matching Discord's native Settings cards.
   fn card(&self, gap_px: f32, pad_px: f32, radius_px: f32, border_alpha: f32) -> RawDiv {
      let border = chrome::Theme::alpha(self.theme.border, border_alpha);
      let mut d = self.v_stack(gap_px);
      self.style_div(&mut d, |s| {
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.lengths(&s.at.corner_radii, gpui_px(radius_px));
         s.lengths(&s.at.padding, gpui_px(pad_px));
         s.hsla(s.at.border_color, border);
      });
      d
   }

   /// Compact tinted tag matching Mana's 6px button geometry for non-confirmed
   /// desktop plugins, when `str_into_any` and `div_push_any` are available.
   fn compat_badge(&self, compat: DesktopCompat) -> Option<RawDiv> {
      let label = compat.tag()?;
      let (bg, text) = compat.colors()?;
      let mut badge = self.text_line(label, text, 12.0)?;
      self.style_div(&mut badge, |s| {
         s.solid_background(bg);
         s.lengths(&s.at.corner_radii, gpui_px(6.0));
         s.pad_xy(10.0, 4.0);
      });
      Some(badge)
   }

   /// A small pill in `tint`, filled with the same color at `alpha`, for the
   /// header's status chips, in [`Self::compat_badge`]'s geometry.
   fn chip(&self, label: &str, tint: [f32; 4], alpha: f32) -> Option<RawDiv> {
      let mut pill = self.text_line(label, tint, 12.0)?;
      self.style_div(&mut pill, |s| {
         s.solid_background([tint[0], tint[1], tint[2], alpha]);
         s.lengths(&s.at.corner_radii, gpui_px(6.0));
         s.pad_xy(9.0, 3.0);
      });
      Some(pill)
   }

   /// A full-width bar in the border color, filled to `done` in the
   /// accent color.
   #[cfg(any(windows, target_os = "linux"))]
   fn progress_bar(&self, done: f32) -> RawDiv {
      const BAR_PX: f32 = 6.0;
      let pal = crate::mana_theme::sunbird_palette();
      let track = crate::mana_theme::color_to_hsla(pal.border, Some(0.35));
      let fill = crate::mana_theme::color_to_hsla(pal.accent, None);
      let mut bar = self.raw_div();
      self.style_div(&mut bar, |s| {
         s.length(s.at.size[0], W_FULL);
         s.length(s.at.size[1], gpui_px(BAR_PX));
         s.lengths(&s.at.corner_radii, gpui_px(BAR_PX / 2.0));
         s.solid_background(track);
      });
      let mut filled = self.raw_div();
      self.style_div(&mut filled, |s| {
         s.length(s.at.size[0], fraction(done.clamp(0.0, 1.0)));
         s.length(s.at.size[1], gpui_px(BAR_PX));
         s.lengths(&s.at.corner_radii, gpui_px(BAR_PX / 2.0));
         s.solid_background(fill);
      });
      self.push_div(bar, filled)
   }

   /// Subtle 1px horizontal divider line between sections or rows.
   fn divider(&self) -> RawDiv {
      let border = chrome::Theme::alpha(self.theme.border, 0.24);
      let mut d = self.raw_div();
      self.style_div(&mut d, |s| {
         s.length(s.at.border_widths[2], gpui_px(1.0));
         s.length(s.at.size[1], gpui_px(1.0));
         s.hsla(s.at.border_color, border);
      });
      d
   }

   fn push_decoration(
      &self,
      parent: RawDiv,
      mut child: RawDiv,
      owner: Option<DecorationHit>,
   ) -> RawDiv {
      if owner.is_some_and(|hit| phoenix_runtime::wasm_decorator_clicks(hit.decorator)) {
         self.style_div(&mut child, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
      }
      crate::double_click::listen_decoration(&mut child, owner);
      self.push_div(parent, child)
   }

   fn push_div(&self, mut parent: RawDiv, mut child: RawDiv) -> RawDiv {
      let mut out = RawDiv::zeroed();
      // SAFETY: moves both `RawDiv`s into `div_child_div`.
      unsafe { (self.sym.div_child_div)(&raw mut out, &raw mut parent, &raw mut child) };
      out
   }

   fn build_button(
      &self,
      id: &str,
      label: &str,
      variant: BtnVariant,
      size: BtnSize,
      action: Action,
   ) -> RawButton {
      let rc_ptr = rc_u64(self.sym, register_action(action));
      new_button(
         self.sym,
         id,
         label,
         variant,
         size,
         &raw const BUTTON_FN_VTBL,
         rc_ptr,
      )
   }

   fn push_button(
      &self,
      mut parent: RawDiv,
      id: &str,
      label: &str,
      variant: BtnVariant,
      size: BtnSize,
      action: Action,
   ) -> RawDiv {
      let mut btn = self.build_button(id, label, variant, size, action);
      let mut out = RawDiv::zeroed();
      // SAFETY: appends native Mana `Button` directly into `parent`.
      unsafe { (self.sym.div_child_button)(&raw mut out, &raw mut parent, &raw mut btn) };
      out
   }

   fn text_block(&self, title: &str, subtitle: &str) -> RawDiv {
      let title = SharedString::from_str(title);
      let subtitle = SharedString::from_str(subtitle);
      let mut out = RawDiv::zeroed();
      // SAFETY: Mana's `TextBlock::new` takes both strings.
      unsafe { (self.sym.text_block)(&raw mut out, &raw const title, &raw const subtitle) };
      out
   }

   fn switch_row(
      &self,
      id: &str,
      label: &str,
      description: Option<&str>,
      checked: bool,
      action: Action,
   ) -> RawDiv {
      let rc_ptr = rc_u64(self.sym, register_action(action));
      new_switch(
         self.sym,
         id,
         label,
         description,
         checked,
         &raw const SWITCH_FN_VTBL,
         rc_ptr,
      )
   }

   #[expect(clippy::too_many_arguments, reason = "one per GPUI row part")]
   fn action_row(
      &self,
      id: &str,
      title: &str,
      subtitle: &str,
      button_label: &str,
      variant: BtnVariant,
      size: BtnSize,
      action: Action,
   ) -> RawDiv {
      let title_ss = SharedString::from_str(title);
      let sub_ss = SharedString::from_str(subtitle);
      let mut btn = self.build_button(id, button_label, variant, size, action);
      let mut out = RawDiv::zeroed();
      // SAFETY: builds Discord's native `ActionRow(title, subtitle, button)`.
      unsafe {
         (self.sym.action_row)(
            &raw mut out,
            &raw const title_ss,
            &raw const sub_ss,
            &raw mut btn,
         );
      }
      out
   }

   fn write_any(&self, mut div: RawDiv, sret: *mut RawAnyElement) {
      // SAFETY: writes the 32-byte `gpui::AnyElement` directly to `sret`.
      unsafe {
         (self.sym.div_into_any)(sret, &raw mut div);
      }
   }

   fn push_any(&self, parent: &mut RawDiv, child: &mut RawAnyElement) -> bool {
      let Some(push) = self.sym.div_push_any else {
         return false;
      };
      // SAFETY: `children` is the `Div`'s `SmallVec<[AnyElement; 2]>`, decoded
      // from `div_child_div` and inside the `Div`.
      unsafe {
         let children = parent
            .as_mut_ptr()
            .add(self.sym.layout.div.children)
            .cast::<c_void>();
         push(children, child);
      }
      true
   }

   /// `div`, running `action` when pressed.
   fn clickable(&self, mut div: RawDiv, action: Action) -> RawDiv {
      let id = register_action(action);
      self.style_div(&mut div, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
      crate::modal::listen_mouse_down(&mut div, (id + 1) as *mut u8, &PRESS_VTBL);
      div
   }

   /// A dropdown: a half-width picker showing `chosen` and, while `open`, a
   /// menu of `options` (label, whether chosen) to place under it, with a
   /// checkmark on chosen ones when `checks`. `clickable` makes the picker
   /// (`None`) and each option (`Some(index)`) pressable.
   fn dropdown(
      &self,
      chosen: &str,
      open: bool,
      options: &[(&str, bool)],
      checks: bool,
      clickable: impl Fn(RawDiv, Option<usize>) -> RawDiv,
   ) -> (RawDiv, Option<RawDiv>) {
      let pal = self.theme;
      let text = pal.text;
      let muted = pal.muted;
      let mut picker = self.h_row(8.0, true);
      self.input_surface(&mut picker);
      self.style_div(&mut picker, |s| s.length(s.at.size[0], fraction(0.5)));
      if let Some(label) = self.text_line(chosen, text, 15.0) {
         picker = self.push_div(picker, label);
      }
      // The chevron Discord's own select draws, so a multi-select beside a
      // native select looks the same.
      let icon = if open { "icons/ChevronSmallUp.svg" } else { "icons/ChevronSmallDown.svg" };
      let drawn = SVG.get().is_some_and(|svgs| {
         let mut chevron = svg_icon(self, svgs, icon, (self.size)(20.0), muted);
         self.push_any(&mut picker, &mut chevron)
      });
      if !drawn {
         let glyph = if open { "\u{25b4}" } else { "\u{25be}" };
         if let Some(chevron) = self.text_line(glyph, muted, 14.0) {
            picker = self.push_div(picker, chevron);
         }
      }
      let picker = clickable(picker, None);
      if !open {
         return (picker, None);
      }
      let mut menu = self.v_stack(2.0);
      self.input_surface(&mut menu);
      self.style_div(&mut menu, |s| {
         // A theme's own may be see-through, over what the menu covers.
         let [hue, saturation, lightness, _] = pal.code;
         s.solid_background([hue, saturation, lightness, 1.0]);
         s.lengths(&s.at.padding, gpui_px(4.0));
         s.length(s.at.size[0], fraction(0.5));
      });
      let chosen_bg = chrome::Theme::alpha(pal.accent, 0.18);
      let accent = pal.accent;
      for (at, &(label, chosen)) in options.iter().enumerate() {
         let Some(line) = self.text_line(label, if chosen { text } else { muted }, 14.0) else {
            continue;
         };
         let mut option = if checks {
            let mut row = self.push_div(self.h_row(8.0, true), line);
            if chosen && let Some(check) = self.text_line("\u{2713}", accent, 14.0) {
               row = self.push_div(row, check);
            }
            row
         } else {
            line
         };
         self.style_div(&mut option, |s| {
            s.pad_xy(10.0, 8.0);
            s.lengths(&s.at.corner_radii, gpui_px(6.0));
            if chosen {
               s.solid_background(chosen_bg);
            }
         });
         menu = self.push_div(menu, clickable(option, Some(at)));
      }
      (picker, Some(menu))
   }

   /// Draws `div` like Discord's text inputs: the darkest surface, a subtle
   /// border, and rounded corners.
   fn input_surface(&self, div: &mut RawDiv) {
      let theme = self.theme;
      self.style_div(div, |s| {
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.lengths(&s.at.corner_radii, gpui_px(8.0));
         s.pad_xy(12.0, 10.0);
         s.hsla(s.at.border_color, chrome::Theme::alpha(theme.border, 0.6));
         s.solid_background(theme.code);
      });
   }

   /// An 18px icon drawn from `svg` with `label` as its tooltip, or
   /// `fallback` as text when icons cannot be drawn, running `action` when
   /// pressed. `id` names the tooltip's element.
   fn icon_button(
      &self,
      id: &str,
      svg: &str,
      fallback: &str,
      label: &str,
      action: Action,
   ) -> Option<RawAnyElement> {
      self.tinted_icon_button(id, svg, fallback, label, self.theme.muted, action)
   }

   /// Discord's `mana` icon as a toolbar button running `action`, with
   /// `label` as its tooltip, or `label` as text where icons cannot be drawn.
   /// `id` names the tooltip's element.
   fn tool_button(
      &self,
      id: &str,
      mana: &str,
      label: &str,
      color: [f32; 4],
      action: Action,
   ) -> Option<RawAnyElement> {
      let mut cell = chain(self.sym.div_flex, self.raw_div());
      self.style_div(&mut cell, |s| {
         s.lengths(&s.at.padding, gpui_px(6.0));
         s.lengths(&s.at.corner_radii, gpui_px(4.0));
      });
      let path = crate::icons::path(&phoenix_runtime::IconSpec::Mana(mana.to_owned()));
      if let (Some(svgs), Some(path)) = (SVG.get(), path) {
         let mut icon = svg_icon(self, svgs, path, (self.size)(20.0), color);
         self.push_any(&mut cell, &mut icon);
      } else {
         cell = self.push_div(cell, self.text_line(label, color, 13.0)?);
      }
      crate::composer::buttons::with_tooltip(self.clickable(cell, action), id, label)
   }

   /// [`Self::icon_button`] in `color`, like the theme's danger red for a
   /// destructive action.
   fn tinted_icon_button(
      &self,
      id: &str,
      svg: &str,
      fallback: &str,
      label: &str,
      color: [f32; 4],
      action: Action,
   ) -> Option<RawAnyElement> {
      self.sized_icon_button(id, svg, fallback, label, (color, 18.0, 4.0), action)
   }

   /// [`Self::tinted_icon_button`] in a color, with the icon's size and the
   /// room around it in pixels.
   fn sized_icon_button(
      &self,
      id: &str,
      svg: &str,
      fallback: &str,
      label: &str,
      (color, size, pad): ([f32; 4], f32, f32),
      action: Action,
   ) -> Option<RawAnyElement> {
      let mut button = chain(self.sym.div_flex, self.raw_div());
      self.style_div(&mut button, |s| {
         s.lengths(&s.at.padding, gpui_px(pad));
         s.lengths(&s.at.corner_radii, gpui_px(4.0));
      });
      if let (Some(svgs), Some(path)) = (SVG.get(), crate::icons::register(svg)) {
         let mut icon = svg_icon(self, svgs, path, (self.size)(size), color);
         self.push_any(&mut button, &mut icon);
      } else {
         button = self.push_div(button, self.text_line(fallback, color, 16.0)?);
      }
      crate::composer::buttons::with_tooltip(self.clickable(button, action), id, label)
   }

   fn text_line(&self, text: &str, color_hsla: [f32; 4], font_px: f32) -> Option<RawDiv> {
      self.text_line_weighted(text, color_hsla, font_px, None)
   }

   /// [`Self::text_line`] with a font weight, like 600 for semibold, where the
   /// build's style has one.
   fn text_line_weighted(
      &self,
      text: &str,
      color_hsla: [f32; 4],
      font_px: f32,
      weight: Option<f32>,
   ) -> Option<RawDiv> {
      self.text_line_sized(
         text,
         color_hsla,
         (self.size)(font_px),
         (self.size)(font_px + 4.0),
         weight,
      )
   }

   /// [`Self::text_line_weighted`] taking encoded [`gpui_px`] or [`gpui_rems`]
   /// lengths for `font_size` and `line_height`.
   fn text_line_sized(
      &self,
      text: &str,
      color_hsla: [f32; 4],
      font_size: u64,
      line_height: u64,
      weight: Option<f32>,
   ) -> Option<RawDiv> {
      let str_into_any = self.sym.str_into_any?;
      let mut line_div = self.raw_div();
      self.style_div(&mut line_div, |s| {
         s.length(s.at.font_size, font_size);
         s.length(s.at.line_height, line_height);
         s.hsla(s.at.text_color, color_hsla);
         if let (Some(field), Some(weight)) = (s.at.font_weight, weight) {
            // `Some(FontWeight(weight))`, laid out as `Some(f32)`.
            s.float(field, weight);
         }
      });
      let mut ss = SharedString::from_str(text);
      // SAFETY: moves the `SharedString` into a 32-byte `AnyElement` and
      // pushes it.
      let mut any = unsafe {
         let mut out = MaybeUninit::<RawAnyElement>::uninit();
         str_into_any(out.as_mut_ptr(), &raw mut ss);
         out.assume_init()
      };
      if !self.push_any(&mut line_div, &mut any) {
         return None;
      }
      Some(line_div)
   }
}

/// Returns the resolved address of `Div::into_any_element` for sibling desktop
/// locators (`crate::modal`).
pub fn div_into_any_addr() -> Option<usize> {
   SYMBOLS.get().map(|s| s.div_into_any_raw)
}

pub fn raw_div() -> Option<RawDiv> {
   let sym = SYMBOLS.get()?;
   Some(Builder::new(sym).raw_div())
}

pub fn style_div(div: &mut RawDiv, f: impl FnOnce(&Style)) {
   if let Some(sym) = SYMBOLS.get() {
      Builder::new(sym).style_div(div, f);
   }
}

/// # Safety
/// `div` is a live native Div with exclusive access for the call. Its storage
/// can be smaller than a full `RawDiv` scratch buffer.
pub unsafe fn restyle(div: *mut u8, f: impl FnOnce(&Style)) {
   if let Some(sym) = SYMBOLS.get() {
      // SAFETY: the native builder only accesses the Div's actual size.
      unsafe { Builder::new(sym).restyle(div.cast(), f) };
   }
}

/// Sets a fresh `Div`'s native hover background and gives GPUI a stable ID
/// to store hover state against. Without the ID, pointer motion won't redraw it.
pub fn hover_background(div: &mut RawDiv, id: &str, color: [f32; 4]) {
   hover_style(div, id, |s| s.solid_background(color));
}

/// A fresh `Div`'s untouched base `StyleRefinement`, for builds that inline
/// `StyleRefinement::default`. Its unset fields own nothing, so byte copies
/// of it are independent defaults.
pub fn unset_refinement() -> Option<&'static [u8]> {
   static UNSET: OnceLock<Option<Box<[u8]>>> = OnceLock::new();
   UNSET
      .get_or_init(|| {
         let sym = SYMBOLS.get()?;
         // ponytail: leaks this one Div, nothing here drops a Div.
         let mut div = Builder::new(sym).raw_div();
         // SAFETY: `div_style_mut` returns the live Div's boxed
         // `StyleRefinement`, `style.bytes` long.
         unsafe {
            let ptr = (sym.div_style_mut)(&raw mut div);
            (!ptr.is_null())
               .then(|| std::slice::from_raw_parts(ptr, sym.layout.style.bytes).into())
         }
      })
      .as_deref()
}

/// Native hover styles are only hooked on x86-64.
#[cfg(not(x86_desktop))]
pub const fn supports_hover_style() -> bool {
   false
}

/// Sets no hover style off x86-64.
#[cfg(not(x86_desktop))]
pub fn hover_style(_div: &mut RawDiv, _id: &str, _f: impl FnOnce(&Style)) -> bool {
   false
}

/// Whether [`hover_style`] can style a fresh `Div`.
#[cfg(x86_desktop)]
pub fn supports_hover_style() -> bool {
   SYMBOLS
      .get()
      .and_then(|sym| sym.hover_style)
      .is_some_and(|(_, init)| init.is_some() || unset_refinement().is_some())
      && crate::modal::supports_div_id()
}

/// Sets a fresh `Div`'s native hover style through `f`, with an ID as in
/// [`hover_background`]. Returns whether the style was set.
#[cfg(x86_desktop)]
#[expect(clippy::cast_ptr_alignment, reason = "the slot uses unaligned reads and writes")]
pub fn hover_style(div: &mut RawDiv, id: &str, f: impl FnOnce(&Style)) -> bool {
   let Some(sym) = SYMBOLS.get() else { return false };
   let Some((slot, init)) = sym.hover_style else { return false };
   let unset = if init.is_some() { None } else { unset_refinement() };
   if init.is_none() && unset.is_none() || !crate::modal::set_div_id(div, id) {
      return false;
   }
   // SAFETY: the live Div owns its Interactivity box. The locator bounds the
   // hover slot in that allocation and resolves the initializer for a
   // StyleRefinement of this size. The host owns and drops the fresh box.
   unsafe {
      let inter = div
         .as_mut_ptr()
         .add(sym.layout.div.interactivity)
         .cast::<*mut u8>()
         .read_unaligned();
      if inter.is_null() {
         return false;
      }
      let slot = inter.add(slot).cast::<*mut u8>();
      if !slot.read_unaligned().is_null() {
         return false;
      }
      let hover = (sym.alloc_or_oom)(8, sym.layout.style.bytes);
      if let Some(init) = init {
         init(hover);
      } else if let Some(unset) = unset {
         std::ptr::copy_nonoverlapping(unset.as_ptr(), hover, unset.len());
      }
      f(&Style { ptr: hover, at: &sym.layout.style });
      slot.write_unaligned(hover);
   }
   true
}

pub fn v_stack(gap_px: f32) -> Option<RawDiv> {
   let sym = SYMBOLS.get()?;
   Some(Builder::new(sym).v_stack(gap_px))
}

pub fn h_row(gap_px: f32, space_between: bool) -> Option<RawDiv> {
   let sym = SYMBOLS.get()?;
   Some(Builder::new(sym).h_row(gap_px, space_between))
}

/// Whether `div` lays its children out in a column, as [`v_stack`] does.
#[cfg(x86_desktop)]
pub fn is_column(div: &mut RawDiv) -> bool {
   // SAFETY: exclusive access to a live Div.
   unsafe { is_column_at((&raw mut *div).cast()) }
}

/// Whether the `Div` at `div` lays its children out side by side.
///
/// # Safety
/// As [`restyle`].
pub unsafe fn is_row_at(div: *mut u8) -> bool {
   let mut flex = false;
   // SAFETY: the caller's live Div.
   unsafe {
      restyle(div, |s| flex = s.read::<u8>(s.at.display) == Some(DISPLAY_FLEX));
      flex && !is_column_at(div)
   }
}

/// Which way the `Div` at `div` lays its children out, as a byte of its style.
///
/// # Safety
/// As [`restyle`].
unsafe fn direction_at(div: *mut u8) -> Option<u8> {
   let mut found = None;
   // SAFETY: the caller's live Div.
   unsafe { restyle(div, |s| found = s.read::<u8>(s.at.flex_direction)) };
   found
}

/// [`is_column`] for a `Div` of Discord's.
///
/// # Safety
/// As [`restyle`].
pub unsafe fn is_column_at(div: *mut u8) -> bool {
   /// The direction [`v_stack`] sets.
   static COLUMN: OnceLock<Option<u8>> = OnceLock::new();
   let column = *COLUMN.get_or_init(|| {
      let mut stack = v_stack(0.0)?;
      // SAFETY: the live Div just made.
      unsafe { direction_at((&raw mut stack).cast()) }
   });
   // SAFETY: the caller's live Div.
   column.is_some() && unsafe { direction_at(div) } == column
}

/// A row that wraps onto more lines instead of running past its parent.
pub fn h_wrap(gap_px: f32) -> Option<RawDiv> {
   const FLEX_WRAP: u8 = 1;
   let sym = SYMBOLS.get()?;
   let b = Builder::new(sym);
   let mut row = b.h_row(gap_px, false);
   b.style_div(&mut row, |s| s.set(s.at.flex_wrap, FLEX_WRAP));
   Some(row)
}

/// [`Builder::dropdown`] for pages built outside this module, whose
/// `clickable` adds its own press listener with [`pointing`].
pub fn dropdown(
   chosen: &str,
   open: bool,
   options: &[(&str, bool)],
   checks: bool,
   clickable: impl Fn(RawDiv, Option<usize>) -> RawDiv,
) -> Option<(RawDiv, Option<RawDiv>)> {
   let b = Builder {
      size: at_zoom,
      ..Builder::new(SYMBOLS.get()?)
   };
   Some(b.dropdown(chosen, open, options, checks, clickable))
}

/// Shows the pointing hand over `div`, as over anything pressable.
pub fn pointing(div: &mut RawDiv) {
   style_div(div, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
}

pub fn push_div(parent: RawDiv, child: RawDiv) -> RawDiv {
   let Some(sym) = SYMBOLS.get() else {
      return parent;
   };
   Builder::new(sym).push_div(parent, child)
}

/// `Div::child` as Discord calls it: moves `child` and the `Div` at `parent`
/// into `out`.
///
/// # Safety
/// `parent` holds an initialised `Div` nothing uses again, and `out` fits one.
#[cfg(all(windows, x86_desktop))]
pub unsafe fn child_div(out: *mut u8, parent: *mut RawDiv, mut child: RawDiv) {
   let Some(sym) = SYMBOLS.get() else {
      return;
   };
   // SAFETY: per this function's contract.
   unsafe { (sym.div_child_div)(out.cast(), parent, &raw mut child) };
}

/// Pushes `child` into the `Div` at `out`, as a builder of Discord's left it.
///
/// # Safety
/// `out` holds an initialised `Div` which nothing else touches.
pub unsafe fn push_into(out: *mut u8, child: RawDiv) {
   // SAFETY: the caller's.
   unsafe { remake(out, |div| push_div(div, child)) };
}

/// Makes the `Div` at `out` into what `with` turns it into. Discord's place
/// for it is only as big as its own `Div`, while a [`RawDiv`] has room to
/// spare, so writing a whole one there runs over what lies behind it.
///
/// # Safety
/// `out` holds an initialised `Div` which nothing else touches.
pub unsafe fn remake(out: *mut u8, with: impl FnOnce(RawDiv) -> RawDiv) {
   let Some(size) = layout().map(|layout| layout.div.size) else {
      return;
   };
   if out.is_null() || size > size_of::<RawDiv>() {
      return;
   }
   let mut div = RawDiv::zeroed();
   // SAFETY: the `Div` moves out here and back as what it became.
   unsafe {
      ptr::copy_nonoverlapping(out, div.as_mut_ptr().cast::<u8>(), size);
      let mut div = with(div);
      ptr::copy_nonoverlapping(div.as_mut_ptr().cast::<u8>(), out, size);
   }
}

pub fn push_any(parent: &mut RawDiv, child: &mut RawAnyElement) -> bool {
   let Some(sym) = SYMBOLS.get() else {
      return false;
   };
   Builder::new(sym).push_any(parent, child)
}

pub fn str_to_any(text: &str) -> Option<RawAnyElement> {
   shared_to_any(SharedString::from_str(text))
}

/// `ss` as an element.
pub fn shared_to_any(mut ss: SharedString) -> Option<RawAnyElement> {
   let str_into_any = SYMBOLS.get()?.str_into_any?;
   // SAFETY: moves the `SharedString` into a 32-byte `AnyElement`.
   unsafe {
      let mut out = MaybeUninit::<RawAnyElement>::uninit();
      str_into_any(out.as_mut_ptr(), &raw mut ss);
      Some(out.assume_init())
   }
}

pub fn build_raw_button(
   id: &str,
   label: &str,
   variant: BtnVariant,
   size: BtnSize,
   vtbl: *const RcFnVtbl,
   action_id: u64,
) -> Option<RawButton> {
   let sym = SYMBOLS.get()?;
   let rc_ptr = alloc_rc_u64(action_id)?;
   Some(new_button(sym, id, label, variant, size, vtbl, rc_ptr))
}

/// A Mana `Switch` row whose `on_change` calls `vtbl` with `action_id`, for
/// switches outside the settings page (`crate::modal`).
pub fn build_raw_switch(
   id: &str,
   label: &str,
   description: Option<&str>,
   checked: bool,
   vtbl: *const RcFnVtbl,
   action_id: u64,
) -> Option<RawDiv> {
   let sym = SYMBOLS.get()?;
   let rc_ptr = alloc_rc_u64(action_id)?;
   Some(new_switch(
      sym,
      id,
      label,
      description,
      checked,
      vtbl,
      rc_ptr,
   ))
}

/// A native Mana `Switch` in its `Div`, with our `Rc<dyn Fn(bool)>`
/// `on_change`.
fn new_switch(
   sym: &GpuiSymbols,
   id: &str,
   label: &str,
   description: Option<&str>,
   checked: bool,
   vtbl: *const RcFnVtbl,
   rc_ptr: *mut RcInner,
) -> RawDiv {
   let at = &sym.layout.switch;
   let id_static = intern(id);
   let mut sw = RawSwitch::zeroed();
   // SAFETY: creates a native Mana `Switch` in a buffer that fits it.
   unsafe {
      (sym.switch_new)(
         &raw mut sw,
         id_static.as_ptr(),
         id_static.len(),
         u8::from(checked),
      );
   }
   // The defaults these overwrite are static `SharedString`s and `None`,
   // which own nothing.
   sw.put(at.label, SharedString::from_str(label));
   if let Some(desc) = description
      && !desc.is_empty()
   {
      sw.put(at.description, SharedString::from_str(desc));
   }
   sw.put(at.on_change, rc_ptr);
   sw.put(at.on_change + 8, vtbl);

   let mut out = RawDiv::zeroed();
   // SAFETY: moves the `Switch` into its `Div`.
   unsafe { (sym.switch_into_div)(&raw mut out, &raw mut sw) };
   out
}

/// A native Mana `Button` with our `variant`, `size` and `Rc<dyn Fn>` click
/// handler.
fn new_button(
   sym: &GpuiSymbols,
   id: &str,
   label: &str,
   variant: BtnVariant,
   size: BtnSize,
   vtbl: *const RcFnVtbl,
   rc_ptr: *mut RcInner,
) -> RawButton {
   let at = &sym.layout.button;
   // Themes round the filled buttons alone, so their ids tell them apart.
   let id_static = match variant {
      BtnVariant::Primary => intern(&format!("{id}-primary")),
      _ => intern(id),
   };
   let label_ss = SharedString::from_str(label);
   let mut btn = RawButton::zeroed();
   // SAFETY: constructs a native Mana `Button` in a buffer that fits it.
   unsafe {
      (sym.button_new)(
         &raw mut btn,
         id_static.as_ptr(),
         id_static.len(),
         &raw const label_ss,
      );
   }
   btn.put(at.variant, variant as u8);
   btn.put(at.scale, size as u8);
   btn.put(at.on_click, rc_ptr);
   btn.put(at.on_click + 8, vtbl);
   btn
}

pub fn push_raw_button(mut parent: RawDiv, mut btn: RawButton) -> RawDiv {
   let Some(sym) = SYMBOLS.get() else {
      return parent;
   };
   let mut out = RawDiv::zeroed();
   // SAFETY: appends native Mana `Button` directly into `parent`.
   unsafe { (sym.div_child_button)(&raw mut out, &raw mut parent, &raw mut btn) };
   out
}

/// `div` laid out as a flex row.
pub fn flex(div: RawDiv) -> Option<RawDiv> {
   Some(chain(SYMBOLS.get()?.div_flex, div))
}

/// An SVG registered at `path`, `size` square (a [`gpui_px`] or
/// [`gpui_rems`] length) in `color`, or `None` where SVGs cannot be drawn.
pub fn svg_any(path: &'static str, size: u64, color: [f32; 4]) -> Option<RawAnyElement> {
   let builder = Builder::new(SYMBOLS.get()?);
   Some(svg_icon(&builder, SVG.get()?, path, size, color))
}

/// Mana's `TextBlock`: `title` in its heading weight over `subtitle`.
pub fn text_block(title: &str, subtitle: &str) -> Option<RawDiv> {
   Some(Builder::new(SYMBOLS.get()?).text_block(title, subtitle))
}

/// One line of styled text, as tall as its own line height. `weight` is a
/// font weight like 600 for semibold, where the build's style has the field.
pub fn text_line(
   text: &str,
   color_hsla: [f32; 4],
   font_px: f32,
   weight: Option<f32>,
) -> Option<RawDiv> {
   Builder::new(SYMBOLS.get()?).text_line_weighted(text, color_hsla, font_px, weight)
}

/// [`text_line`] that grows with the user's chat text size, 16px being
/// Discord's default.
pub fn chat_text_line(
   text: &str,
   color_hsla: [f32; 4],
   font_px: f32,
   weight: Option<f32>,
) -> Option<RawDiv> {
   Builder::new(SYMBOLS.get()?)
      .zoomed()
      .text_line_weighted(text, color_hsla, font_px, weight)
}

/// `prepared` drawn like a message's text, in Discord's text color.
pub fn markup_div(
   prepared: &crate::markup::Prepared,
   look: &phoenix_runtime::MarkupLook,
   color: Option<[f32; 4]>,
) -> Option<RawDiv> {
   let b = Builder::new(SYMBOLS.get()?);
   Some(markup::draw_look(&b, prepared, look, color))
}

/// `prepared` in `color`, at the size of a table's text in a message.
pub fn small_text_div(prepared: &crate::markup::Prepared, color: [f32; 4]) -> Option<RawDiv> {
   Some(markup::draw(
      &Builder::new(SYMBOLS.get()?).zoomed(),
      prepared,
      0,
      Some(color),
   ))
}

/// `prepared` as one version of a message, see [`markup::draw_version`].
pub fn version_div(
   prepared: &crate::markup::Prepared,
   look: VersionLook<'_>,
) -> Option<RawDiv> {
   Some(markup::draw_version(
      &Builder::new(SYMBOLS.get()?).zoomed(),
      prepared,
      look,
   ))
}

/// `prepared` at the size of a message's own text, all of it in `color` when
/// there is one.
pub fn message_text_div(
   prepared: &crate::markup::Prepared,
   color: Option<[f32; 4]>,
   note: Option<&str>,
) -> Option<RawDiv> {
   Some(markup::draw_message(
      &Builder::new(SYMBOLS.get()?).zoomed(),
      prepared,
      color,
      note,
   ))
}

pub fn write_any(div: RawDiv, sret: *mut RawAnyElement) {
   if let Some(sym) = SYMBOLS.get() {
      Builder::new(sym).write_any(div, sret);
   }
}

/// Moves `element` into the children `SmallVec` at `children`, of a live
/// `Div`, with Discord's own `push`.
pub fn push_child(children: *mut c_void, element: &mut RawAnyElement) -> bool {
   let Some(push) = SYMBOLS.get().and_then(|sym| sym.div_push_any) else {
      return false;
   };
   // SAFETY: the caller hands a live `Div`'s children; `push` moves the
   // element into them.
   unsafe { push(children, element) };
   true
}

/// `div` as an `AnyElement`.
pub fn div_any(div: RawDiv) -> Option<RawAnyElement> {
   let sym = SYMBOLS.get()?;
   let mut any = MaybeUninit::<RawAnyElement>::uninit();
   Builder::new(sym).write_any(div, any.as_mut_ptr());
   // SAFETY: `Div::into_any_element` wrote the whole element.
   Some(unsafe { any.assume_init() })
}

/// 0xRRGGBB for a color, whatever its opacity.
pub fn hsla_to_rgb([h, s, l, _]: [f32; 4]) -> u32 {
   let reach = s * l.min(1.0 - l);
   let channel = |from: f32| {
      let at = h.mul_add(12.0, from) % 12.0;
      let share = reach.mul_add(-(at - 3.0).min(9.0 - at).clamp(-1.0, 1.0), l);
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "clamped to a byte"
      )]
      let byte = (share * 255.0).round().clamp(0.0, 255.0) as u8;
      byte
   };
   u32::from_be_bytes([0, channel(0.0), channel(8.0), channel(4.0)])
}

/// Converts 32-bit ARGB (`0xAARRGGBB`) into GPUI's `[h, s, l, a]`
/// (`0.0..=1.0`).
#[expect(clippy::many_single_char_names, reason = "the HSL formula's own names")]
pub fn argb_to_hsla(argb: u32) -> [f32; 4] {
   let [alpha, r, g, b] = argb.to_be_bytes().map(|byte| f32::from(byte) / 255.0);
   let a = if alpha == 0.0 && argb != 0 {
      1.0
   } else {
      alpha
   };

   let max = r.max(g).max(b);
   let min = r.min(g).min(b);
   let delta = max - min;
   let l = f32::midpoint(max, min);

   let (h, s) = if delta == 0.0 {
      (0.0, 0.0)
   } else {
      let s = delta / (1.0 - 2.0f32.mul_add(l, -1.0).abs());
      let mut h = if (max - r).abs() < f32::EPSILON {
         ((g - b) / delta) % 6.0
      } else if (max - g).abs() < f32::EPSILON {
         (b - r) / delta + 2.0
      } else {
         (r - g) / delta + 4.0
      };
      h /= 6.0;
      if h < 0.0 {
         h += 1.0;
      }
      (h, s)
   };
   [h, s, l, a]
}

/// Stores a closure's boxed capture in a host Rc. The supplied vtable must drop the Box.
pub fn alloc_rc_box<T>(capture: Box<T>) -> Option<*mut RcInner> {
   let rc = alloc_rc_u64(0)?;
   // SAFETY: the newly allocated Rc has one pointer-sized, aligned data word.
   unsafe { (&raw mut (*rc).action_id).cast::<*mut T>().write(Box::into_raw(capture)) };
   Some(rc)
}

/// Allocates an `RcInner { strong: 1, weak: 1, action_id: value }` on
/// `Discord.exe`'s own heap so Discord's `Rc::drop` frees it cleanly.
pub fn alloc_rc_u64(value: u64) -> Option<*mut RcInner> {
   SYMBOLS.get().map(|sym| rc_u64(sym, value))
}

/// Discord's allocator is only located on x86-64.
#[cfg(not(x86_desktop))]
pub const fn alloc_box_usize(_value: usize) -> Option<*mut usize> {
   None
}

/// Boxes `value` on Discord's own heap, for a `Box<usize>` Discord frees.
#[cfg(x86_desktop)]
#[expect(clippy::cast_ptr_alignment, reason = "allocated with usize's alignment")]
pub fn alloc_box_usize(value: usize) -> Option<*mut usize> {
   let sym = SYMBOLS.get()?;
   // SAFETY: Discord's `alloc_or_oom(align, size)`, which aborts rather than
   // return null.
   unsafe {
      let ptr = (sym.alloc_or_oom)(align_of::<usize>(), size_of::<usize>()).cast::<usize>();
      ptr.write(value);
      Some(ptr)
   }
}

#[expect(
   clippy::cast_ptr_alignment,
   reason = "allocated with `RcInner`'s alignment"
)]
fn rc_u64(sym: &GpuiSymbols, value: u64) -> *mut RcInner {
   // SAFETY: Discord's `alloc_or_oom(align, size)`, which aborts rather than
   // return null, for a 24-byte `RcInner` laid out like `RcBox<u64>`.
   unsafe {
      let ptr = (sym.alloc_or_oom)(align_of::<RcInner>(), size_of::<RcInner>()).cast::<RcInner>();
      ptr.write(RcInner {
         strong:    1,
         weak:      1,
         action_id: value,
      });
      ptr
   }
}

/// Whether `div_push_any` resolved, which every native modal needs to take
/// Discord's own `Modal` element as a child.
#[must_use]
pub fn supports_push_any() -> bool {
   SYMBOLS.get().is_some_and(|s| s.div_push_any.is_some())
}

/// Whether `div_push_any` and `str_into_any` resolved for native message
/// accessories.
#[must_use]
pub fn supports_accessories() -> bool {
   SYMBOLS
      .get()
      .is_some_and(|s| s.div_push_any.is_some() && s.str_into_any.is_some())
}

/// Wraps a rendered message row `RawAnyElement` in place with native GPUI
/// accessory lines underneath, its `marks` beside its text and an optional
/// tinted left accent bar.
pub fn wrap_with_accessories(
   sret: *mut RawAnyElement,
   header: &[Piece],
   marks: &[Piece],
   message: u64,
   lines: &[crate::accessories::RenderedAccessory],
   tint: Option<u32>,
   row: Option<u32>,
) -> bool {
   let muted = crate::mana_theme::color_to_hsla(
      crate::mana_theme::sunbird_palette().text_muted,
      Some(0.85),
   );

   let Some(sym) = SYMBOLS.get() else {
      return false;
   };
   if sym.div_push_any.is_none() || sym.str_into_any.is_none() {
      return false;
   }
   let b = Builder::new(sym).zoomed();

   // SAFETY: takes ownership of the original rendered `AnyElement` out of
   // `sret`; we write the replacement `AnyElement` back into `sret` before
   // returning.
   let mut orig = unsafe { ptr::read(sret) };

   let mut outer = b.v_stack(2.0);
   if let Some(argb) = tint {
      let hsla = argb_to_hsla(argb);
      // The text color is inherited by child text runs.
      b.style_div(&mut outer, |s| {
         s.hsla(s.at.text_color, hsla);
         // A faint wash of the tint behind the whole row.
         let [h, sat, l, _] = hsla;
         s.solid_background([h, sat, l, 0.12]);
      });
   } else if let Some(argb) = row {
      let hsla = argb_to_hsla(argb);
      b.style_div(&mut outer, |s| s.solid_background(hsla));
   }
   if !b.push_any(&mut outer, &mut orig) {
      // SAFETY: restore original element if push failed.
      unsafe { ptr::write(sret, orig) };
      return false;
   }

   // The timestamp leaves room for one icon. Text needs its own line.
   let hovered = mark_layer(&b, marks);
   let under = header
      .iter()
      .chain(
         marks
            .iter()
            .filter(|mark| under_content(mark, hovered.is_some())),
      )
      .cloned()
      .collect::<Vec<_>>();
   if !under.is_empty() || !lines.is_empty() {
      let mut acc_box = b.v_stack(2.0);
      // Indent accessories under the message text column, which starts
      // 4.5rem into the row: 72px at 100% zoom and 79px at 110%, as Discord's
      // zoom sets the rem size.
      b.style_div(&mut acc_box, |s| {
         const ALIGN_START: u8 = 2;
         let [_, right, bottom, left] = s.at.padding;
         s.set(s.at.align_items, ALIGN_START);
         s.length(right, gpui_rems(1.0));
         s.length(bottom, gpui_rems(0.25));
         s.length(left, gpui_rems(4.5));
      });
      if !under.is_empty() {
         acc_box = b.push_div(acc_box, inline_row(&b, &under, 12.0));
      }
      for line in lines {
         let color = line.color();
         let hsla = color.map_or(muted, argb_to_hsla);
         let markup = line
            .markup
            .as_ref()
            .map(|markup| markup::draw(&b, markup, message, color.map(argb_to_hsla)));
         if line.owner.is_some()
            && let Some(icons) = icon_row(&b, &line.icons, hsla, 12.0)
         {
            let mut row = b.h_row_gap(zoomed(4.0), false);
            row = b.push_div(row, icons);
            if !line.text.is_empty()
               && let Some(text) = markup.or_else(|| b.text_line(&line.text, hsla, 12.0))
            {
               row = b.push_div(row, text);
            }
            acc_box = b.push_decoration(acc_box, row, line.owner);
         } else if let Some(drawn) = markup {
            acc_box = b.push_decoration(acc_box, drawn, line.owner);
         } else {
            for subline in line.text.lines().filter(|line| !line.is_empty()) {
               if let Some(div) = b.text_line(subline, hsla, 12.0) {
                  acc_box = b.push_decoration(acc_box, div, line.owner);
               }
            }
         }
      }
      outer = b.push_div(outer, acc_box);
   }
   if let Some(layer) = hovered {
      outer = b.push_div(outer, layer);
   }

   if let Some(argb) = tint {
      // A left border would push the row's content 3px right of untinted
      // rows, so the accent bar floats over the row's edge instead.
      let mut bar = b.raw_div();
      b.style_div(&mut bar, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&[s.at.inset[0], s.at.inset[2], s.at.inset[3]], gpui_px(0.0));
         s.length(s.at.size[0], gpui_px(3.0));
         s.solid_background(argb_to_hsla(argb));
      });
      outer = b.push_div(outer, bar);
   }

   b.write_any(outer, sret);
   true
}

/// The first icon of `marks`, with the layers drawn over it.
#[cfg(x86_desktop)]
fn beside_time(marks: &[Piece]) -> Option<Piece> {
   let mark = marks.iter().find(|mark| !mark.icons.is_empty())?;
   let first = layered(&mark.icons).next()?.to_vec();
   Some(Piece {
      text: String::new(),
      icons: first,
      ..mark.clone()
   })
}

const fn under_content(mark: &Piece, hovered: bool) -> bool {
   if mark.icons.is_empty() {
      !mark.text.is_empty()
   } else {
      !hovered
   }
}

/// A single icon to the left of the timestamp on rows without a header.
#[cfg(x86_desktop)]
fn mark_layer(b: &Builder, marks: &[Piece]) -> Option<RawDiv> {
   /// Set once a layer took no hover style, after which none is tried.
   static BROKEN: OnceLock<()> = OnceLock::new();

   // At 16px per rem the timestamp can start at 13px. A font size of
   // 8px gives an 11px icon, with 2px to spare. Both scale with the row.
   const MARK_PX: f32 = 8.0;
   const MARK_TOP: f32 = 7.5 / 16.0;

   if marks.is_empty() || BROKEN.get().is_some() || SVG.get().is_none() || !supports_hover_style() {
      return None;
   }
   let mark = beside_time(marks)?;
   let mut layer = b.raw_div();
   b.style_div(&mut layer, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.length(s.at.padding[0], gpui_rems(MARK_TOP));
      s.float(s.at.opacity, 0.0);
   });
   if !hover_style(&mut layer, "sunbird-message-mark", |s| s.float(s.at.opacity, 1.0)) {
      // ponytail: leaks this Div, then stops trying.
      let _ = BROKEN.set(());
      log::warn!("message marks: no native hover style, so they draw under the content");
      return None;
   }
   let mark = inline_row(b, &[mark], MARK_PX);
   Some(b.push_div(layer, mark))
}

#[cfg(not(x86_desktop))]
const fn mark_layer(_b: &Builder, _marks: &[Piece]) -> Option<RawDiv> {
   None
}

/// Muted accessory text, for lines without a color of their own.
fn accessory_muted() -> [f32; 4] {
   crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().text_muted, Some(0.85))
}

/// One piece of an inline accessory: SVG icons when it has them and the build
/// can draw them, else its text.
#[derive(Clone, Debug)]
pub struct Piece {
   pub text:  String,
   pub color: Option<u32>,
   /// A theme color, before `color`.
   pub theme: Option<String>,
   pub icons: Vec<Icon>,
   /// The pressable wasm decorator that drew it and the item it drew on.
   pub press: Option<(u64, u64)>,
   /// Draws `text` as Discord's filled tag, in `color` or the theme's brand
   /// color.
   pub tag:   bool,
   /// Draws `text` as Discord's number badge, in the same colors.
   pub badge: bool,
   /// The decorator that drew it on a message, told of a click on it.
   pub owner: Option<DecorationHit>,
   /// Shown over its text while the pointer rests on it.
   pub tip:   Option<Tip>,
   pub slant: Slant,
}

/// How a piece's text is drawn past its color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slant {
   pub italic: bool,
   /// How many percent as opaque it is, all without one.
   pub dim:    Option<u8>,
}

impl Slant {
   pub fn of(piece: Option<&phoenix_runtime::PieceDetail>) -> Self {
      piece.map_or_else(Self::default, |piece| {
         Self {
            italic: piece.italic,
            dim:    piece.opacity,
         }
      })
   }

   pub fn apply(self, s: &Style) {
      if self.italic
         && let Some(field) = s.at.font_style
      {
         s.set(field, markup::ITALIC);
      }
      if let Some(dim) = self.dim {
         s.float(s.at.opacity, f32::from(dim.min(100)) / 100.0);
      }
   }
}

/// A tooltip's text, with a number that keeps its element's id apart from
/// other tooltips' ids.
#[derive(Clone, Debug)]
pub struct Tip {
   pub text: Arc<str>,
   at:       u16,
   /// Which of the elements that share it.
   part:     u8,
}

/// Rows compare what they show, and a tooltip drawn anew shows the same.
impl PartialEq for Tip {
   fn eq(&self, other: &Self) -> bool {
      self.text == other.text
   }
}

impl Eq for Tip {}

impl Tip {
   /// `None` for an empty text, which would show an empty bubble.
   pub fn new(text: &str) -> Option<Self> {
      /// Ids stay for good, so they are used again past this many.
      const IDS: u16 = 4096;
      static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
      let text = text.trim();
      (!text.is_empty()).then(|| {
         Self {
            text: text.into(),
            at:   NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % IDS,
            part: 0,
         }
      })
   }

   /// Goes on as `old`'s, so the tooltip stays up while its text changes.
   pub const fn stand_in(&mut self, old: &Self) {
      self.at = old.at;
      self.part = old.part;
   }

   /// The same for one more element of what it is on, its `at`th.
   #[must_use]
   pub fn part(&self, at: usize) -> Self {
      /// Later words of a long text share theirs.
      const PARTS: u8 = 32;
      Self {
         part: u8::try_from(at).unwrap_or(u8::MAX) % PARTS,
         ..self.clone()
      }
   }

   /// The name of the element it is on.
   pub fn id(&self) -> String {
      format!("sunbird-tip-{}-{}", self.at, self.part)
   }

   /// `cell` with the tooltip over it, or alone where Mana's `Clickable` was
   /// not found.
   fn over(&self, cell: RawDiv) -> Option<RawAnyElement> {
      crate::composer::buttons::with_tooltip(cell, &self.id(), &self.text)
   }
}

/// An icon a plugin rendered: asset paths from [`crate::icons::register`], one
/// per frame shown `frame_ms` apart (one for a still icon), in `color`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
   pub frames:   Arc<[&'static str]>,
   pub frame_ms: u32,
   pub color:    Option<u32>,
   /// An image the plugin may load, drawn as it is in place of the frames
   /// where [`inline_row`] can draw images.
   pub uri:      Option<Arc<str>>,
   /// The image's corner radius in pixels, at most half its size, which
   /// draws it round.
   pub radius:   u8,
   /// Drawn over the icon before it, as one more layer of it.
   pub over:     bool,
   /// Shown while the pointer rests on it.
   pub tip:      Option<Tip>,
}

impl Piece {
   /// The color it gets now, its theme color first.
   fn shown_color(&self) -> Option<u32> {
      crate::names::themed(self.theme.as_deref(), self.color)
   }
}

/// `icons` in runs that draw as one: an icon and the layers over it.
pub fn layered(icons: &[Icon]) -> impl Iterator<Item = &[Icon]> {
   icons.chunk_by(|_, next| next.over)
}

impl Icon {
   /// The frame to draw now.
   pub fn path(&self) -> &'static str {
      let at = now_ms() / u64::from(self.frame_ms.max(1));
      let len = self.frames.len() as u64;
      usize::try_from(at % len.max(1)).map_or(self.frames[0], |idx| self.frames[idx])
   }
}

/// GPUI's `Svg` builders and layout, resolved by [`locate_svg`].
struct SvgSymbols {
   new:       SvgNewFn,
   path:      SvgPathFn,
   into_any:  SvgIntoAnyFn,
   style_box: usize,
}

type RawSvg = Scratch<{ layout::SVG_CAP }>;
type SvgNewFn = unsafe extern "C" fn(*mut RawSvg, *const c_void) -> *mut RawSvg;
type SvgPathFn = unsafe extern "C" fn(*mut RawSvg, *mut RawSvg, *const u8, usize) -> *mut RawSvg;
type SvgIntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut RawSvg) -> *mut RawAnyElement;

static SVG: OnceLock<SvgSymbols> = OnceLock::new();

/// `Svg::path`'s own address in Discord's image, before [`sret_wrap`] gives it
/// the arm64 trampoline: hooks need code inside the image, and the wrapper is
/// a separate allocation.
static SVG_PATH: OnceLock<usize> = OnceLock::new();

/// Where `Svg::path` starts, which the loader hooks to redirect Mana icons.
pub fn svg_path_target() -> Option<usize> {
   SVG_PATH.get().copied()
}

/// Resolves the `Svg` builders, after [`locate()`].
pub fn locate_svg(ix: &crate::located::LazyIndex<'_>) {
   let located = crate::located::get("svg::svg_builders", || svg_builders(ix)).and_then(|svg| {
      let raw_path = svg.path;
      Ok((
         raw_path,
         SvgBuilders {
            new: sret_wrap(svg.new)?,
            path: sret_wrap(svg.path)?,
            into_any: sret_wrap(svg.into_any)?,
            ..svg
         },
      ))
   });
   let (raw_path, found) = match located {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop gpui: {err}, icons fall back to text");
         return;
      },
   };
   if found.size > layout::SVG_CAP {
      log::warn!(
         "desktop gpui: Svg is {:#x} bytes, over {:#x}",
         found.size,
         layout::SVG_CAP
      );
      return;
   }
   // SAFETY: decoded from the code drawing a bundled icon, which calls them
   // with these Rust-ABI signatures.
   let symbols = unsafe {
      SvgSymbols {
         new:       std::mem::transmute::<usize, SvgNewFn>(found.new),
         path:      std::mem::transmute::<usize, SvgPathFn>(found.path),
         into_any:  std::mem::transmute::<usize, SvgIntoAnyFn>(found.into_any),
         style_box: found.style_box,
      }
   };
   let _ = SVG_PATH.set(raw_path);
   let _ = SVG.set(symbols);
   log::info!("desktop gpui: resolved Svg builders {found:x?}");
}

/// Mana's `Select` builders, resolved by [`locate_select`].
struct SelectSymbols {
   new:         SelectNewFn,
   options:     SelectMoveFn,
   value:       SelectMoveFn,
   into_any:    SelectIntoAnyFn,
   option_new:  OptionNewFn,
   option_push: VecPusher,
   on_change:   usize,
}

type RawSelect = Scratch<{ layout::SCRATCH_CAP }>;
/// A `Vec` or `String`: capacity, pointer, length.
type RawVec = [usize; 3];
type SelectNewFn = unsafe extern "C" fn(*mut RawSelect, *const u8, usize) -> *mut RawSelect;
/// `options` and `value`, each moving `self` and its `RawVec` argument in.
type SelectMoveFn =
   unsafe extern "C" fn(*mut RawSelect, *mut RawSelect, *mut RawVec) -> *mut RawSelect;
type SelectIntoAnyFn =
   unsafe extern "C" fn(*mut RawAnyElement, *mut RawSelect, *const c_void) -> *mut RawAnyElement;
type OptionNewFn =
   unsafe extern "C" fn(*mut RawSelect, *const u8, usize, *mut SharedString) -> *mut RawSelect;

static SELECT: OnceLock<SelectSymbols> = OnceLock::new();

/// Resolves Mana's `Select`, after [`locate()`]. Without it selects stay our
/// own dropdown.
pub fn locate_select(ix: &crate::located::LazyIndex<'_>) {
   let located = crate::located::get("select::select", || select::select(ix)).and_then(|s| {
      Ok(select::Select {
         new: sret_wrap(s.new)?,
         options: sret_wrap(s.options)?,
         value: sret_wrap(s.value)?,
         into_any: sret_wrap(s.into_any)?,
         option_new: sret_wrap(s.option_new)?,
         ..s
      })
   });
   let found = match located {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop gpui: {err}, selects stay Cindercord's");
         return;
      },
   };
   if found.size > layout::SCRATCH_CAP || found.option_size > layout::SCRATCH_CAP {
      log::warn!("desktop gpui: Select is {:#x} bytes, over {:#x}", found.size, layout::SCRATCH_CAP);
      return;
   }
   // SAFETY: decoded from the devtools Krisp picker, which calls them with
   // these Rust-ABI signatures.
   let symbols = unsafe {
      SelectSymbols {
         new:         std::mem::transmute::<usize, SelectNewFn>(found.new),
         options:     std::mem::transmute::<usize, SelectMoveFn>(found.options),
         value:       std::mem::transmute::<usize, SelectMoveFn>(found.value),
         into_any:    std::mem::transmute::<usize, SelectIntoAnyFn>(found.into_any),
         option_new:  std::mem::transmute::<usize, OptionNewFn>(found.option_new),
         option_push: VecPusher::new(found.option_push),
         on_change:   found.on_change,
      }
   };
   let _ = SELECT.set(symbols);
   log::info!("desktop gpui: resolved Select builders {found:x?}");
}

/// A native Mana `Select` over `labels`, showing `chosen`, whose `on_change`
/// calls `vtbl` with `action_id` and the picked option's index as its value.
pub fn native_select(
   id: &str,
   labels: &[&str],
   chosen: Option<usize>,
   vtbl: *const RcFnVtbl,
   action_id: u64,
) -> Option<RawAnyElement> {
   let sel = SELECT.get()?;
   let sym = SYMBOLS.get()?;
   let rc_ptr = alloc_rc_u64(action_id)?;
   let id = intern(id);
   let mut options: RawVec = [0, align_of::<u64>(), 0];
   for (at, label) in labels.iter().enumerate() {
      let value = intern(&at.to_string());
      let mut label = SharedString::from_str(label);
      let mut option = RawSelect::zeroed();
      // SAFETY: builds a `SelectOption` in a buffer `locate_select` checked
      // fits it, moving `label` in, then moves it onto the end of `options`,
      // which Discord's own `push` grows.
      unsafe {
         (sel.option_new)(&raw mut option, value.as_ptr(), value.len(), &raw mut label);
         sel.option_push.push((&raw mut options).cast(), (&raw mut option).cast());
      }
   }
   // `Option<String>`, `None` in the capacity's niche.
   let mut value: RawVec = match chosen {
      Some(at) => {
         let text = at.to_string();
         let buf = host_alloc(text.len(), 1)?;
         // SAFETY: `buf` holds `text.len()` bytes from Discord's allocator, so
         // the `String` Discord takes frees it.
         unsafe { ptr::copy_nonoverlapping(text.as_ptr(), buf, text.len()) };
         [text.len(), buf as usize, text.len()]
      },
      None => [1 << 63, 0, 0],
   };
   let mut a = RawSelect::zeroed();
   let mut b = RawSelect::zeroed();
   // SAFETY: each builder moves the `Select` from one buffer that fits it into
   // the other; `options` and `value` move their allocations in.
   unsafe {
      (sel.new)(&raw mut a, id.as_ptr(), id.len());
      (sel.options)(&raw mut b, &raw mut a, &raw mut options);
      (sel.value)(&raw mut a, &raw mut b, &raw mut value);
   }
   // The default `on_change` is `None`, which owns nothing.
   a.put(sel.on_change, rc_ptr);
   a.put(sel.on_change + 8, vtbl);
   let mut out = MaybeUninit::<RawAnyElement>::uninit();
   // SAFETY: moves the `Select` into a 32-byte `AnyElement`.
   unsafe {
      (sel.into_any)(out.as_mut_ptr(), &raw mut a, sym.caller_loc);
      Some(out.assume_init())
   }
}

/// The text of a `SharedString` Discord lends a callback.
///
/// # Safety
/// `ss` points to a live `SharedString`.
pub unsafe fn shared_str(ss: *const SharedString) -> Option<String> {
   // SAFETY: the caller's live `SharedString`, whose text lives with it.
   let bytes = unsafe {
      let (text, len) = SharedString::text_at(ss.cast())?;
      slice::from_raw_parts(text, len)
   };
   str::from_utf8(bytes).ok().map(str::to_owned)
}

/// GPUI's `Img` builders, resolved by [`locate_img`].
struct ImgSymbols {
   new:       ImgNew,
   into_any:  ImgIntoAnyFn,
   style_box: usize,
}

type RawImg = Scratch<{ layout::IMG_CAP }>;
type ImgNewFn = unsafe extern "C" fn(*mut RawImg, *const u8, usize) -> *mut RawImg;
/// `img(out, ptr, len, cx)` on builds that pass it `&mut App`.
type ImgNewCxFn = unsafe extern "C" fn(*mut RawImg, *const u8, usize, *mut c_void) -> *mut RawImg;
type ImgIntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut RawImg) -> *mut RawAnyElement;

/// `img(&str)`, with `&mut App` after the string where the build takes it.
#[derive(Clone, Copy)]
enum ImgNew {
   Plain(ImgNewFn),
   WithCx(ImgNewCxFn),
}

static IMG: OnceLock<ImgSymbols> = OnceLock::new();

/// Whether images from the web can be drawn.
pub fn draws_images() -> bool {
   IMG.get().is_some()
}

thread_local! {
   /// The `&mut gpui::App` the active render detour on this thread was handed,
   /// which `img` takes on builds where [`ImgNew::WithCx`].
   static APP: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) };
}

/// The `App` last seen. The process has one, which never moves.
static KNOWN_APP: std::sync::atomic::AtomicPtr<c_void> =
   std::sync::atomic::AtomicPtr::new(ptr::null_mut());

/// The process's `App`, null before anything drew with it. Only for a detour
/// on the render thread which is not handed one.
pub fn known_app() -> *mut c_void {
   KNOWN_APP.load(std::sync::atomic::Ordering::Acquire)
}

/// Keeps `app` on this thread while `build` runs, restoring any outer render's
/// `App` on return or unwind, so [`image_any`] passes a live `&mut App` to
/// `img` on builds that take one.
pub fn with_app<T>(app: *mut c_void, build: impl FnOnce() -> T) -> T {
   struct Guard(*mut c_void);
   impl Drop for Guard {
      fn drop(&mut self) {
         APP.set(self.0);
      }
   }
   if !app.is_null() {
      KNOWN_APP.store(app, std::sync::atomic::Ordering::Release);
   }
   let _guard = Guard(if app.is_null() {
      APP.get()
   } else {
      APP.replace(app)
   });
   build()
}

/// Resolves the `Img` builders, after [`locate()`].
pub fn locate_img(ix: &crate::located::LazyIndex<'_>) {
   let Some(sym) = SYMBOLS.get() else {
      return;
   };
   let div = sym.layout.div;
   let found = match crate::located::get("image::img_builders", || {
      locate::image::img_builders(ix, &div)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop gpui: {err}, images are not drawn");
         return;
      },
   };
   if found.size > layout::IMG_CAP {
      log::warn!(
         "desktop gpui: Img is {:#x} bytes, over {:#x}",
         found.size,
         layout::IMG_CAP
      );
      return;
   }
   let entries = sret_wrap(found.new).and_then(|new| Ok((new, sret_wrap(found.into_any)?)));
   let (new, into_any) = match entries {
      Ok(entries) => entries,
      Err(err) => {
         log::warn!("desktop gpui: {err}, images are not drawn");
         return;
      },
   };
   // SAFETY: decoded from Discord's calls drawing bundled images, which pass
   // `(out, ptr, len)`, and `(out, ptr, len, cx)` where `takes_cx` found `img`
   // reading `cx`.
   let new = unsafe {
      if found.takes_cx {
         ImgNew::WithCx(std::mem::transmute::<usize, ImgNewCxFn>(new))
      } else {
         ImgNew::Plain(std::mem::transmute::<usize, ImgNewFn>(new))
      }
   };
   // SAFETY: decoded from Discord's calls moving an `Img` out.
   let symbols = ImgSymbols {
      new,
      into_any: unsafe { std::mem::transmute::<usize, ImgIntoAnyFn>(into_any) },
      style_box: found.style_box,
   };
   let _ = IMG.set(symbols);
   log::info!("desktop gpui: resolved Img builders {found:x?}");
}

/// An `img(source)` of `width` by `height` pixels with corners rounded by
/// `radius`, as an `AnyElement`. A source that parses as a URL is fetched by
/// GPUI's HTTP client, anything else is read through Discord's asset loader.
pub fn image_any(source: &str, width: f32, height: f32, radius: f32) -> Option<RawAnyElement> {
   image_sized(source, gpui_px(width), gpui_px(height), gpui_px(radius))
}

/// [`image_any`] at the start of its parent and out of the flow, where GPUI
/// keeps a tall picture to `height`.
pub fn image_fitted(source: &str, width: f32, height: f32, radius: f32) -> Option<RawAnyElement> {
   image_styled(source, |s| {
      s.length(s.at.size[0], gpui_px(width));
      s.length(s.at.size[1], gpui_px(height));
      s.lengths(&s.at.corner_radii, gpui_px(radius));
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(0.0));
   })
}

/// [`image_any`] taking encoded [`gpui_px`] or [`gpui_rems`] lengths.
pub fn image_sized(source: &str, width: u64, height: u64, radius: u64) -> Option<RawAnyElement> {
   image_styled(source, |s| {
      s.length(s.at.size[0], width);
      s.length(s.at.size[1], height);
      s.lengths(&s.at.corner_radii, radius);
      s.float(s.at.flex_shrink, 0.0);
   })
}

/// An `img(source)`, read as [`image_any`] does, with `style` written.
pub fn image_styled(source: &str, style: impl FnOnce(&Style)) -> Option<RawAnyElement> {
   let sym = SYMBOLS.get()?;
   let img = IMG.get()?;
   let mut built = RawImg::zeroed();
   // SAFETY: `img()` builds into a buffer that fits an `Img` and copies
   // `source` into a string of its own. Where it takes `&mut App`, it gets the
   // live one [`with_app`] scoped to this render, and skips drawing without it.
   match img.new {
      ImgNew::Plain(new) => unsafe { new(&raw mut built, source.as_ptr(), source.len()) },
      ImgNew::WithCx(new) => {
         let app = APP.get();
         if app.is_null() {
            return None;
         }
         unsafe { new(&raw mut built, source.as_ptr(), source.len(), app) }
      },
   };
   // SAFETY: the `Img`'s boxed `StyleRefinement`, at the offset decoded from
   // `Img` style setters, which the locator bounds by the `Img`'s size and
   // `locate_img` by `IMG_CAP`.
   let ptr = unsafe {
      built
         .as_mut_ptr()
         .add(img.style_box)
         .cast::<*mut u8>()
         .read_unaligned()
   };
   if !ptr.is_null() {
      style(&Style {
         ptr,
         at: &sym.layout.style,
      });
   }
   let mut any = MaybeUninit::<RawAnyElement>::uninit();
   // SAFETY: moves the `Img` into a 32-byte `AnyElement`.
   unsafe {
      (img.into_any)(any.as_mut_ptr(), &raw mut built);
      Some(any.assume_init())
   }
}

/// Whether icons can be drawn.
pub fn svg_ready() -> bool {
   SVG.get().is_some() && SYMBOLS.get().is_some()
}

/// An `svg().path(path)` of `px` pixels filled with `color`, as an
/// `AnyElement`.
fn svg_icon(
   b: &Builder,
   svg: &SvgSymbols,
   path: &'static str,
   size: u64,
   color: [f32; 4],
) -> RawAnyElement {
   let mut fresh = RawSvg::zeroed();
   let mut icon = RawSvg::zeroed();
   // SAFETY: `svg()` builds into a buffer that fits an `Svg`, and `path` moves
   // it into the second with a `'static` path.
   unsafe {
      (svg.new)(&raw mut fresh, b.sym.caller_loc);
      (svg.path)(&raw mut icon, &raw mut fresh, path.as_ptr(), path.len());
   }
   // SAFETY: the `Svg`'s boxed `StyleRefinement`, at the decoded offset.
   let style = unsafe {
      icon
         .as_mut_ptr()
         .add(svg.style_box)
         .cast::<*mut u8>()
         .read_unaligned()
   };
   if !style.is_null() {
      let s = Style {
         ptr: style,
         at:  &b.sym.layout.style,
      };
      s.lengths(&s.at.size, size);
      s.float(s.at.flex_shrink, 0.0);
      s.hsla(s.at.text_color, color);
   }
   let mut any = MaybeUninit::<RawAnyElement>::uninit();
   // SAFETY: moves the `Svg` into a 32-byte `AnyElement`.
   unsafe {
      (svg.into_any)(any.as_mut_ptr(), &raw mut icon);
      any.assume_init()
   }
}

/// `pieces` side by side in a row: each piece's icons when it has any and
/// they can be drawn, else its text. An icon's image is drawn in place of its
/// SVG where the render's `App` is known ([`with_app`]) or not needed.
fn inline_row(b: &Builder, pieces: &[Piece], font_px: f32) -> RawDiv {
   inline_row_weighted(b, pieces, font_px, None)
}

/// The text size of pieces after a member's or DM recipient's name, in px at
/// 100% zoom.
pub const NAME_PIECE_PX: f32 = 13.0;

/// `pieces` in a row, as after a name.
#[cfg(x86_desktop)]
pub fn pieces_row(pieces: &[Piece]) -> Option<RawDiv> {
   Some(inline_row(&Builder::new(SYMBOLS.get()?), pieces, NAME_PIECE_PX))
}

/// The box an icon gets in a row of `font_px` text, in px at 100% zoom.
pub const fn icon_px(font_px: f32) -> f32 {
   font_px + 3.0
}

/// The text size whose icons get a box of `icon` px, [`icon_px`] turned around.
const fn icon_font_px(icon: f32) -> f32 {
   icon - icon_px(0.0)
}

fn icon_row(b: &Builder, glyphs: &[Icon], hsla: [f32; 4], font_px: f32) -> Option<RawDiv> {
   let svg = SVG.get().filter(|_| !glyphs.is_empty())?;
   let size = icon_px(font_px);
   let icon_size = zoomed(size);
   let mut icons = b.h_row_gap(zoomed(2.0), false);
   let drawn = |icon: &Icon| {
      let radius = zoomed(f32::from(icon.radius).min(size / 2.0));
      let image = icon
         .uri
         .as_deref()
         .and_then(|uri| image_sized(uri, icon_size, icon_size, radius));
      image.unwrap_or_else(|| {
         if icon.frames.len() > 1 {
            DREW_ANIMATED.set(true);
         }
         svg_icon(
            b,
            svg,
            icon.path(),
            icon_size,
            icon.color.map_or(hsla, argb_to_hsla),
         )
      })
   };
   for layers in layered(glyphs) {
      let mut element = drawn(&layers[0]);
      let tip = layers.iter().find_map(|icon| icon.tip.as_ref());
      if layers.len() == 1 && tip.is_none() {
         b.push_any(&mut icons, &mut element);
         continue;
      }
      let mut cell = b.raw_div();
      b.style_div(&mut cell, |s| {
         s.lengths(&s.at.size, icon_size);
         s.float(s.at.flex_shrink, 0.0);
      });
      b.push_any(&mut cell, &mut element);
      for layer in &layers[1..] {
         let mut holder = b.raw_div();
         b.style_div(&mut holder, |s| {
            s.set(s.at.position, POSITION_ABSOLUTE);
            s.lengths(&[s.at.inset[0], s.at.inset[3]], gpui_px(0.0));
         });
         b.push_any(&mut holder, &mut drawn(layer));
         cell = b.push_div(cell, holder);
      }
      icons = push_tipped(b, icons, cell, tip);
   }
   Some(icons)
}

/// [`inline_row`] with its text at `weight`, sized in rems so icons, text and
/// gaps follow Discord's zoom.
fn inline_row_weighted(b: &Builder, pieces: &[Piece], font_px: f32, weight: Option<f32>) -> RawDiv {
   let mut row = b.h_row_gap(zoomed(4.0), false);
   for piece in pieces {
      if let Some(press) = piece.press {
         let mut inner = inline_row_weighted(b, std::slice::from_ref(&Piece {
            press: None,
            ..piece.clone()
         }), font_px, weight);
         pressable_piece(&mut inner, press);
         row = b.push_div(row, inner);
         continue;
      }
      let hsla = piece.shown_color().map_or_else(accessory_muted, argb_to_hsla);
      if let Some(icons) = icon_row(b, &piece.icons, hsla, font_px) {
         row = b.push_decoration(row, icons, piece.owner);
      } else if piece.tag || piece.badge {
         if let Some(tag) = filled_tag(b, piece) {
            row = b.push_decoration(row, tag, piece.owner);
         }
      } else if !piece.text.is_empty()
         && let Some(line) = b.text_line_sized(
            &piece.text,
            hsla,
            zoomed(font_px),
            zoomed(font_px + 4.0),
            weight,
         )
      {
         let mut line = line;
         if piece.slant != Slant::default() {
            b.style_div(&mut line, |s| piece.slant.apply(s));
         }
         if let Some(tip) = &piece.tip {
            crate::double_click::listen_decoration(&mut line, piece.owner);
            row = push_tipped(b, row, line, Some(tip));
         } else {
            row = b.push_decoration(row, line, piece.owner);
         }
      }
   }
   row
}

/// `row` with `cell` added, under `tip` when there is one.
fn push_tipped(b: &Builder, mut row: RawDiv, cell: RawDiv, tip: Option<&Tip>) -> RawDiv {
   match tip {
      Some(tip) => {
         if let Some(mut element) = tip.over(cell) {
            b.push_any(&mut row, &mut element);
         }
         row
      },
      None => b.push_div(row, cell),
   }
}

/// How tall Discord draws the tag after a bot's name, in px. Only its text
/// follows the zoom.
const TAG_HEIGHT: f32 = 16.0;
const PILL_HEIGHT: f32 = 16.0;

/// `piece`'s text as Discord's tag after a bot's name: white on the brand
/// color.
fn filled_tag(b: &Builder, piece: &Piece) -> Option<RawDiv> {
   const JUSTIFY_CENTER: u8 = 4;
   const WHITE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
   if piece.text.is_empty() {
      return None;
   }
   let weight = if piece.badge { 700.0 } else { 600.0 };
   let mut tag = b.text_line_sized(&piece.text, WHITE, zoomed(12.0), gpui_px(TAG_HEIGHT), Some(weight))?;
   b.style_div(&mut tag, |s| {
      dress_tag(s, piece.shown_color());
      if piece.badge {
         s.lengths(&s.at.corner_radii, gpui_px(TAG_HEIGHT / 2.0));
         s.length(s.at.min_size[0], gpui_px(TAG_HEIGHT));
         s.set(s.at.display, DISPLAY_FLEX);
         s.set(s.at.justify_content, JUSTIFY_CENTER);
      }
   });
   Some(tag)
}

/// Dresses the node whose `StyleRefinement` is at `style` as [`filled_tag`],
/// with `lead` px before it. Tells whether it did.
///
/// # Safety
/// `style` is null or a live node's `StyleRefinement`, unshared.
pub unsafe fn style_tag(style: *mut u8, fill: Option<u32>, lead: f32) -> bool {
   let Some(sym) = SYMBOLS.get().filter(|_| !style.is_null()) else {
      return false;
   };
   // SAFETY: forwarded from the caller; nodes keep the refinement GPUI's
   // elements do, checked against its line height when it was located.
   let s = unsafe { Style::at(style, &sym.layout.style) };
   dress_tag(&s, fill);
   s.length(s.at.font_size, zoomed(12.0));
   s.length(s.at.line_height, gpui_px(TAG_HEIGHT));
   if let Some(field) = s.at.font_weight {
      s.float(field, 600.0);
   }
   s.length(s.at.margin[3], gpui_px(lead));
   true
}

/// Dresses the node whose `StyleRefinement` is at `style` as a pill after a
/// name, filled with `fill`. One with no text in it is `bare`. Tells whether it
/// did.
///
/// # Safety
/// As for [`style_tag`].
pub unsafe fn style_pill(style: *mut u8, fill: u32, bare: bool) -> bool {
   let Some(sym) = SYMBOLS.get().filter(|_| !style.is_null()) else {
      return false;
   };
   // SAFETY: forwarded from the caller.
   let s = unsafe { Style::at(style, &sym.layout.style) };
   let (before, after) = if bare { (2.0, 2.0) } else { (4.0, 6.0) };
   s.set(s.at.display, DISPLAY_FLEX);
   s.set(s.at.align_items, 4);
   s.lengths(&s.at.gap, at_zoom(4.0));
   s.length(s.at.size[1], at_zoom(PILL_HEIGHT));
   s.length(s.at.padding[3], at_zoom(before));
   s.length(s.at.padding[1], at_zoom(after));
   s.lengths(&s.at.corner_radii, at_zoom(4.0));
   s.solid_background(argb_to_hsla(fill));
   s.float(s.at.flex_shrink, 0.0);
   true
}

/// Dresses the node whose `StyleRefinement` is at `style` as the text of a
/// [`style_pill`]. Tells whether it did.
///
/// # Safety
/// As for [`style_tag`].
pub unsafe fn style_pill_text(style: *mut u8, size: f32) -> bool {
   const NOWRAP: u8 = 1;
   let Some(sym) = SYMBOLS.get().filter(|_| !style.is_null()) else {
      return false;
   };
   // SAFETY: forwarded from the caller.
   let s = unsafe { Style::at(style, &sym.layout.style) };
   s.length(s.at.font_size, at_zoom(size));
   s.length(s.at.line_height, at_zoom(PILL_HEIGHT));
   s.set(s.at.white_space, NOWRAP);
   s.float(s.at.flex_shrink, 0.0);
   if let Some(field) = s.at.font_weight {
      s.float(field, 600.0);
   }
   true
}

/// Whether the node whose `StyleRefinement` is at `style` spaces its children.
/// True where that can't be read.
///
/// # Safety
/// As for [`style_tag`].
#[cfg(x86_desktop)]
pub unsafe fn keeps_gap(style: *mut u8) -> bool {
   // `Some` of a pixel, rem or fraction length.
   const LAST_LENGTH: u32 = 2;
   let Some(sym) = SYMBOLS.get().filter(|_| !style.is_null()) else {
      return true;
   };
   // SAFETY: forwarded from the caller.
   let s = unsafe { Style::at(style, &sym.layout.style) };
   s.at.gap.iter().any(|&field| {
      let (Some(kind), Some(size)) = (s.read::<u32>(field), s.read::<f32>(field + 4)) else {
         return true;
      };
      kind <= LAST_LENGTH && size > 0.0
   })
}

/// The box of [`filled_tag`].
fn dress_tag(s: &Style, fill: Option<u32>) {
   s.solid_background(fill.map_or_else(
      || crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().accent, None),
      argb_to_hsla,
   ));
   s.lengths(&s.at.corner_radii, gpui_px(4.0));
   s.length(s.at.size[1], gpui_px(TAG_HEIGHT));
   s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(4.0));
   s.float(s.at.flex_shrink, 0.0);
}

/// The pressable pieces' `(decorator, item)` by the index their listeners
/// carry, so a press finds them again without GPUI owning any data. Rows draw
/// every frame, so a pair already listed keeps its index. Indices are never
/// handed out twice, so a listener left from before the table started over
/// finds nothing rather than another channel.
static PRESSABLE: LazyLock<Mutex<PressTable>> = LazyLock::new(|| Mutex::new(PressTable::default()));

#[derive(Default)]
struct PressTable {
   next:  usize,
   pairs: HashMap<usize, (u64, u64)>,
   index: HashMap<(u64, u64), usize>,
}

/// A press on a pressable decoration piece, see [`element_press`].
static PIECE_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(piece_press as *const c_void);

/// Makes `div` send a press to `press`'s decorator, under a pointing hand.
/// The press stops there, so the row under it does not open the channel.
pub fn pressable_piece(div: &mut RawDiv, press: (u64, u64)) {
   /// Pairs kept before the table starts over; old rows redraw within a
   /// frame and list theirs again.
   const MOST: usize = 4096;
   if !crate::modal::can_listen() {
      return;
   }
   let at = {
      let mut table = PRESSABLE.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(&at) = table.index.get(&press) {
         at
      } else {
         if table.pairs.len() >= MOST {
            table.pairs.clear();
            table.index.clear();
         }
         let at = table.next;
         table.next = table.next.wrapping_add(1) & (usize::MAX >> 1);
         table.pairs.insert(at, press);
         table.index.insert(press, at);
         at
      }
   };
   if crate::modal::listen_mouse_down(div, (at + 1) as *mut u8, &PIECE_PRESS_VTBL) {
      pointing(div);
   }
}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn piece_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE || !crate::modal::hovered(hitbox, window) {
         return;
      }
      let at = (data as usize).wrapping_sub(1);
      let Some(press) = PRESSABLE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .pairs
         .get(&at)
         .copied()
      else {
         return;
      };
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      decoration_pressed(press.0, press.1);
   });
}

/// Tells the plugin of pressable `decorator` that what it drew on `item` was
/// pressed.
pub fn decoration_pressed(decorator: u64, item: u64) {
   static WORKER: OnceLock<std::sync::mpsc::Sender<(u64, u64)>> = OnceLock::new();
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = std::sync::mpsc::channel::<(u64, u64)>();
      let _ = std::thread::Builder::new()
         .name("sunbird-decoration-press".to_owned())
         .spawn(move || {
            while let Ok((decorator, item)) = rx.recv() {
               phoenix_runtime::wasm_decoration_pressed(decorator, item);
            }
         });
      tx
   });
   let _ = worker.send((decorator, item));
}

thread_local! {
   /// Whether an animated icon was drawn since [`take_animation_drawn`] last
   /// asked.
   static DREW_ANIMATED: Cell<bool> = const { Cell::new(false) };
}

pub fn now_ms() -> u64 {
   static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
   u64::try_from(EPOCH.get_or_init(std::time::Instant::now).elapsed().as_millis())
      .unwrap_or(u64::MAX)
}

/// Whether an animated icon was drawn since the last call, so the render that
/// drew it asks GPUI for the next frame.
pub fn take_animation_drawn() -> bool {
   DREW_ANIMATED.replace(false)
}

/// A plugin view stays one row. After a name, keep runs of icons at full
/// width and clip the text between them. Without SVG support icons render
/// their fallback text, just as in `inline_row_weighted`.
pub fn append_pieces(div: *mut c_void, pieces: &[Piece], name_gap: Option<f32>) -> bool {
   let Some(sym) = SYMBOLS.get() else {
      return false;
   };
   let Some(push) = sym.div_push_any else {
      return false;
   };
   if div.is_null() || sym.str_into_any.is_none() {
      return false;
   }
   let b = Builder::new(sym);
   let icons = |piece: &Piece| name_gap.is_some() && SVG.get().is_some() && !piece.icons.is_empty();
   for (i, run) in pieces.chunk_by(|a, b| icons(a) == icons(b)).enumerate() {
      let mut row = inline_row(&b, run, NAME_PIECE_PX);
      if let Some(lead) = name_gap {
         b.style_div(&mut row, |style| {
            let gap = if i == 0 { lead } else { 4.0 };
            if gap > 0.0 {
               style.length(style.at.padding[3], zoomed(gap));
            }
            if icons(&run[0]) {
               style.float(style.at.flex_shrink, 0.0);
            } else {
               style.clip_name_suffix();
            }
         });
      }
      let mut any = MaybeUninit::<RawAnyElement>::uninit();
      b.write_any(row, any.as_mut_ptr());
      // SAFETY: the caller lends the live Div. Its children live at the
      // decoded offset and push moves each element into them.
      unsafe {
         let children = div.cast::<u8>().add(sym.layout.div.children).cast::<c_void>();
         push(children, any.as_mut_ptr());
      }
   }
   true
}

/// Wraps a rendered `RawAnyElement` in place with `rows` of pieces under it,
/// each row its pieces side by side, like Vencord's lines at the bottom of a
/// tooltip, their text at `weight`. Without `drawn`, `sret` holds no element
/// yet and gets the rows alone.
pub fn wrap_with_rows(
   sret: *mut RawAnyElement,
   drawn: bool,
   rows: &[Vec<Piece>],
   font_px: f32,
   weight: Option<f32>,
) -> bool {
   let Some(sym) = SYMBOLS.get() else {
      return false;
   };
   if sym.div_push_any.is_none() || sym.str_into_any.is_none() || rows.is_empty() {
      return false;
   }
   let b = Builder::new(sym);
   let mut outer = b.v_stack(6.0);
   if drawn {
      // SAFETY: takes the rendered element out of `sret`; a replacement or
      // the element itself goes back before returning.
      let mut orig = unsafe { ptr::read(sret) };
      if !b.push_any(&mut outer, &mut orig) {
         // SAFETY: puts the element back where it was taken from.
         unsafe { ptr::write(sret, orig) };
         return false;
      }
   }
   for pieces in rows {
      outer = b.push_div(outer, inline_row_weighted(&b, pieces, font_px, weight));
   }
   b.write_any(outer, sret);
   true
}

/// `rows` of inline pieces in a column `gap_px` apart, as [`wrap_with_rows`]
/// puts them.
pub fn rows_stack(
   rows: &[Vec<Piece>],
   gap_px: f32,
   font_px: f32,
   weight: Option<f32>,
) -> Option<RawDiv> {
   let sym = SYMBOLS.get()?;
   if sym.str_into_any.is_none() || rows.is_empty() {
      return None;
   }
   let b = Builder::new(sym);
   let mut stack = b.v_stack(gap_px);
   for pieces in rows {
      stack = b.push_div(stack, inline_row_weighted(&b, pieces, font_px, weight));
   }
   Some(stack)
}

/// GPUI's `Overflow::Hidden`.
pub const OVERFLOW_HIDDEN: u8 = 2;

/// Replaces the `AnyElement` at `slot` with a row of `start` pieces, it, and
/// `end` pieces pushed to the far end of the space it sits in, `gap` pixels
/// apart.
pub fn decorate_label(slot: *mut RawAnyElement, start: &[Piece], end: &[Piece], gap: f32) -> bool {
   let Some(sym) = SYMBOLS.get() else {
      return false;
   };
   if slot.is_null() || sym.div_push_any.is_none() || sym.str_into_any.is_none() {
      return false;
   }
   let b = Builder::new(sym);
   let gap = zoomed(gap);
   let mut row = b.h_row_gap(gap, false);
   if !start.is_empty() {
      row = b.push_div(row, inline_row(&b, start, 13.0));
   }
   // SAFETY: takes the element out of `slot`, which is written back before
   // returning whatever happens.
   let mut original = unsafe { ptr::read(slot) };
   if !b.push_any(&mut row, &mut original) {
      // SAFETY: puts the untouched element back.
      unsafe { ptr::write(slot, original) };
      return false;
   }
   if !end.is_empty() {
      // A long name gives way and clips instead of running under the end
      // pieces, which keep their width.
      b.style_div(&mut row, |s| {
         s.length(s.at.min_size[0], gpui_px(0.0));
         s.float(s.at.flex_shrink, 1.0);
         s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      });
      let mut tail = inline_row(&b, end, 13.0);
      b.style_div(&mut tail, |s| s.float(s.at.flex_shrink, 0.0));
      let mut spread = b.h_row_gap(gap, true);
      b.style_div(&mut spread, |s| s.length(s.at.size[0], W_FULL));
      spread = b.push_div(spread, row);
      row = b.push_div(spread, tail);
   }
   b.write_any(row, slot);
   true
}

// ---------------------------------------------------------------------------
// Cindercord Categorized Native GPUI Settings Page
// ---------------------------------------------------------------------------

const DESKTOP_PARTIAL: &[&str] = &["hide-composer-buttons", "reviewdb"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DesktopCompat {
   Full,
   Partial,
   Unsupported,
}

impl DesktopCompat {
   fn of(name: &str, platform: &phoenix_runtime::PluginPlatform) -> Self {
      if !platform.supported() {
         Self::Unsupported
      } else if matches!(platform, phoenix_runtime::PluginPlatform::All)
         && DESKTOP_PARTIAL.contains(&name)
      {
         Self::Partial
      } else {
         Self::Full
      }
   }

   const fn tag(self) -> Option<&'static str> {
      match self {
         Self::Full => None,
         Self::Partial => Some("Partial Desktop"),
         Self::Unsupported => Some("Unsupported"),
      }
   }

   /// `(background, text)` HSLA colors for non-full compat badges.
   const fn colors(self) -> Option<([f32; 4], [f32; 4])> {
      match self {
         Self::Full => None,
         // Warm amber
         Self::Partial => Some(([0.10, 0.85, 0.52, 0.14], [0.11, 0.92, 0.72, 1.0])),
         // Soft violet/purple — distinct from neutral buttons and red Remove
         Self::Unsupported => Some(([0.76, 0.72, 0.62, 0.18], [0.76, 0.86, 0.82, 1.0])),
      }
   }
}

/// Draws the Cindercord page into `sret`. `window` and `app` are the settings
/// section's, which the search box's `TextInput` is built with.
pub fn render_sunbird_page(
   sret: *mut RawAnyElement,
   window: *mut c_void,
   app: *mut c_void,
) -> bool {
   let Some(sym) = SYMBOLS.get() else {
      return false;
   };
   let b = Builder::new(sym).zoomed();

   ACTIONS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clear();

   let mut ui = UI_STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone();
   ui.tab = ui.tab.or_general();
   let plugins = phoenix_runtime::plugins();
   page::render(&b, &ui, &plugins, sret, window, app);
   true
}

impl CatalogGroup {
   const fn label(group: Option<Self>) -> &'static str {
      match group {
         None => "Show All",
         Some(Self::Desktop) => "Desktop Ready",
         Some(Self::Partial) => "Partial Desktop Support",
         Some(Self::Other) => "Unsupported",
      }
   }

   fn of(item: &Listed) -> Self {
      match DesktopCompat::of(&item.name, &item.platform) {
         DesktopCompat::Full => Self::Desktop,
         DesktopCompat::Partial => Self::Partial,
         DesktopCompat::Unsupported => Self::Other,
      }
   }
}

// The Equicord tab draws with the same toolbar, grid and card frame as the
// Plugins tab, under the names it was written against.

use page::Dropdown;
use plugins::GEAR_SVG;

/// An `i` in a ring, for a card whose plugin has only details.
const INFO_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                        fill-rule=\"evenodd\" d=\"M12 2 A10 10 0 1 0 12 22 A10 10 0 1 0 12 2Z M12 \
                        3.8 A8.2 8.2 0 1 1 12 20.2 A8.2 8.2 0 1 1 12 3.8Z M10.9 10.5 H13.1 V17 \
                        H10.9Z M12 6.4 A1.35 1.35 0 1 0 12 9.1 A1.35 1.35 0 1 0 12 6.4Z\"/></svg>";

/// The search box and the filter dropdown with `actions` beside it. Returns
/// what the box holds.
fn render_filters(
   b: &Builder,
   root: RawDiv,
   search: Option<crate::modal::PageField>,
   dropdown: &Dropdown,
   actions: RawDiv,
) -> (RawDiv, String) {
   page::toolbar(b, root, search, dropdown, actions)
}

/// `cards` two to a row under a "`title` (count)" label, or `empty` when there
/// are none.
fn render_grid(b: &Builder, root: RawDiv, title: &str, cards: Vec<RawDiv>, empty: &str) -> RawDiv {
   b.push_div(root, plugins::grid(b, title, cards, empty, None))
}

/// A half-width card: `title` and `desc` with `badge` under them, and
/// `controls` at its right.
fn grid_card(
   b: &Builder,
   title: &str,
   desc: &str,
   badge: Option<RawDiv>,
   controls: RawDiv,
) -> RawDiv {
   plugins::frame(b, plugins::card_text(b, title, None, desc, badge), controls)
}

/// What Cindercord is built on, its licence and the way to read every
/// licence it carries.
fn about_card(b: &Builder) -> RawDiv {
   let mut about = b.card(12.0, 16.0, 8.0, 0.20);
   about = b.push_div(
      about,
      b.text_block(
         &format!("Cindercord {}", update::STAMP),
         &format!(
            "{} {} Source: {}",
            phoenix_runtime::CREDIT,
            phoenix_runtime::LICENSE,
            update::SITE
         ),
      ),
   );
   about = b.push_div(about, b.divider());
   about = b.push_div(
      about,
      b.action_row(
         "cindercord-licenses",
         "Licenses & Notices",
         &format!("{} {LICENSES_HINT}", phoenix_runtime::WARRANTY),
         "View Licenses",
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::OpenLicenses,
      ),
   );
   about = b.push_div(about, b.divider());
   b.push_div(about, repo_row(b))
}

/// Where the About card's licences are, after [`phoenix_runtime::WARRANTY`].
const LICENSES_HINT: &str =
   "View Licenses shows the GPL, the NOTICE file and every licence of the code it is built from.";

/// The row that links to Cindercord's repository, for help, bug reports and
/// new releases.
fn repo_row(b: &Builder) -> RawDiv {
   b.action_row(
      "cindercord-repo",
      "Cindercord on GitHub",
      "Get help, report bugs, and follow new releases.",
      "Open GitHub",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::OpenRepo,
   )
}

#[cfg(test)]
mod tests {
   use std::{
      collections::{BTreeMap, BTreeSet},
      sync::Arc,
   };

   use super::{
      Icon,
      Tip,
      layered,
   };

   #[test]
   fn layers_go_with_the_icon_under_them() {
      let icon = |over| {
         Icon {
            frames: Arc::from([""]),
            frame_ms: 16,
            color: None,
            uri: None,
            radius: 0,
            over,
            tip: None,
         }
      };
      let icons = [false, true, false, true, true].map(icon);
      let runs = layered(&icons).map(<[Icon]>::len).collect::<Vec<_>>();
      assert_eq!(runs, [2, 3]);
   }

   #[test]
   fn tooltips_are_equal_by_text_with_ids_of_their_own() {
      let (one, other) = (Tip::new(" a "), Tip::new("a"));
      assert_eq!(one, other);
      let (Some(one), Some(other)) = (one, other) else {
         panic!("both have text");
      };
      assert_ne!(one.id(), other.id());
      assert_ne!(one.id(), one.part(1).id());
      assert_eq!(Tip::new(" "), None);
   }

   #[test]
   fn staged_update_covers_only_the_same_release_and_plugin_contents() {
      let mut update = phoenix_runtime::update::Update {
         loader:      Some("1".to_owned()),
         loader_crcs: BTreeMap::new(),
         plugins:     vec!["example".to_owned()],
         plugin_crcs: [("example".to_owned(), 42)].into(),
         wasm:        BTreeSet::new(),
         origins:     BTreeMap::new(),
         digests:     phoenix_runtime::update::Digests::default(),
      };
      let mut installed = crate::InstalledUpdate {
         version: "1".to_owned(),
         staged:  None,
      };
      assert!(!installed.ready_for(&update));
      installed.staged = Some(update.clone());
      assert!(installed.ready_for(&update));
      update.wasm.insert("example".to_owned());
      assert!(!installed.ready_for(&update));
      update.wasm.clear();
      update.plugin_crcs.insert("example".to_owned(), 43);
      assert!(!installed.ready_for(&update));
      update.plugins.clear();
      update.plugin_crcs.clear();
      assert!(installed.ready_for(&update));
      update.loader = Some("2".to_owned());
      assert!(!installed.ready_for(&update));
   }

   #[cfg(x86_desktop)]
   fn marks(icons: &[usize]) -> Vec<super::Piece> {
      icons
         .iter()
         .map(|count| {
            super::Piece {
               text:  "text".to_owned(),
               color: None,
               theme: None,
               owner: None,
               badge: false,
               icons: vec![
                  super::Icon {
                     frames:   std::sync::Arc::from([""]),
                     frame_ms: 0,
                     color:    None,
                     uri:      None,
                     radius:   0,
                     over:     false,
                     tip:      None,
                  };
                  *count
               ],
               press: None,
               tag:   false,
               tip:   None,
               slant: super::Slant::default(),
            }
         })
         .collect()
   }

   #[cfg(x86_desktop)]
   #[test]
   fn one_icon_shows_beside_the_time_and_text_under_the_content() {
      let pieces = marks(&[0, 3, 1]);
      assert!(super::beside_time(&pieces[..1]).is_none());
      assert_eq!(super::beside_time(&pieces).unwrap().icons.len(), 1);
      let under = |hovered| {
         pieces
            .iter()
            .map(|mark| super::under_content(mark, hovered))
            .collect::<Vec<_>>()
      };
      assert_eq!(under(true), [true, false, false]);
      assert_eq!(under(false), [true, true, true]);
   }

   #[cfg(x86_desktop)]
   #[test]
   fn layers_of_one_mark_show_together_beside_the_time() {
      let mut pieces = marks(&[4, 1]);
      for icon in &mut pieces[0].icons[1..3] {
         icon.over = true;
      }
      assert_eq!(super::beside_time(&pieces).unwrap().icons.len(), 3);
   }

   #[cfg(x86_desktop)]
   #[test]
   fn a_mark_that_draws_nothing_hides_none_after_it() {
      let mut pieces = marks(&[0, 1]);
      pieces[0].text.clear();
      assert!(super::beside_time(&pieces).is_some());
      assert!(!super::under_content(&pieces[0], true));
   }
}
