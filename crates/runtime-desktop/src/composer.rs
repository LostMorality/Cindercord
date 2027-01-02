//! The composer's Nitro gift button, which `phoenix.ui.hide("composer.gift")`
//! leaves out, and `phoenix.ui.addComposerButton`'s buttons, drawn ahead of
//! the chat bar's own through a detour on the bar's render. The same buttons
//! go in the account row too, for `phoenix.ui.addAccountButton`.

use std::{
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU8,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::{
   CodePatch,
   apply_all,
   composer::{
      composer_gift,
      dm_rows,
   },
};

#[cfg(any(x86_desktop, arm64_desktop))]
pub mod input;
#[cfg(x86_desktop)]
pub mod draft;
/// The draft hooks are x86-64 only; elsewhere nothing is refocused.
#[cfg(not(x86_desktop))]
pub mod draft {
   /// Reads no focus off x86-64.
   ///
   /// # Safety
   /// Always safe; kept `unsafe` to match the x86-64 signature.
   pub const unsafe fn window_focus(_window: *const std::ffi::c_void) -> u64 {
      0
   }

   /// Focuses nothing off x86-64.
   ///
   /// # Safety
   /// Always safe; kept `unsafe` to match the x86-64 signature.
   pub const unsafe fn restore_focus(_window: *mut std::ffi::c_void, _id: u64, _over: bool) {}

   /// Reads no editor's focus off x86-64.
   ///
   /// # Safety
   /// Always safe; kept `unsafe` to match the x86-64 signature.
   pub const unsafe fn editor_focus(_editor: *const u8, _app: *mut u8) -> u64 {
      0
   }

   /// Reads nothing off x86-64.
   pub const fn reads_focus() -> bool {
      false
   }

   /// Refocuses nothing off x86-64.
   ///
   /// # Safety
   /// Always safe; kept `unsafe` to match the x86-64 signature.
   pub const unsafe fn refocus(_window: *const std::ffi::c_void, _channel: u64) -> bool {
      false
   }
}
#[cfg(x86_desktop)]
pub mod fields;
/// Other fields are read on x86-64 only, so nothing sets ours apart.
#[cfg(not(x86_desktop))]
pub mod fields {
   pub fn ours<T>(build: impl FnOnce() -> T) -> T {
      build()
   }
}
#[cfg(x86_desktop)]
pub mod mark;
pub mod popup;
pub mod room;
pub mod surface;
#[cfg(x86_desktop)]
pub mod uploads;

type RetainFn = unsafe extern "C" fn(*mut u8, usize);

struct InstalledDmRows {
   orig:       RetainFn,
   ptr_off:    usize,
   len_off:    usize,
   elem_size:  usize,
   render_off: usize,
   nitro:      usize,
   shop:       usize,
   quests:     usize,
}

static GIFT: OnceLock<CodePatch> = OnceLock::new();
static DM_ROWS: OnceLock<InstalledDmRows> = OnceLock::new();
/// Has every message box draw again, from any thread.
#[cfg(all(x86_desktop, windows))]
pub fn redraw() {
   buttons::invalidate_composers();
}

/// Plugins holding the gift button hidden.
static HIDERS: Mutex<usize> = Mutex::new(0);

/// Finds the gift button's branch and the DM entry-point filter from
/// [`crate::prepare`], while the locator indexes are built.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("composer::composer_gift", || composer_gift(ix)) {
      Ok(patch) => {
         let _ = GIFT.set(patch);
      },
      Err(err) => log::warn!("composer gift: {err}, the gift button stays"),
   }
   install_dm_rows(image, ix);
}

fn install_dm_rows(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("composer::dm_rows", || dm_rows(ix)) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("dm rows: {err}, hidden DM rows fall back to display:none");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord's threads, and `retain_detour`
   // matches `Vec::retain_mut`'s `(vec, env) -> ()` signature.
   let Some(orig) = (unsafe {
      crate::hook::<RetainFn>(
         image,
         found.retain,
         retain_detour as *const () as usize,
         "dm rows: retain hook failed",
      )
   }) else {
      return;
   };
   let _ = DM_ROWS.set(InstalledDmRows {
      orig,
      ptr_off:    found.ptr_off,
      len_off:    found.len_off,
      elem_size:  found.elem_size,
      render_off: found.render_off,
      nitro:      found.nitro,
      shop:       found.shop,
      quests:     found.quests,
   });
}

/// Drops hidden Nitro, Shop and Quests rows from `Vec<AreaRowDescriptor>`.
///
/// Removing them before Discord builds `dm-top-item` wrappers keeps the
/// accessibility tree and keyboard navigation free of empty placeholder items.
unsafe extern "C" fn retain_detour(vec: *mut u8, env: usize) {
   let state = DM_ROWS
      .get()
      .expect("dm rows detour only runs after DM_ROWS is set");
   // SAFETY: forwards Discord's own `Vec::retain_mut` arguments.
   unsafe { (state.orig)(vec, env) };
   let bits = HIDDEN_ROWS.load(Ordering::Acquire);
   if bits == 0 || vec.is_null() {
      return;
   }
   // SAFETY: `vec` is a live `Vec<AreaRowDescriptor>` whose elements are
   // trivially copyable (`elem_size` bytes, no Drop glue).
   unsafe {
      let data = vec.add(state.ptr_off).cast::<*mut u8>().read_unaligned();
      let len = vec.add(state.len_off).cast::<usize>().read_unaligned();
      if data.is_null() || len == 0 {
         return;
      }
      let mut write = 0;
      for read in 0..len {
         let src = data.add(read * state.elem_size);
         let render = src.add(state.render_off).cast::<usize>().read_unaligned();
         let hidden = (bits & Row::Nitro.bit() != 0 && render == state.nitro)
            || (bits & Row::Shop.bit() != 0 && render == state.shop)
            || (bits & Row::Quests.bit() != 0 && render == state.quests);
         if !hidden {
            if write != read {
               ptr::copy(src, data.add(write * state.elem_size), state.elem_size);
            }
            write += 1;
         }
      }
      vec.add(state.len_off).cast::<usize>().write_unaligned(write);
   }
}

/// Hides the gift button until the matching `hide_gift(false)`. False when
/// this build's button was not found.
pub fn hide_gift(hide: bool) -> bool {
   let (Some(patch), Some(state)) = (GIFT.get(), phoenix_runtime::state()) else {
      return false;
   };
   let mut hiders = HIDERS.lock().unwrap_or_else(PoisonError::into_inner);
   let next = if hide {
      *hiders + 1
   } else {
      hiders.saturating_sub(1)
   };
   if (*hiders > 0) != (next > 0) {
      // SAFETY: all patch bytes lie in one aligned word, which the locator
      // checked, so a thread at the branch reads the old or the new opcode
      // whole.
      let written = unsafe { apply_all(&state.image, std::slice::from_ref(patch), hide) };
      if let Err(err) = written {
         log::error!("composer gift: {err}");
         return false;
      }
   }
   *hiders = next;
   true
}

/// DM sidebar rows `phoenix.ui.hide` takes by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
   Nitro,
   Shop,
   Quests,
}

impl Row {
   const ALL: [Self; 3] = [Self::Nitro, Self::Shop, Self::Quests];

   pub fn named(name: &str) -> Option<Self> {
      match name {
         "dm.nitro" => Some(Self::Nitro),
         "dm.shop" => Some(Self::Shop),
         "dm.quests" => Some(Self::Quests),
         _ => None,
      }
   }

   /// The `Div::id`s that draw the row.
   const fn ids(self) -> &'static [&'static [u8]] {
      match self {
         Self::Nitro => &[b"dm-nitro-row"],
         Self::Shop => &[b"dm-shop-row", b"dm-shop-row-item"],
         Self::Quests => &[b"dm-quests"],
      }
   }

   const fn bit(self) -> u8 {
      1 << self as u8
   }
}

/// The [`Row`]s plugins hold hidden, one bit each.
static HIDDEN_ROWS: AtomicU8 = AtomicU8::new(0);

/// Hides exactly `rows`, redrawing when that changes what shows.
pub fn hide_rows(rows: impl Iterator<Item = Row>) {
   let bits = rows.fold(0, |bits, row| bits | row.bit());
   if HIDDEN_ROWS.swap(bits, Ordering::AcqRel) != bits {
      crate::accessories::invalidate_discord_windows();
   }
}

fn row_hidden(id: &[u8]) -> bool {
   let bits = HIDDEN_ROWS.load(Ordering::Acquire);
   bits != 0
      && Row::ALL
         .into_iter()
         .any(|row| bits & row.bit() != 0 && row.ids().contains(&id))
}

pub mod buttons {
   #[cfg(x86_desktop)] use std::sync::atomic::AtomicUsize;
   use std::{
      cell::Cell,
      ffi::c_void,
      panic::{
         self,
         AssertUnwindSafe,
      },
      ptr,
      sync::{
         Mutex,
         OnceLock,
         PoisonError,
         atomic::{
            AtomicBool,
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
      plugin_shelf,
      wasm::{
         OWNED,
         imports,
      },
   };
   use phoenix_sigs::locate::{
      clickable,
      clickable::IdArg,
      composer,
      user_panel::{
         self,
         AccountActions,
      },
   };

   use super::surface::{
      ButtonPlace,
      ContextButton,
      ContextPress,
      button_context,
   };
   use crate::{
      accessories,
      gpui,
      gpui::{
         BtnSize,
         BtnVariant,
         RawAnyElement,
         RawDiv,
         RcFnVtbl,
         W_FULL,
         build_raw_button,
         gpui_px,
         gpui_rems,
         h_row,
         push_any,
         push_div,
         push_raw_button,
         raw_div,
         str_to_any,
         style_div,
         svg_any,
         write_any,
      },
      js,
      modal,
   };

   /// Only these UI actions may be dispatched from a composer press.
   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub enum Picker {
      Upload,
      Emoji,
      Gif,
   }

   impl Picker {
      pub fn named(name: &str) -> Option<Self> {
         match name {
            "upload" => Some(Self::Upload),
            "emoji" => Some(Self::Emoji),
            "gif" => Some(Self::Gif),
            _ => None,
         }
      }

      pub const fn shortcut(self) -> (&'static [u8; 1], bool) {
         match self {
            Self::Upload => (b"u", true),
            Self::Emoji => (b"e", false),
            Self::Gif => (b"g", false),
         }
      }

      pub(super) const fn route(self, button: u8) -> Option<(&'static str, Option<Self>)> {
         match button {
            crate::double_click::LEFT => Some(("left", Some(self))),
            crate::double_click::RIGHT => Some(("right", None)),
            _ => None,
         }
      }
   }

   /// A plugin button as the render draws it: its icon, else its label, in
   /// its `tint` while it has one.
   #[derive(Default)]
   pub struct Button {
      pub picker:     Option<Picker>,
      pub id:         u64,
      pub label:      String,
      /// The plugin's ARGB tint.
      pub tint:       Option<u32>,
      /// An ARGB box behind the icon, like the account row's muted mic.
      pub background: Option<u32>,
      /// The SVG the plugin passed as its icon, registered for drawing.
      pub icon:       Option<&'static str>,
      /// The part of the icon drawn over it in a color of its own.
      pub mark:       Option<(&'static str, u32)>,
      /// How wide the icon asks to be, in pixels.
      pub width:      Option<f32>,
   }

   /// Where a plugin button goes.
   #[derive(Clone, Copy, PartialEq, Eq)]
   pub enum Place {
      /// The chat bar, ahead of the emoji button.
      Composer,
      /// The account row at the foot of the channel list, ahead of Mute.
      Account,
   }

   static BUTTONS: Mutex<Vec<Button>> = Mutex::new(Vec::new());
   static ACCOUNT: Mutex<Vec<Button>> = Mutex::new(Vec::new());

   fn list(place: Place) -> &'static Mutex<Vec<Button>> {
      match place {
         Place::Composer => &BUTTONS,
         Place::Account => &ACCOUNT,
      }
   }

   /// Whose each button on the chat bar is, with its icon, for the window
   /// that hides them.
   static OWNERS: Mutex<Vec<(u64, String, Option<phoenix_runtime::IconSpec>)>> =
      Mutex::new(Vec::new());

   /// Notes that button `id` is `plugin`'s, before [`set`] draws it.
   pub fn belongs(id: u64, plugin: &str, icon: Option<phoenix_runtime::IconSpec>) {
      let mut owners = OWNERS.lock().unwrap_or_else(PoisonError::into_inner);
      owners.retain(|(held, ..)| *held != id);
      owners.push((id, plugin.to_owned(), icon));
   }

   /// The plugins with a button on the chat bar and its icon, by name.
   pub fn owners() -> Vec<(String, Option<phoenix_runtime::IconSpec>)> {
      let mut owners = OWNERS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .iter()
         .map(|(_, plugin, icon)| (plugin.clone(), icon.clone()))
         .collect::<Vec<_>>();
      owners.sort_by(|(a, _), (b, _)| a.cmp(b));
      owners.dedup_by(|(a, _), (b, _)| a == b);
      owners
   }

   /// The buttons of `buttons` the user did not hide.
   fn shown(buttons: &[Button]) -> Vec<&Button> {
      let owners = OWNERS.lock().unwrap_or_else(PoisonError::into_inner);
      buttons
         .iter()
         .filter(|button| {
            !owners.iter().any(|(id, plugin, _)| {
               *id == button.id && plugin_shelf::is_hidden(plugin_shelf::Buttons::Chat, plugin)
            })
         })
         .collect()
   }

   /// Draws the chat bars again after a plugin's buttons were hidden or shown.
   pub fn redraw() {
      super::room::refresh();
      accessories::invalidate_discord_windows();
   }

   type RenderFn = unsafe extern "C" fn(usize, usize, usize, usize, usize) -> RawAnyElement;

   static ORIG: OnceLock<RenderFn> = OnceLock::new();

   /// Adds or replaces the button with `button.id` in `place` and redraws.
   pub fn set(place: Place, button: Button) {
      let mut buttons = list(place).lock().unwrap_or_else(PoisonError::into_inner);
      let resized = if let Some(known) = buttons.iter_mut().find(|known| known.id == button.id) {
         // Icon boxes have a fixed width. Only a text button draws its label.
         let resized = known.icon.is_some() != button.icon.is_some()
            || (button.icon.is_none() && known.label != button.label);
         *known = button;
         resized
      } else {
         buttons.push(button);
         true
      };
      drop(buttons);
      if place == Place::Composer && resized {
         super::room::refresh();
      }
      accessories::invalidate_discord_windows();
   }

   /// Whether the chat bar's button row is hooked in this build.
   pub fn hooked() -> bool {
      ORIG.get().is_some()
   }

   /// Whether account row buttons are drawn in this build: either through the
   /// `Node` hook (2.0.101321+) or through `Div::id` inside the `user-panels`
   /// render on older builds.
   pub fn account_hooked() -> bool {
      ACCOUNT_NODE_HOOKED.load(Ordering::Acquire)
         || (ACCOUNT_DIV_ID.load(Ordering::Acquire)
            && ORIG_ID.get().is_some()
            && crate::user_panel::hooked())
   }

   /// Stops drawing the buttons `ids`, wherever they are.
   pub fn remove(ids: &[u64]) {
      OWNERS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .retain(|(held, ..)| !ids.contains(held));
      TEXTS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .retain(|(held, ..)| !ids.contains(held));
      let [composer_changed, account_changed] = [Place::Composer, Place::Account].map(|place| {
         let mut buttons = list(place).lock().unwrap_or_else(PoisonError::into_inner);
         let before = buttons.len();
         buttons.retain(|button| !ids.contains(&button.id));
         buttons.len() != before
      });
      if composer_changed {
         super::room::refresh();
      }
      if account_changed || composer_changed {
         accessories::invalidate_discord_windows();
      }
   }

   pub(super) fn invalidate_composers() {
      accessories::invalidate_discord_windows();
   }

   /// Hooks the chat bar's button row from [`crate::prepare`].
   pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
      // Edit buttons also use Clickable, even if the chat bar hook is unavailable.
      install_tooltips(ix);
      let func = match crate::located::get("composer::composer_buttons", || {
         composer::composer_buttons(ix)
      }) {
         Ok(func) => func,
         Err(err) => {
            log::warn!("composer buttons: {err}, plugin buttons stay off");
            return;
         },
      };
      // SAFETY: runs from `prepare` before Discord's threads, and `detour` has
      // the render's signature on every desktop, five arguments and an
      // `AnyElement` returned through the return slot.
      let Some(orig) = (unsafe {
         crate::hook::<RenderFn>(
            image,
            func,
            detour as *const () as usize,
            "composer buttons: hook failed",
         )
      }) else {
         return;
      };
      let _ = ORIG.set(orig);
      log::info!("composer buttons: hooked the button row @ {func:#x}");
      let emoji =
         crate::located::get("composer::composer_emoji", || composer::composer_emoji(ix, func));
      match emoji {
         Ok(Some(emoji)) => install_emoji(image, emoji),
         Ok(None) => {},
         Err(err) => log::warn!("composer buttons: {err}, plugin buttons stay off"),
      }
      install_ids(image);
      install_account(image, ix);
      #[cfg(any(x86_desktop, arm64_desktop))]
      if ids_hooked() {
         super::input::install(image, ix);
         #[cfg(x86_desktop)]
         super::draft::install(image, ix);
      }
   }

   type ChildNodeFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
   type NodeNewFn = unsafe extern "C" fn() -> *mut c_void;
   type NodeComponentFn = unsafe extern "C" fn(
      *mut u8,
      *const u8,
      usize,
      *mut gpui::RcInner,
      *const RcFnVtbl,
      *mut c_void,
   ) -> *mut u8;
   type NodePushFn = unsafe extern "C" fn(*mut c_void, *mut u8) -> *mut c_void;

   struct AccountNodeFns {
      node_new:  NodeNewFn,
      component: NodeComponentFn,
      push:      NodePushFn,
   }

   const ACCOUNT_NODE_CAP: usize = 0x400;
   const ACCOUNT_NODE_KEY: &str = "sunbird-account-actions";

   static ACCOUNT_DIV_ID: AtomicBool = AtomicBool::new(false);
   static ACCOUNT_NODE_HOOKED: AtomicBool = AtomicBool::new(false);
   static ACCOUNT_NODE_FNS: OnceLock<AccountNodeFns> = OnceLock::new();
   static ORIG_ACCOUNT_CHILD: OnceLock<ChildNodeFn> = OnceLock::new();
   /// The `child_node` the account row's nodes are joined with.
   #[cfg(x86_desktop)]
   static ACCOUNT_CHILD_NODE: AtomicUsize = AtomicUsize::new(0);

   #[cfg(arm64_desktop)]
   type PairFn =
      unsafe extern "C" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> *mut c_void;

   #[cfg(arm64_desktop)]
   static ORIG_ACCOUNT_PAIR: OnceLock<PairFn> = OnceLock::new();

   #[cfg(arm64_desktop)]
   thread_local! {
      /// The `account-input-pair` node just returned by the pair builder.
      static LAST_INPUT_PAIR: Cell<usize> = const { Cell::new(0) };
   }

   fn install_account(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
      let found = match crate::located::get("user_panel::account_actions", || {
         user_panel::account_actions(ix)
      }) {
         Ok(found) => found,
         Err(err) => {
            log::warn!("account buttons: {err}, account row buttons stay off");
            return;
         },
      };
      let AccountActions::Node {
         pair,
         append,
         child_node,
         component,
      } = found
      else {
         ACCOUNT_DIV_ID.store(true, Ordering::Release);
         return;
      };
      let ctor = match crate::sret_wrap(component.component) {
         Ok(ctor) => ctor,
         Err(err) => {
            log::warn!("account buttons: {err}, account row buttons stay off");
            return;
         },
      };
      // SAFETY: the locator checked each function's signature and ABI against
      // Discord's `row-ring` component builder.
      let fns = unsafe {
         AccountNodeFns {
            node_new:  std::mem::transmute::<usize, NodeNewFn>(component.node_new),
            component: std::mem::transmute::<usize, NodeComponentFn>(ctor),
            push:      std::mem::transmute::<usize, NodePushFn>(component.push),
         }
      };
      let _ = ACCOUNT_NODE_FNS.set(fns);
      #[cfg(x86_desktop)]
      ACCOUNT_CHILD_NODE.store(child_node, Ordering::Release);

      #[cfg(not(arm64_desktop))]
      {
         let _ = (pair, child_node);
         // SAFETY: runs from `prepare` before Discord's threads; `append` is
         // the single `child_node(actions_row, input_pair)` call site.
         if let Some(orig) = unsafe {
            crate::hook_call::<ChildNodeFn>(
               image,
               append,
               account_append_detour as *const () as usize,
               "account buttons: append hook failed",
            )
         } {
            let _ = ORIG_ACCOUNT_CHILD.set(orig);
            ACCOUNT_NODE_HOOKED.store(true, Ordering::Release);
            log::info!("account buttons: hooked actions row append @ {append:#x}");
         }
      }

      #[cfg(arm64_desktop)]
      {
         let _ = append;
         // SAFETY: runs from `prepare` before Discord's threads; `pair` takes
         // `kind: u8` first (`0` for input pair) and returns the pair `Node`.
         let Some(orig_pair) = (unsafe {
            crate::hook::<PairFn>(
               image,
               pair,
               account_pair_detour as *const () as usize,
               "account buttons: pair hook failed",
            )
         }) else {
            return;
         };
         let _ = ORIG_ACCOUNT_PAIR.set(orig_pair);
         if child_node == crate::headers::arm64::child_node_addr() {
            ACCOUNT_NODE_HOOKED.store(true, Ordering::Release);
            log::info!("account buttons: hooked pair @ {pair:#x} (sharing header child_node)");
         } else if let Some(orig_child) = unsafe {
            crate::hook::<ChildNodeFn>(
               image,
               child_node,
               arm64_account_child_detour as *const () as usize,
               "account buttons: child_node hook failed",
            )
         } {
            let _ = ORIG_ACCOUNT_CHILD.set(orig_child);
            ACCOUNT_NODE_HOOKED.store(true, Ordering::Release);
            log::info!(
               "account buttons: hooked pair @ {pair:#x} and child_node @ {child_node:#x}"
            );
         }
      }
   }

   #[cfg(not(arm64_desktop))]
   unsafe extern "C" fn account_append_detour(
      row: *mut c_void,
      input_pair: *mut c_void,
   ) -> *mut c_void {
      let orig = *ORIG_ACCOUNT_CHILD.wait();
      let row = push_account_node(row);
      // SAFETY: forwards Discord's own `child_node(actions_row, input_pair)`.
      unsafe { orig(row, input_pair) }
   }

   #[cfg(arm64_desktop)]
   #[allow(clippy::too_many_arguments)]
   unsafe extern "C" fn account_pair_detour(
      a0: usize,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
      a6: usize,
      a7: usize,
   ) -> *mut c_void {
      let orig = *ORIG_ACCOUNT_PAIR.wait();
      // SAFETY: forwards the pair builder's own arguments.
      let ret = unsafe { orig(a0, a1, a2, a3, a4, a5, a6, a7) };
      if a0 & 1 == 0 && !ret.is_null() {
         LAST_INPUT_PAIR.set(ret as usize);
      }
      ret
   }

   #[cfg(arm64_desktop)]
   unsafe extern "C" fn arm64_account_child_detour(
      node: *mut c_void,
      child: *mut c_void,
   ) -> *mut c_void {
      let orig = *ORIG_ACCOUNT_CHILD.wait();
      let node = arm64_before_child_node(node, child);
      // SAFETY: forwards `child_node`'s own arguments.
      unsafe { orig(node, child) }
   }

   /// Runs ahead of `child_node`: when `child` is the input pair recorded by
   /// `account_pair_detour`, swaps in the account actions row.
   #[cfg(arm64_desktop)]
   pub fn arm64_before_child_node(node: *mut c_void, child: *mut c_void) -> *mut c_void {
      let last = LAST_INPUT_PAIR.get();
      if last != 0 && child as usize == last {
         LAST_INPUT_PAIR.set(0);
         return push_account_node(node);
      }
      node
   }

   /// Pushes a GPUI component leaf holding the account buttons onto the
   /// actions row `node`, right ahead of the input pair.
   fn push_account_node(node: *mut c_void) -> *mut c_void {
      let empty = ACCOUNT
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .is_empty();
      if empty {
         return node;
      }
      push_component(node, ACCOUNT_NODE_KEY, 1, &raw const ACCOUNT_NODE_VTBL)
   }

   /// The `child_node` of the nodes [`push_component`] adds to, 0 when it
   /// can't.
   #[cfg(x86_desktop)]
   pub fn component_parent() -> usize {
      ACCOUNT_CHILD_NODE.load(Ordering::Acquire)
   }

   /// Pushes a GPUI component leaf named `key` onto `node`. It draws the
   /// element that `vtbl`'s call, handed `data`, returns.
   pub fn push_component(
      node: *mut c_void,
      key: &'static str,
      data: u64,
      vtbl: *const RcFnVtbl,
   ) -> *mut c_void {
      if node.is_null() || !gpui::located() {
         return node;
      }
      let Some(fns) = ACCOUNT_NODE_FNS.get() else {
         return node;
      };
      let Some(rc) = gpui::alloc_rc_u64(data) else {
         return node;
      };
      let mut element = gpui::Scratch::<ACCOUNT_NODE_CAP>::zeroed();
      // SAFETY: `fns` was located and ABI-checked from Discord's `row-ring`
      // builder; `element` holds the component struct, `rc` is owned by the
      // component and freed by Discord using `vtbl`, and `push` moves
      // `element` into `node`.
      unsafe {
         let fallback = (fns.node_new)();
         (fns.component)(
            element.as_mut_ptr(),
            key.as_ptr(),
            key.len(),
            rc,
            vtbl,
            fallback,
         );
         (fns.push)(node, element.as_mut_ptr())
      }
   }

   static ACCOUNT_NODE_VTBL: RcFnVtbl = RcFnVtbl {
      drop_in_place: noop_drop as *const c_void,
      ..RcFnVtbl::for_u64(call_account_node as *const c_void)
   };

   fn render_account_element(app: usize) -> Option<RawAnyElement> {
      component_element(app, || build_account_row(false))
   }

   /// What a component pushed with [`push_component`] draws: the div `build`
   /// returns, or an empty one.
   pub fn component_element(
      app: usize,
      build: impl FnOnce() -> Option<RawDiv>,
   ) -> Option<RawAnyElement> {
      let element = panic::catch_unwind(AssertUnwindSafe(|| {
         gpui::with_app(ptr::with_exposed_provenance_mut(app), || {
            gpui::div_any(build()?)
         })
      }))
      .ok()
      .flatten();
      element.or_else(|| gpui::div_any(raw_div()?))
   }

   /// `Fn::call(&self, (&mut Window, &mut App)) -> AnyElement` on x86-64.
   #[cfg(not(arm64_desktop))]
   unsafe extern "C" fn call_account_node(
      out: *mut RawAnyElement,
      _data: *const u64,
      _window: usize,
      app: usize,
   ) -> *mut RawAnyElement {
      if let Some(element) = render_account_element(app) {
         // SAFETY: `out` is Discord's `AnyElement` return slot.
         unsafe { out.write(element) };
      }
      out
   }

   /// `Fn::call(&self, (&mut Window, &mut App)) -> AnyElement` on arm64
   /// (`RawAnyElement` exceeds 16 bytes so `extern "C"` returns it via `x8`).
   #[cfg(arm64_desktop)]
   unsafe extern "C" fn call_account_node(
      _data: *const u64,
      _window: usize,
      app: usize,
   ) -> RawAnyElement {
      render_account_element(app).unwrap_or_else(RawAnyElement::zeroed)
   }

   static ORIG_EMOJI: OnceLock<RenderFn> = OnceLock::new();

   /// Hooks the emoji button's own render, where the bar names its wrapper
   /// once the button is a component of its own.
   fn install_emoji(image: &Image<'static>, func: usize) {
      // SAFETY: runs from `prepare` before Discord's threads, and the emoji
      // button's render has the bar's signature.
      if let Some(orig) = unsafe {
         crate::hook::<RenderFn>(
            image,
            func,
            emoji_detour as *const () as usize,
            "composer buttons: emoji button hook failed",
         )
      } {
         let _ = ORIG_EMOJI.set(orig);
         log::info!("composer buttons: hooked the emoji button @ {func:#x}");
      }
   }

   unsafe extern "C" fn emoji_detour(
      a0: usize,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
   ) -> RawAnyElement {
      let orig = *ORIG_EMOJI
         .get()
         .expect("the detour only runs once ORIG_EMOJI is set");
      let previous_pane = PANE.replace(a0);
      // SAFETY: forwards every argument to the render.
      let out = unsafe { orig(a0, a1, a2, a3, a4) };
      PANE.set(previous_pane);
      out
   }

   type DivIdFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *const u8, usize) -> *mut RawDiv;

   static ORIG_ID: OnceLock<DivIdFn> = OnceLock::new();

   thread_local! {
      /// The pane whose chat bar is being drawn, or zero outside its render.
      static PANE: Cell<usize> = const { Cell::new(0) };
   }

   /// A plugin button as it is drawn in one place.
   #[derive(Clone, Copy)]
   struct Spot {
      button: u64,
      /// The pane it is in, by address, 0 outside of a chat bar. Two are on
      /// screen while a thread is open beside its channel.
      pane:   usize,
   }

   impl Spot {
      /// The channel a press on it is about, `None` where that isn't known.
      fn channel(self) -> Option<u64> {
         #[cfg(any(x86_desktop, arm64_desktop))]
         return super::input::pane_channel(self.pane);
         #[cfg(not(any(x86_desktop, arm64_desktop)))]
         None
      }
   }

   /// The message field, which the plugin buttons sit at the end of.
   const ANCHOR: &[u8] = b"composer-field";
   /// The account row's microphone button and its menu chevron, which the
   /// account buttons go ahead of.
   const ACCOUNT_ANCHOR: &[u8] = b"account-input-pair";
   /// The account row's buttons are 32px boxes around 20px icons, at any zoom.
   const ACCOUNT_PAD_PX: f32 = 6.0;
   const ACCOUNT_ICON_PX: f32 = 20.0;
   const ACCOUNT_GAP_PX: f32 = 8.0;
   /// What Discord draws the row's icons in over a nameplate.
   const PLATED_ICON: u32 = 0xFFF2_F2F2;

   /// Whether the account row has the user's nameplate behind it.
   mod plate {
      use std::{
         sync::{
            OnceLock,
            atomic::{
               AtomicBool,
               Ordering,
            },
            mpsc::{
               self,
               Receiver,
               SyncSender,
            },
         },
         time::Duration,
      };

      use serde::{
         Deserialize,
         de::IgnoredAny,
      };

      /// How long the store is left alone between two reads.
      const GAP: Duration = Duration::from_secs(5);

      /// The last answer, which only the worker writes.
      static SHOWN: AtomicBool = AtomicBool::new(false);

      /// Tells the worker the row was drawn. It holds one wake, so all that
      /// come before the next read ask for that one.
      static DRAWN: OnceLock<SyncSender<()>> = OnceLock::new();

      /// The way to the worker, which the first render starts. One that didn't
      /// start is tried again at the next.
      fn worker() -> Option<&'static SyncSender<()>> {
         if let Some(drawn) = DRAWN.get() {
            return Some(drawn);
         }
         let (drawn, wakes) = mpsc::sync_channel(1);
         std::thread::Builder::new()
            .name("sunbird-nameplate".to_owned())
            .spawn(move || work(&wakes))
            .inspect_err(|err| log::warn!("nameplate: {err}"))
            .ok()?;
         Some(DRAWN.get_or_init(|| drawn))
      }

      /// The last answer. The store is read once more after every render, off
      /// the UI thread, and the row drawn again when the answer changed.
      pub fn shown() -> bool {
         if let Some(drawn) = worker() {
            // Full means a read is due anyway.
            let _ = drawn.try_send(());
         }
         SHOWN.load(Ordering::Relaxed)
      }

      fn work(wakes: &Receiver<()>) {
         let mut plate = Plate::default();
         while wakes.recv().is_ok() {
            if plate.read() {
               SHOWN.store(plate.shown, Ordering::Relaxed);
               super::invalidate_composers();
            }
            std::thread::sleep(GAP);
         }
      }

      #[derive(Default)]
      struct Plate {
         /// The account `shown` was read for.
         user:  Option<u64>,
         shown: bool,
      }

      impl Plate {
         /// Returns whether what is drawn changed.
         fn read(&mut self) -> bool {
            let user = phoenix_runtime::account::current_user();
            let me = user
               .zip(phoenix_runtime::state())
               .and_then(|(user, state)| phoenix_runtime::store::me(&state.files_dir(), user));
            let found = me.and_then(|me| {
               plated(&me)
                  .inspect_err(|err| log::warn!("nameplate: the account's row: {err}"))
                  .ok()
            });
            self.take(user, found)
         }

         /// Takes what was `found` for `user`, whose last answer stays while
         /// there is none. Returns whether that changed what is drawn.
         fn take(&mut self, user: Option<u64>, found: Option<bool>) -> bool {
            let kept = self.user == user && self.shown;
            self.user = user;
            let shown = found.unwrap_or(kept);
            std::mem::replace(&mut self.shown, shown) != shown
         }
      }

      /// Whether `me`, the account's row, wears a nameplate.
      fn plated(me: &str) -> serde_json::Result<bool> {
         #[derive(Deserialize)]
         struct Me {
            collectibles: Option<Collectibles>,
         }

         #[derive(Deserialize)]
         struct Collectibles {
            nameplate: Option<IgnoredAny>,
         }

         let me = serde_json::from_str::<Me>(me)?;
         Ok(me.collectibles.is_some_and(|worn| worn.nameplate.is_some()))
      }

      #[cfg(test)]
      mod tests {
         use super::*;

         #[test]
         fn a_nameplate_is_told_from_none() {
            let me = |worn: &str| plated(&format!(r#"{{"id":"1","collectibles":{worn}}}"#));
            assert!(me(r#"{"nameplate":{"asset":"a/"}}"#).unwrap());
            assert!(!me(r#"{"nameplate":null}"#).unwrap());
            assert!(!me("null").unwrap());
            assert!(!plated(r#"{"id":"1"}"#).unwrap());
            assert!(plated("no json").is_err());
         }

         #[test]
         fn an_answer_stays_with_its_account() {
            let mut plate = Plate::default();
            assert!(plate.take(Some(1), Some(true)));
            // Its row is gone for a moment.
            assert!(!plate.take(Some(1), None));
            assert!(plate.shown);
            // The next account has none yet.
            assert!(plate.take(Some(2), None));
            assert!(!plate.shown);
         }
      }
   }
   /// An icon in the GIF picker, which follows Discord's zoom.
   pub const ICON_REMS: f32 = 1.25;
   /// The chat bar's own buttons: the box, the icon in it and the step from
   /// one to the next, in pixels. The bar is `LINE_PX` high with one line.
   const BOX_PX: f32 = 32.0;
   const BAR_ICON_PX: f32 = 20.0;
   const STEP_PX: f32 = 40.0;
   const LINE_PX: f32 = 56.0;
   /// The text beside an icon and the gap before it, at 100% zoom, and a label
   /// where there is no icon.
   const BESIDE_PX: f32 = 12.0;
   const BESIDE_GAP_PX: f32 = 4.0;
   const LABEL_PX: f32 = 13.0;
   /// `CursorStyle::PointingHand`.
   const CURSOR_POINTING_HAND: u8 = 5;

   /// Hooks `Div::id`, where the chat bar names the emoji button's wrapper.
   /// arm64 returns the div through `x8`, which `hook_sret` adapts.
   fn install_ids(image: &Image<'static>) {
      let addr = crate::modal::DIV_ID.load(Ordering::Acquire);
      if addr == 0 {
         return;
      }
      // SAFETY: runs from `prepare` before Discord's threads, and `id_detour`
      // has `Div::id`'s signature with the return slot first.
      if let Some(orig) = unsafe {
         crate::hook_sret::<DivIdFn>(
            image,
            addr,
            id_detour as *const () as usize,
            "composer buttons: Div::id hook failed",
         )
      } {
         let _ = ORIG_ID.set(orig);
      }
   }

   unsafe extern "C" fn id_detour(
      out: *mut RawDiv,
      div: *mut RawDiv,
      id: *const u8,
      len: usize,
   ) -> *mut RawDiv {
      const DISPLAY_NONE: u8 = 3;
      let orig = *ORIG_ID
         .get()
         .expect("the detour only runs once ORIG_ID is set");
      // SAFETY: forwards `Div::id`'s own arguments.
      let out = unsafe { orig(out, div, id, len) };
      if out.is_null() || id.is_null() {
         return out;
      }
      // SAFETY: the id, `len` bytes.
      let id = unsafe { std::slice::from_raw_parts(id, len) };
      // SAFETY: `out` holds the div `Div::id` just returned.
      unsafe { crate::tab_bar::placed(id, out) };
      if super::row_hidden(id) {
         // SAFETY: `out` holds the div `Div::id` just returned.
         style_div(unsafe { &mut *out }, |s| s.set(s.at.display, DISPLAY_NONE));
      }
      let in_bar = PANE.get() != 0;
      let in_panel = crate::user_panel::inside();
      #[cfg(any(x86_desktop, arm64_desktop))]
      let in_box = in_bar || super::input::in_field();
      #[cfg(not(any(x86_desktop, arm64_desktop)))]
      let in_box = in_bar;
      #[cfg(any(x86_desktop, arm64_desktop))]
      if in_box && matches!(id, b"composer-field" | b"composer-area") {
         let field = id == b"composer-field";
         if field {
            super::input::FIELD_DRAWN.set(true);
         }
         // SAFETY: the native div returned by Div::id is exclusively ours here.
         unsafe { super::room::named(field, out) };
         #[cfg(x86_desktop)]
         if field {
            // SAFETY: as above, `room` has put the div back.
            unsafe { super::mark::named(out) };
         }
      }
      #[cfg(any(x86_desktop, target_os = "macos"))]
      if in_box && id == b"autocomplete-listbox" {
         super::input::LIST_DRAWN.set(true);
      }
      // Newer clients draw the message field in a render of its own.
      if in_box && id == ANCHOR {
         let _ = panic::catch_unwind(AssertUnwindSafe(|| join(out)));
      } else if in_panel && crate::user_panel::is_anchor(id) {
         crate::user_panel::join(out);
      } else if in_panel && id == ACCOUNT_ANCHOR {
         let _ = panic::catch_unwind(AssertUnwindSafe(|| join_account(out)));
      } else {
         crate::user_panel::clear_under(id, out);
      }
      out
   }

   /// Whether plugins have buttons in the message box's row.
   pub(super) fn any() -> bool {
      !shown(&BUTTONS.lock().unwrap_or_else(PoisonError::into_inner)).is_empty()
   }

   /// Whether `Div::id` is hooked, which `phoenix.ui.addUserPanel` draws
   /// through too.
   pub fn ids_hooked() -> bool {
      ORIG_ID.get().is_some()
   }

   /// Leaves room at the end of the message field and puts the plugin buttons
   /// in it, so they come before the gift button like the original's, on the
   /// field's first line.
   fn join(field: *mut RawDiv) {
      let all = BUTTONS.lock().unwrap_or_else(PoisonError::into_inner);
      let buttons = shown(&all);
      if buttons.is_empty() {
         return;
      }
      let Some(mut ours) = h_row(0.0, false) else {
         return;
      };
      let count = f32::from(u8::try_from(buttons.len()).unwrap_or(u8::MAX));
      let room = STEP_PX.mul_add(count, buttons.iter().copied().map(over_step).sum::<f32>());
      style_div(&mut ours, |s| {
         s.lengths(&s.at.gap, gpui_px(STEP_PX - BOX_PX));
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui_px((LINE_PX - BOX_PX) / 2.0));
         s.length(s.at.inset[1], gpui_px(STEP_PX - BOX_PX));
      });
      for button in &buttons {
         let icon = button.width.unwrap_or(BAR_ICON_PX);
         let pad = Some(gpui_px((BOX_PX - icon) / 2.0));
         if let Some(cell) = icon_button(button, gpui_px(icon), pad, PANE.get(), None) {
            ours = push_cell(ours, cell, button, "sunbird-composer");
         }
      }
      drop(buttons);
      drop(all);
      let joined = |mut div: RawDiv| {
         style_div(&mut div, |s| {
            s.length(s.at.padding[1], gpui_px(room));
         });
         push_div(div, ours)
      };
      // SAFETY: `field` holds the div `Div::id` just returned.
      unsafe { crate::gpui::remake(field.cast(), joined) };
      crate::health::slot_drawn(phoenix_runtime::MountSlot::ComposerActions);
   }

   /// Builds the row of account buttons, with right padding when nested inside
   /// `account-input-pair` on pre-2.0.101321 builds.
   fn build_account_row(pad_right: bool) -> Option<RawDiv> {
      const ALIGN_CENTER: u8 = 4;
      let buttons = ACCOUNT.lock().unwrap_or_else(PoisonError::into_inner);
      if buttons.is_empty() {
         return None;
      }
      let mut ours = h_row(0.0, false)?;
      style_div(&mut ours, |s| {
         s.lengths(&s.at.gap, gpui_px(ACCOUNT_GAP_PX));
         s.set(s.at.align_items, ALIGN_CENTER);
         if pad_right {
            s.length(s.at.padding[1], gpui_px(ACCOUNT_GAP_PX));
         }
      });
      let plain = plate::shown().then_some(PLATED_ICON);
      for button in buttons.iter() {
         let pad = Some(gpui_px(ACCOUNT_PAD_PX));
         if let Some(cell) = icon_button(button, gpui_px(ACCOUNT_ICON_PX), pad, 0, plain) {
            ours = push_cell(ours, cell, button, "sunbird-account");
         }
      }
      drop(buttons);
      crate::health::slot_drawn(phoenix_runtime::MountSlot::AccountActions);
      Some(ours)
   }

   /// Puts the account buttons first in the microphone pair, so they sit
   /// ahead of Mute, in boxes the size of the row's own buttons.
   fn join_account(pair: *mut RawDiv) {
      let Some(ours) = build_account_row(true) else {
         return;
      };
      // SAFETY: `pair` holds the div `Div::id` just returned.
      unsafe { crate::gpui::push_into(pair.cast(), ours) };
   }

   /// Tooltips plugins hold open, as the button, the text and when it closes.
   static HELD_TIPS: Mutex<Vec<(u64, String, Instant)>> = Mutex::new(Vec::new());

   /// The button `plugin` mounted with `tag` in the message bar or the account
   /// row.
   fn mounted(plugin: &str, tag: u32) -> Option<u64> {
      [&BUTTONS, &ACCOUNT].into_iter().find_map(|buttons| {
         #[expect(
            clippy::needless_collect,
            reason = "the lock goes before that of the mounts is taken"
         )]
         let ids: Vec<u64> = buttons
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|button| button.id)
            .collect();
         ids.into_iter().find(|&id| {
            id & OWNED != 0
               && imports::mounted_by(id).is_some_and(|owner| owner.0 == plugin && owner.1 == tag)
         })
      })
   }

   /// Text plugins put beside a button's icon, by button, with its color.
   static TEXTS: Mutex<Vec<(u64, String, Option<u32>)>> = Mutex::new(Vec::new());

   /// Draws `text` after the icon of the button `plugin` mounted with `tag`,
   /// in `color` or the icon's own, and with no text only the icon again.
   /// False when it has no button there.
   pub fn set_text(plugin: &str, tag: u32, text: &str, color: Option<u32>) -> bool {
      let Some(id) = mounted(plugin, tag) else {
         return false;
      };
      let mut texts = TEXTS.lock().unwrap_or_else(PoisonError::into_inner);
      let before = texts
         .iter()
         .position(|(held, ..)| *held == id)
         .map_or_else(String::new, |at| texts.swap_remove(at).1);
      if !text.is_empty() {
         texts.push((id, text.to_owned(), color));
      }
      drop(texts);
      if ems(&before).to_bits() != ems(text).to_bits() {
         super::room::refresh();
      }
      invalidate_composers();
      true
   }

   /// How far `button` reaches past the step each one gets in the message box:
   /// its text beside the icon, or its label in place of one. The typing area
   /// takes the presses of what is not left free for them.
   fn over_step(button: &Button) -> f32 {
      if button.icon.is_none() {
         let label = ems(&button.label).mul_add(LABEL_PX, BOX_PX - BAR_ICON_PX);
         return (label - BOX_PX).max(0.0);
      }
      TEXTS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .iter()
         .find(|(held, ..)| *held == button.id)
         .map_or(0.0, |(_, text, _)| {
            crate::headers::chrome_px(ems(text).mul_add(BESIDE_PX, BESIDE_GAP_PX))
         })
   }

   /// About how wide Discord's font draws `text`, in font sizes, sooner too
   /// wide than too narrow.
   fn ems(text: &str) -> f32 {
      text
         .chars()
         .map(|letter| {
            match letter {
               ' ' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | 'i' | 'j' | 'l' | 'I' => 0.35,
               'm' | 'w' | 'M' | 'W' | '@' | '%' => 1.1,
               'A'..='Z' => 0.85,
               ' '..='~' => 0.7,
               _ => 1.1,
            }
         })
         .sum()
   }

   /// The text beside button `id`'s icon, drawn `color` where it has none of
   /// its own.
   fn beside(id: u64, color: [f32; 4]) -> Option<RawDiv> {
      const NOWRAP: u8 = 1;
      const MEDIUM: f32 = 500.0;
      let (text, own) = TEXTS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .iter()
         .find(|(held, ..)| *held == id)
         .map(|(_, text, own)| (text.clone(), *own))?;
      let mut label = raw_div()?;
      style_div(&mut label, |s| {
         s.length(s.at.font_size, gpui::zoomed(BESIDE_PX));
         s.length(s.at.line_height, gpui::zoomed(16.0));
         s.length(s.at.margin[3], gpui::zoomed(BESIDE_GAP_PX));
         s.set(s.at.white_space, NOWRAP);
         s.float(s.at.flex_shrink, 0.0);
         if let Some(weight) = s.at.font_weight {
            s.float(weight, MEDIUM);
         }
         s.hsla(s.at.text_color, own.map_or(color, gpui::argb_to_hsla));
      });
      push_any(&mut label, &mut str_to_any(&text)?);
      Some(label)
   }

   /// Holds `text` open over the button `plugin` mounted with `tag` for
   /// `time`, or with no text lets go of it. False when it has none there.
   pub fn hold_tooltip(plugin: &str, tag: u32, text: &str, time: Duration) -> bool {
      let Some(id) = mounted(plugin, tag) else {
         return false;
      };
      let until = Instant::now() + time;
      let mut tips = HELD_TIPS.lock().unwrap_or_else(PoisonError::into_inner);
      tips.retain(|(held, ..)| *held != id);
      if !text.is_empty() {
         tips.push((id, text.to_owned(), until));
         let _ = std::thread::Builder::new()
            .name("sunbird-tooltip".to_owned())
            .spawn(move || {
               std::thread::sleep(time);
               // A later one for the button outlives this one.
               if held_tip(id).is_none() {
                  invalidate_composers();
               }
            });
      }
      drop(tips);
      invalidate_composers();
      true
   }

   /// The text held open over button `id`.
   fn held_tip(id: u64) -> Option<String> {
      let now = Instant::now();
      let mut tips = HELD_TIPS.lock().unwrap_or_else(PoisonError::into_inner);
      tips.retain(|(.., until)| *until > now);
      tips
         .iter()
         .find(|(held, ..)| *held == id)
         .map(|(_, text, _)| text.clone())
   }

   /// `text` in a box like Discord's tooltips, centered over what holds it.
   fn tooltip_box(text: &str) -> Option<RawDiv> {
      /// Wider than any tooltip, so centering in it centers over the button.
      const REACH: f32 = -200.0;
      const JUSTIFY_CENTER: u8 = 4;
      const NOWRAP: u8 = 1;
      let colors = crate::popout::Colors::now();
      let mut card = raw_div()?;
      style_div(&mut card, |s| {
         let background = crate::popout::token("background-surface-highest", [0.0, 0.0, 0.12, 1.0]);
         s.solid_background(background);
         s.lengths(&s.at.corner_radii, gpui::zoomed(8.0));
         s.lengths(&s.at.padding, gpui::zoomed(8.0));
         s.length(s.at.font_size, gpui::zoomed(14.0));
         s.length(s.at.line_height, gpui::zoomed(18.0));
         if let Some(weight) = s.at.font_weight {
            s.float(weight, 500.0);
         }
         s.set(s.at.white_space, NOWRAP);
         s.float(s.at.flex_shrink, 0.0);
         s.hsla(s.at.text_color, colors.strong);
      });
      push_any(&mut card, &mut str_to_any(text)?);
      let mut row = h_row(0.0, false)?;
      style_div(&mut row, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[2], gpui::fraction(1.0));
         s.length(s.at.inset[1], gpui_px(REACH));
         s.length(s.at.inset[3], gpui_px(REACH));
         s.length(s.at.padding[2], gpui::zoomed(8.0));
         s.set(s.at.justify_content, JUSTIFY_CENTER);
      });
      Some(push_div(row, card))
   }

   /// `row` with `cell` added, inside a tooltip of `button`'s label when
   /// tooltips were found. `prefix` names the tooltip's element.
   fn push_cell(mut row: RawDiv, mut cell: RawDiv, button: &Button, prefix: &str) -> RawDiv {
      if let Some(tip) = held_tip(button.id).as_deref().and_then(tooltip_box) {
         cell = push_div(cell, tip);
         return push_div(row, cell);
      }
      match CLICKABLE.get() {
         Some(found) => {
            let id = format!("{prefix}-{}", button.id);
            push_any(&mut row, &mut tooltipped(cell, &id, &button.label, found));
            row
         },
         None => push_div(row, cell),
      }
   }

   /// Mana's `Clickable`, which the buttons sit in for their tooltips.
   static CLICKABLE: OnceLock<clickable::Clickable> = OnceLock::new();
   /// Bytes a `Clickable` is built in.
   const CLICKABLE_CAP: usize = 0x400;
   /// `TooltipPlacement::Above`.
   const TOOLTIP_ABOVE: u8 = 0;

   #[cfg(x86_desktop)]
   pub fn tooltips_ready() -> bool {
      CLICKABLE.get().is_some()
   }

   fn install_tooltips(ix: &crate::located::LazyIndex<'_>) {
      let found = crate::located::get("clickable::clickable", || clickable::clickable(ix))
         .and_then(callable)
         .and_then(|found| {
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
         Err(err) => log::warn!("composer buttons: {err}, buttons have no tooltips"),
      }
   }

   /// `found` with `new` and `into_any` callable with the return slot first,
   /// as arm64 takes it in `x8`.
   fn callable(found: clickable::Clickable) -> Result<clickable::Clickable, String> {
      if crate::X86_CODE {
         return Ok(found);
      }
      let thunk = |func: usize| {
         phoenix_hook::image::sret_caller(func)
            .ok_or_else(|| format!("no memory for a Clickable thunk to {func:#x}"))
      };
      Ok(clickable::Clickable {
         new: thunk(found.new)?,
         into_any: thunk(found.into_any)?,
         ..found
      })
   }

   /// `cell` inside a Mana `Clickable` with element id `id`, which shows
   /// `label` as its tooltip above it.
   fn tooltipped(
      cell: RawDiv,
      id: &str,
      label: &str,
      found: &clickable::Clickable,
   ) -> RawAnyElement {
      type NewFn =
         unsafe extern "C" fn(*mut u8, *const u8, usize, *mut gpui::SharedString) -> *mut u8;
      #[repr(C)]
      struct NamedInteger {
         name: *const u8,
         len:  usize,
         key:  u64,
      }
      type NewByIdFn =
         unsafe extern "C" fn(*mut u8, *const NamedInteger, *mut gpui::SharedString) -> *mut u8;
      type IntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut u8) -> *mut RawAnyElement;
      let mut inner = std::mem::MaybeUninit::<RawAnyElement>::uninit();
      write_any(cell, inner.as_mut_ptr());
      let id = gpui::intern_str(id);
      let mut label = gpui::SharedString::from_str(label);
      let mut built = gpui::Scratch::<CLICKABLE_CAP>::zeroed();
      let mut out = std::mem::MaybeUninit::<RawAnyElement>::uninit();
      // SAFETY: `found` was located and checked at install: `new` builds a
      // `found.size`-byte `Clickable`, which `built` holds, taking the label
      // and the string or string/key pair `found.id` describes; the name is interned;
      // its `Div`, as large as ours, sits in it at `found.inner`, the
      // placement byte at `found.tooltip`; and `into_any` consumes it.
      unsafe {
         let mut inner = inner.assume_init();
         let into_any = std::mem::transmute::<usize, IntoAnyFn>(found.into_any);
         match found.id {
            IdArg::Str => {
               let new = std::mem::transmute::<usize, NewFn>(found.new);
               new(built.as_mut_ptr(), id.as_ptr(), id.len(), &raw mut label);
            },
            IdArg::NamedInteger => {
               let new = std::mem::transmute::<usize, NewByIdFn>(found.new);
               let element = NamedInteger { name: id.as_ptr(), len: id.len(), key: 0 };
               new(built.as_mut_ptr(), &raw const element, &raw mut label);
            },
         }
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
   impl Button {
      /// The button with `icon` drawn on it, a part of it that has a color of
      /// its own over the rest.
      #[must_use]
      pub fn drawn(mut self, icon: Option<&phoenix_runtime::IconSpec>) -> Self {
         use crate::icons;

         let marked = icon.and_then(icons::marked);
         self.width = icon.and_then(icons::width);
         self.icon = marked
            .as_ref()
            .map(|(rest, ..)| rest)
            .or(icon)
            .and_then(icons::path);
         self.mark = marked
            .as_ref()
            .and_then(|(_, mark, color)| Some((icons::path(mark)?, *color)));
         self
      }
   }

   /// `button` drawn like the chat bar's own, with its label as a tooltip
   /// where Mana's `Clickable` was found.
   pub fn element(button: &Button) -> Option<RawAnyElement> {
      let cell = icon_button(button, gpui_rems(ICON_REMS), None, 0, None)?;
      match CLICKABLE.get() {
         Some(found) => {
            let id = format!("sunbird-gif-{}", button.id);
            Some(tooltipped(cell, &id, &button.label, found))
         },
         None => gpui::div_any(cell),
      }
   }

   /// Whether [`with_tooltip`] puts one over anything.
   pub fn has_tooltips() -> bool {
      CLICKABLE.get().is_some()
   }

   /// `cell` with `label` as its tooltip above it where Mana's `Clickable`
   /// was found, `id` naming the tooltip's element.
   pub fn with_tooltip(cell: RawDiv, id: &str, label: &str) -> Option<RawAnyElement> {
      match CLICKABLE.get() {
         Some(found) => Some(tooltipped(cell, id, label, found)),
         None => gpui::div_any(cell),
      }
   }

   /// A button drawn like the chat bar's own: its icon in Discord's
   /// interactive icon color, or the plugin's tint while it has one, `size`
   /// wide with `pad` around it, in the chat bar of `pane` if it is in one.
   fn icon_button(
      button: &Button,
      size: u64,
      pad: Option<u64>,
      pane: usize,
      plain: Option<u32>,
   ) -> Option<RawDiv> {
      let color = button.tint.or(plain).map_or_else(
         || crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().icon, None),
         gpui::argb_to_hsla,
      );
      let mut cell = h_row(0.0, false)?;
      style_div(&mut cell, |s| {
         s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
         if let Some(pad) = pad {
            s.lengths(&s.at.padding, pad);
         }
         if let Some(background) = button.background {
            s.solid_background(gpui::argb_to_hsla(background));
            s.lengths(&s.at.corner_radii, gpui_rems(0.5));
         }
      });
      if let Some(mut icon) = button
         .icon
         .and_then(|path| svg_any(path, size, color))
      {
         push_any(&mut cell, &mut icon);
         if let Some((path, color)) = button.mark
            && let Some(mut mark) = svg_any(path, size, gpui::argb_to_hsla(color))
            && let Some(mut over) = raw_div()
         {
            style_div(&mut over, |s| {
               let inset = pad.unwrap_or_else(|| gpui_px(0.0));
               s.set(s.at.position, gpui::POSITION_ABSOLUTE);
               s.length(s.at.inset[0], inset);
               s.length(s.at.inset[3], inset);
            });
            push_any(&mut over, &mut mark);
            cell = push_div(cell, over);
         }
         if let Some(label) = beside(button.id, color) {
            cell = push_div(cell, label);
         }
      } else {
         let mut label = raw_div()?;
         style_div(&mut label, |s| {
            s.length(s.at.font_size, gpui_px(LABEL_PX));
            s.length(s.at.line_height, gpui_px(18.0));
            s.hsla(s.at.text_color, color);
         });
         let mut text = str_to_any(&button.label)?;
         push_any(&mut label, &mut text);
         cell = push_div(cell, label);
      }
      let spot = Box::into_raw(Box::new(Spot {
         button: button.id,
         pane,
      }));
      if !modal::listen_mouse_down(&mut cell, spot.cast(), &MOUSE_VTBL) {
         // SAFETY: no listener took it.
         drop(unsafe { Box::from_raw(spot) });
      }
      Some(cell)
   }

   /// A press on a plugin button. Its data pointer is the [`Spot`] of
   /// [`icon_button`], from our own heap, so the closure is zero-sized to GPUI,
   /// which only drops it.
   static MOUSE_VTBL: RcFnVtbl = RcFnVtbl {
      drop_in_place: drop_spot as *const c_void,
      size:          0,
      align:         1,
      call_once:     mouse_press as *const c_void,
      call_mut:      mouse_press as *const c_void,
      call:          mouse_press as *const c_void,
      extra:         ptr::null(),
   };

   const unsafe extern "C" fn noop_drop(_data: *mut u8) {}

   unsafe extern "C" fn drop_spot(spot: *mut Spot) {
      // SAFETY: GPUI drops the listener that owns it once.
      drop(unsafe { Box::from_raw(spot) });
   }

   /// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
   unsafe fn mouse_press(
      spot: *const Spot,
      event: *mut u8,
      phase: u8,
      hitbox: *const c_void,
      window: *const c_void,
      app: *mut u8,
   ) {
      let _ = panic::catch_unwind(|| {
         if phase == modal::PHASE_BUBBLE && modal::hovered(hitbox, window) {
            // SAFETY: the listener's `Spot`, which lives as long as it does.
            let spot = unsafe { *spot };
            let id = spot.button;
            // SAFETY: GPUI hands listeners its live MouseDownEvent.
            let context = unsafe { ContextButton::of(event) };
            // SAFETY: this listener's live hitbox.
            let fresh = unsafe { crate::plugin_menu::button_pressed(id, hitbox) };
            if context.is_some() && !fresh {
               return;
            }
            // Resolve on the UI thread before another draw can reuse the pane.
            let channel = spot.channel().or_else(|| bar_channel(window));
            let taken = context.is_some_and(|mouse| {
               button_context(id, &ContextPress {
                  place: place_of(id),
                  mouse,
                  channel,
                  message: None,
               })
            });
            if taken {
               // Else Discord's own menu for the text field opens on top.
               // SAFETY: GPUI hands listeners its live `App`.
               unsafe { modal::stop_propagation(app) };
            }
            // A middle click no one takes does nothing, as on Discord's own buttons.
            if !taken && context != Some(ContextButton::Middle) {
               // GPUI draws the picker over the toast a press may raise, so it
               // closes through Discord's own Ctrl+G, as `gif_menu` does.
               #[cfg(any(x86_desktop, target_os = "macos"))]
               if crate::gif_picker::holds(id) {
                  crate::gpui_shortcuts::press_after_input(&[b"g"]);
               }
               let picker = BUTTONS
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .iter()
                  .find(|button| button.id == id)
                  .and_then(|button| button.picker);
               let side = if let Some(picker) = picker {
                  if event.is_null() {
                     return;
                  }
                  // SAFETY: GPUI passes the live MouseDownEvent here, as in
                  // double_click::right_press.
                  let byte = unsafe { event.add(crate::double_click::BUTTON).read() };
                  let Some((side, action)) = picker.route(byte) else {
                     return;
                  };
                  if let Some(action) = action {
                     let (key, shift) = action.shortcut();
                     #[cfg(all(windows, x86_desktop))]
                     crate::gpui_shortcuts::picker_after_input(key, shift);
                     #[cfg(not(all(windows, x86_desktop)))]
                     let _ = (key, shift);
                  }
                  Some(side)
               } else {
                  None
               };
               let _ = worker().send((id, channel, side));
            }
         }
      });
   }

   /// Where button `id` is drawn.
   fn place_of(id: u64) -> ButtonPlace {
      let account = ACCOUNT
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .iter()
         .any(|button| button.id == id);
      if account { ButtonPlace::Account } else { ButtonPlace::Composer }
   }

   /// The channel of the chat bar drawn in `window`, the `&Window` GPUI hands
   /// a listener.
   #[cfg(any(x86_desktop, arm64_desktop))]
   fn bar_channel(window: *const c_void) -> Option<u64> {
      if window.is_null() {
         return None;
      }
      super::input::window_channel(window.addr())
   }

   #[cfg(not(any(x86_desktop, arm64_desktop)))]
   const fn bar_channel(_window: *const c_void) -> Option<u64> {
      None
   }

   unsafe extern "C" fn detour(
      a0: usize,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
   ) -> RawAnyElement {
      let orig = *ORIG.get().expect("the detour only runs once ORIG is set");
      // The emoji button's wrapper is named while the bar renders.
      let previous_pane = PANE.replace(a0);
      #[cfg(any(x86_desktop, arm64_desktop))]
      let previous_field = super::input::FIELD_DRAWN.replace(false);
      #[cfg(any(x86_desktop, target_os = "macos"))]
      let previous_list = super::input::LIST_DRAWN.replace(false);
      #[cfg(any(x86_desktop, target_os = "macos"))]
      // SAFETY: these are the original arguments in the slots checked by view_notify.
      unsafe {
         observe_app([a0, a1, a2, a3, a4]);
      }
      // Where the box has a render of its own, `field_detour` places it.
      #[cfg(any(x86_desktop, arm64_desktop))]
      let draws_field = super::input::bar_draws_field();
      #[cfg(any(x86_desktop, arm64_desktop))]
      let drawing = draws_field.then(|| {
         // SAFETY: the locator verified that this render draws the pane's editor.
         super::room::DRAWING.replace(unsafe { super::input::make_room(a0, a4) })
      });
      #[cfg(x86_desktop)]
      let previous_channel = super::mark::CHANNEL.replace(a1 as u64);
      // SAFETY: forwards every argument to the render.
      let mut out = unsafe { orig(a0, a1, a2, a3, a4) };
      #[cfg(x86_desktop)]
      super::mark::CHANNEL.set(previous_channel);
      #[cfg(any(x86_desktop, arm64_desktop))]
      if let Some(previous) = drawing {
         super::room::DRAWING.set(previous);
      }
      PANE.set(previous_pane);
      #[cfg(any(x86_desktop, arm64_desktop))]
      if super::input::FIELD_DRAWN.replace(previous_field) && draws_field {
         // SAFETY: the render has released its child borrows. Its pane,
         // Window and Context stay live until this detour returns.
         unsafe { super::input::apply(a0, a1, a3, a4) };
      }
      #[cfg(any(x86_desktop, target_os = "macos"))]
      super::input::LIST_DRAWN.set(previous_list);
      let _ = panic::catch_unwind(AssertUnwindSafe(|| decorate(&raw mut out)));
      // Where the message box has its own render, only that one is handed the
      // channel, and it floats them there.
      #[cfg(any(x86_desktop, arm64_desktop))]
      let floats_here = super::input::bar_draws_field();
      #[cfg(not(any(x86_desktop, arm64_desktop)))]
      let floats_here = true;
      if floats_here {
         let _ =
            panic::catch_unwind(AssertUnwindSafe(|| super::popup::decorate(&raw mut out, a1 as u64)));
      }
      out
   }

   #[cfg(any(x86_desktop, target_os = "macos"))]
   unsafe fn observe_app(args: [usize; 5]) {
      let Some(&cx) = crate::redraw::composer_window()
         .and_then(|slot| args.get(slot + 1))
         .filter(|&&cx| cx != 0)
      else {
         return;
      };
      // SAFETY: the locator verifies the hidden result slot, the Window,
      // and that this UI-thread render reads the App at the start of Context.
      unsafe {
         crate::redraw::observe_app(ptr::with_exposed_provenance::<*mut c_void>(cx).read());
      }
   }

   /// Puts the plugin buttons in a row ahead of the element `sret` holds, on
   /// desktops without the `Div::id` hook.
   fn decorate(sret: *mut RawAnyElement) {
      // Where the buttons join the message field, the bar is left as is.
      if ORIG_ID.get().is_some() {
         return;
      }
      let all = BUTTONS.lock().unwrap_or_else(PoisonError::into_inner);
      let buttons = shown(&all);
      if buttons.is_empty() {
         return;
      }
      let Some(mut row) = h_row(4.0, false) else {
         return;
      };
      for button in &buttons {
         let variant = if button.tint.is_some() {
            BtnVariant::Primary
         } else {
            BtnVariant::Secondary
         };
         let id = format!("sunbird-composer-{}", button.id);
         if let Some(built) = build_raw_button(
            &id,
            &button.label,
            variant,
            BtnSize::Small,
            &raw const PRESS_VTBL,
            button.id,
         ) {
            row = push_raw_button(row, built);
         }
      }
      drop(buttons);
      drop(all);
      let Some(mut bar) = raw_div() else {
         return;
      };
      // The bar fills its parent, so it shrinks to the width the buttons leave.
      style_div(&mut row, |style| style.length(style.at.size[0], W_FULL));
      style_div(&mut bar, |style| {
         style.length(style.at.size[0], W_FULL);
         style.length(style.at.min_size[0], gpui_px(0.0));
         style.float(style.at.flex_shrink, 1.0);
      });
      // SAFETY: moves the rendered element out of `sret`, which gets it back or
      // the row holding it.
      let mut orig = unsafe { ptr::read(sret) };
      if !push_any(&mut bar, &mut orig) {
         // SAFETY: puts back the element read above, which nothing took.
         unsafe { ptr::write(sret, orig) };
         return;
      }
      write_any(push_div(row, bar), sret);
      crate::health::slot_drawn(phoenix_runtime::MountSlot::ComposerActions);
   }

   static PRESS_VTBL: RcFnVtbl = RcFnVtbl {
      drop_in_place: ptr::null(),
      size:          size_of::<u64>(),
      align:         align_of::<u64>(),
      call_once:     press as *const c_void,
      call_mut:      press as *const c_void,
      call:          press as *const c_void,
      extra:         ptr::null(),
   };

   unsafe extern "C" fn press(
      id: *const u64,
      _event: *const c_void,
      window: *mut c_void,
      _app: *mut c_void,
   ) {
      if id.is_null() {
         return;
      }
      // SAFETY: GPUI passes a pointer to the `u64` payload of the `Rc` that
      // `build_raw_button` allocated.
      let id = unsafe { *id };
      let _ = worker().send((id, bar_channel(window.cast_const()), None));
   }

   /// A button's id, the channel of the bar it sat in, and which side of the
   /// mouse pressed a picker button.
   type Press = (u64, Option<u64>, Option<&'static str>);

   fn worker() -> &'static mpsc::Sender<Press> {
      static WORKER: OnceLock<mpsc::Sender<Press>> = OnceLock::new();
      WORKER.get_or_init(|| {
         let (tx, rx) = mpsc::channel::<Press>();
         let _ = std::thread::Builder::new()
            .name("sunbird-composer".to_owned())
            .spawn(move || {
               while let Ok((id, channel, side)) = rx.recv() {
                  if id & OWNED != 0 {
                     imports::pressed(id, channel);
                  } else if let Some(engine) = phoenix_runtime::engine() {
                     js::ui::press_composer_button(&engine, id, channel, side);
                  }
               }
            });
         tx
      })
   }

   #[cfg(test)]
   mod tests {
      use super::*;

      #[test]
      fn what_stands_beside_an_icon_or_for_one_gets_room() {
         let mut button = Button {
            picker:     None,
            id:         u64::MAX - 7,
            label:      "Latency".to_owned(),
            tint:       None,
            background: None,
            icon:       Some("icon.svg"),
            mark:       None,
            width:      None,
         };
         assert_eq!(over_step(&button).to_bits(), 0.0_f32.to_bits());
         TEXTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((button.id, "202ms".to_owned(), None));
         let room = over_step(&button);
         assert!((48.0..60.0).contains(&room), "drawn 48 wide, got {room}");
         button.icon = None;
         assert!(over_step(&button) > 25.0, "a label is wider than an icon");
         button.label = "A".to_owned();
         assert_eq!(over_step(&button).to_bits(), 0.0_f32.to_bits());
      }
   }
}

#[cfg(test)]
mod picker_tests {
   use super::buttons::Picker;
   use crate::double_click::{
      LEFT,
      RIGHT,
   };

   #[test]
   fn composer_picker_only_dispatches_on_left_press() {
      for picker in [Picker::Upload, Picker::Gif, Picker::Emoji] {
         assert_eq!(picker.route(LEFT), Some(("left", Some(picker))));
         assert_eq!(picker.route(RIGHT), Some(("right", None)));
         assert_eq!(picker.route(4), None);
         assert_eq!(picker.route(0), None);
      }
   }

   #[test]
   fn composer_picker_has_a_closed_shortcut_list() {
      assert_eq!(Picker::named("upload").unwrap().shortcut(), (b"u", true));
      assert_eq!(Picker::named("gif").unwrap().shortcut(), (b"g", false));
      assert_eq!(Picker::named("emoji").unwrap().shortcut(), (b"e", false));
      assert_eq!(Picker::named("enter"), None);
      assert_eq!(Picker::named(""), None);
   }
}
