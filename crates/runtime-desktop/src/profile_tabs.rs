//! A plugin's own tab in the full profile: the first `tabs` answer with
//! `items` becomes the last tab of Discord's own bar, its items one row each.
//! A press on a row fires `pressed` with `what: "tab-item"`.
//!
//! Discord's tabs have a kind, a byte, and one of them is unused: it has no
//! label and an empty panel. The plugin's tab takes that one.
//! [`phoenix_sigs::locate::profile_tabs::tabs`] finds where the list, the
//! choice, the press and the panel are made.

use std::{
   cell::Cell,
   collections::VecDeque,
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicIsize,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::profile_tabs::Choose;

use crate::{
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      zoomed,
   },
   popout::{
      Colors,
      text,
   },
   profile::{
      ListTab,
      TabItem,
   },
};

/// `(out: &mut Vec<{kind, label}>, iter) -> out`.
type CollectFn = unsafe extern "C" fn(*mut u8, usize) -> *mut u8;
/// `(&view, kinds, len) -> kind`.
type ChooseFn = unsafe extern "C" fn(*const u8, *const u8, usize) -> u8;
/// `(&mut stored, kinds, len) -> whether the stored kind is listed`.
type ListedFn = unsafe extern "C" fn(*mut u8, *const u8, usize) -> bool;
/// `(&mut view, cx)`, after a press stored its kind.
type PressedFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
/// `(out: &mut Div, &Location) -> out`.
type ContentFn = unsafe extern "C" fn(*mut u8, usize) -> *mut u8;
/// `() -> pixels`, or `(&zoom) -> factor`, where the first reads no argument.
type GapFn = unsafe extern "C" fn(*const u8) -> f32;
/// `(out: &mut Div, parent: &mut Div, &mut TabBar) -> out`.
type PushFn = unsafe extern "C" fn(*mut u8, *mut RawDiv, *mut u8) -> *mut u8;

/// The kind Discord leaves unused, also what a new profile starts with.
const KIND: u8 = 0;
/// Stored once the plugin's tab was pressed, which tells it from a profile
/// where nothing was.
const PICKED: u8 = 0xF0;
const MAX_TABS: usize = 32;
const ICON: f32 = 40.0;
/// What is left of the gap between two tabs once the plugin's joins them, as
/// Equicord's own style leaves it: 16 px of 24.
const GAP_LEFT: f32 = 16.0 / 24.0;

static COLLECT: OnceLock<CollectFn> = OnceLock::new();
static CHOOSE: OnceLock<ChooseFn> = OnceLock::new();
static LISTED: OnceLock<ListedFn> = OnceLock::new();
static PRESSED: OnceLock<PressedFn> = OnceLock::new();
static CONTENT: OnceLock<ContentFn> = OnceLock::new();
static GAP: OnceLock<GapFn> = OnceLock::new();
static PUSH: OnceLock<PushFn> = OnceLock::new();
/// Where the view stores the pressed tab's kind.
static STORED: AtomicIsize = AtomicIsize::new(0);

thread_local! {
   /// Whether the bar being built has the plugin's tab.
   static ADDED: Cell<bool> = const { Cell::new(false) };
   /// The view's field [`listed`] lent [`KIND`] to, while the panel it opens
   /// is not drawn yet.
   static LENT: Cell<*mut u8> = const { Cell::new(std::ptr::null_mut()) };
}

/// The users and item ids listeners name by their place plus one, so a press
/// is always on the row that was shown. Rows draw every frame, and a pair
/// already here keeps its place. Places are never given out twice, so a
/// listener from before the oldest were dropped finds nothing.
static ITEMS: Mutex<Items> = Mutex::new(Items {
   first: 0,
   pairs: VecDeque::new(),
});

struct Items {
   /// The place of the first pair.
   first: usize,
   pairs: VecDeque<(u64, String)>,
}

impl Items {
   /// The most kept, several full tabs.
   const MOST: usize = 512;

   fn place(&mut self, user: u64, id: &str) -> usize {
      if let Some(at) = self
         .pairs
         .iter()
         .position(|pair| pair.0 == user && pair.1 == id)
      {
         return self.first + at;
      }
      if self.pairs.len() >= Self::MOST {
         self.pairs.pop_front();
         self.first += 1;
      }
      self.pairs.push_back((user, id.to_owned()));
      self.first + self.pairs.len() - 1
   }

   fn at(&self, place: usize) -> Option<&(u64, String)> {
      self.pairs.get(place.checked_sub(self.first)?)
   }
}

static ITEM_VTBL: RcFnVtbl = RcFnVtbl::zst(item_press as *const c_void);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !crate::modal::can_listen() || gpui::layout().is_none() {
      log::warn!("profile tabs: this build's element layout or mouse listeners are not known");
      return;
   }
   let found = match crate::located::get("profile_tabs::tabs", || {
      phoenix_sigs::locate::profile_tabs::tabs(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile tabs: {err}");
         return;
      },
   };
   // Read before any hook goes in, as it searches the calls they change.
   let bar = crate::located::get("profile_tabs::bar", || {
      phoenix_sigs::locate::profile_tabs::bar(ix)
   });
   STORED.store(found.stored, Ordering::Release);
   // The list goes last: without the others, a tab in it could not be opened.
   // SAFETY: all run before Discord's threads, and each detour takes what the
   // locator read off its target.
   unsafe {
      let Some(original) = crate::hook_call::<ContentFn>(
         image,
         found.content,
         content as *const () as usize,
         "profile tab panel",
      ) else {
         return;
      };
      let _ = CONTENT.set(original);
      let Some(original) = crate::hook_call::<PressedFn>(
         image,
         found.press,
         pressed as *const () as usize,
         "profile tab press",
      ) else {
         return;
      };
      let _ = PRESSED.set(original);
      match found.choose {
         Choose::Function(target) => {
            let Some(original) = crate::hook::<ChooseFn>(
               image,
               target,
               choose as *const () as usize,
               "open profile tab",
            ) else {
               return;
            };
            let _ = CHOOSE.set(original);
         },
         Choose::Listed(site) => {
            let Some(original) = crate::hook_call::<ListedFn>(
               image,
               site,
               listed as *const () as usize,
               "open profile tab",
            ) else {
               return;
            };
            let _ = LISTED.set(original);
         },
      }
      let Some(original) = crate::hook::<CollectFn>(
         image,
         found.collect,
         collect as *const () as usize,
         "profile tab list",
      ) else {
         return;
      };
      let _ = COLLECT.set(original);
   }
   match bar {
      Ok(bar) => install_bar(image, bar),
      Err(err) => log::warn!("profile tab bar: {err}"),
   }
   log::info!("profile tabs: hooked {found:x?}");
}

/// Whether Discord's bar takes the plugin's tab.
pub fn hooked() -> bool {
   COLLECT.get().is_some()
}

/// Without these the plugin's tab still opens, but may end up past the
/// profile's edge.
fn install_bar(image: &Image<'static>, bar: phoenix_sigs::locate::profile_tabs::TabBar) {
   // SAFETY: as in `install`.
   unsafe {
      if let Some(original) =
         crate::hook_call::<GapFn>(image, bar.gap, gap as *const () as usize, "profile tab gap")
      {
         let _ = GAP.set(original);
      }
      if let Some(original) = crate::hook_call::<PushFn>(
         image,
         bar.push,
         push as *const () as usize,
         "profile tab bar",
      ) {
         let _ = PUSH.set(original);
      }
   }
}

unsafe extern "C" fn gap(zoom: *const u8) -> f32 {
   // SAFETY: the original with Discord's own argument, if it takes one.
   let original = unsafe { GAP.wait()(zoom) };
   if ADDED.get() {
      original * GAP_LEFT
   } else {
      original
   }
}

/// Puts a bar with the plugin's tab in a box which scrolls sideways.
unsafe extern "C" fn push(out: *mut u8, parent: *mut RawDiv, bar: *mut u8) -> *mut u8 {
   let original = *PUSH.wait();
   let scroller = ADDED
      .replace(false)
      .then(|| std::panic::catch_unwind(scroller).ok().flatten())
      .flatten();
   let Some((scroller, mut content)) = scroller else {
      // SAFETY: the original with Discord's own arguments.
      return unsafe { original(out, parent, bar) };
   };
   let mut filled = RawDiv::zeroed();
   // SAFETY: the original moves the bar and the box into `filled`.
   unsafe { original(filled.as_mut_ptr(), &raw mut content, bar) };
   let filled = gpui::push_div(scroller, filled);
   // Discord never shrinks the box its bar is in, which would then be as wide
   // as the tabs and leave nothing to scroll.
   // SAFETY: `parent` is the `Div` Discord gave away, nobody else's by now.
   gpui::style_div(unsafe { &mut *parent }, |s| {
      s.length(s.at.min_size[0], gpui::gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
   // SAFETY: as above, and `out` is where Discord wants it.
   unsafe { gpui::child_div(out, parent, filled) };
   out
}

/// A box as wide as the profile that scrolls sideways, and the one inside it
/// that the bar goes in. The bar fills what holds it, so the inner one has to
/// take its width from the tabs for them to scroll.
fn scroller() -> Option<(RawDiv, RawDiv)> {
   let mut content = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut content, |s| {
      s.length(s.at.min_size[0], gpui::W_FULL);
      s.float(s.at.flex_shrink, 0.0);
   });
   let mut row = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
   });
   let row = crate::modal::scroll_sideways(row, "sunbird-profile-tabs")?;
   Some((row, content))
}

unsafe extern "C" fn collect(out: *mut u8, iter: usize) -> *mut u8 {
   let original = *COLLECT.wait();
   // SAFETY: the original with Discord's own arguments.
   let returned = unsafe { original(out, iter) };
   let _ = std::panic::catch_unwind(|| {
      ADDED.set(false);
      if let Some(tab) = crate::profile::list_tab(crate::profile::on_screen()) {
         ADDED.set(true);
         // SAFETY: `out` holds the `Vec` the original just made.
         unsafe { crate::completions::push_labelled(out, KIND, &tab.title) };
      }
   });
   returned
}

unsafe extern "C" fn choose(view: *const u8, kinds: *const u8, len: usize) -> u8 {
   let original = *CHOOSE.wait();
   if !view.is_null() && !kinds.is_null() && (1..=MAX_TABS).contains(&len) {
      // SAFETY: the view's own field, and the kinds Discord listed.
      let (stored, listed) = unsafe {
         (
            view.offset(STORED.load(Ordering::Acquire)).read(),
            std::slice::from_raw_parts(kinds, len),
         )
      };
      if let Some(kind) = picked(stored, listed) {
         return kind;
      }
   }
   // SAFETY: the original with Discord's own arguments.
   unsafe { original(view, kinds, len) }
}

/// Discord opens the kind `stored` holds when this says it is listed, else
/// the first one, which is never the plugin's while there is another. For the
/// plugin's tab the field gets [`KIND`] until [`content`] draws it.
unsafe extern "C" fn listed(stored: *mut u8, kinds: *const u8, len: usize) -> bool {
   let original = *LISTED.wait();
   LENT.set(std::ptr::null_mut());
   if !stored.is_null() && !kinds.is_null() && (1..=MAX_TABS).contains(&len) {
      // SAFETY: the view's own field, and the kinds Discord listed.
      let (kind, kinds) = unsafe { (stored.read(), std::slice::from_raw_parts(kinds, len)) };
      match picked(kind, kinds) {
         Some(KIND) if kind == PICKED => {
            // SAFETY: as above; the render holds the view for the whole draw.
            unsafe { stored.write(KIND) };
            LENT.set(stored);
            return true;
         },
         Some(_) => return false,
         None => {},
      }
   }
   // SAFETY: the original with Discord's own arguments.
   unsafe { original(stored, kinds, len) }
}

/// The tab to open when `stored` is the plugin's or none, else Discord's
/// choice.
fn picked(stored: u8, listed: &[u8]) -> Option<u8> {
   match stored {
      PICKED if listed.contains(&KIND) => Some(KIND),
      PICKED | KIND => {
         listed
            .iter()
            .find(|&&kind| kind != KIND)
            .or_else(|| listed.first())
            .copied()
      },
      _ => None,
   }
}

unsafe extern "C" fn pressed(view: *mut u8, cx: usize) -> usize {
   let original = *PRESSED.wait();
   // SAFETY: the original with Discord's own arguments.
   let returned = unsafe { original(view, cx) };
   if !view.is_null() {
      // SAFETY: the view's own field, which the press just wrote.
      unsafe {
         let stored = view.offset(STORED.load(Ordering::Acquire));
         if stored.read() == KIND {
            stored.write(PICKED);
         }
      }
   }
   returned
}

unsafe extern "C" fn content(out: *mut u8, location: usize) -> *mut u8 {
   let original = *CONTENT.wait();
   let lent = LENT.replace(std::ptr::null_mut());
   if !lent.is_null() {
      // SAFETY: the view's field `listed` took earlier in this same draw.
      unsafe { lent.write(PICKED) };
   }
   // SAFETY: the original with Discord's own arguments.
   let returned = unsafe { original(out, location) };
   let _ = std::panic::catch_unwind(|| {
      let user = crate::profile::on_screen();
      let Some(tab) = crate::profile::list_tab(user) else {
         return;
      };
      if let Some(panel) = gpui::with_app(gpui::known_app(), || panel(user, &tab)) {
         // SAFETY: `out` holds the `Div` the original just made.
         unsafe { gpui::push_into(out, panel) };
      }
   });
   returned
}

fn panel(user: u64, tab: &ListTab) -> Option<RawDiv> {
   let colors = Colors::now();
   if tab.items.is_empty() {
      return text(&tab.empty, 16.0, 600.0, colors.strong, true);
   }
   let mut list = gpui::v_stack(0.0)?;
   gpui::style_div(&mut list, |s| s.length(s.at.size[0], gpui::W_FULL));
   for (index, item) in tab.items.iter().enumerate() {
      if let Some(row) = row(user, index, item, &colors) {
         list = gpui::push_div(list, row);
      }
   }
   Some(list)
}

fn row(user: u64, index: usize, item: &TabItem, colors: &Colors) -> Option<RawDiv> {
   let mut line = gpui::h_row(12.0, false)?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      for side in s.at.padding {
         s.length(side, zoomed(8.0));
      }
      for corner in s.at.corner_radii {
         s.length(corner, zoomed(8.0));
      }
      s.float(s.at.flex_shrink, 0.0);
   });
   let place = ITEMS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .place(user, &item.id);
   gpui::pointing(&mut line);
   gpui::hover_background(
      &mut line,
      &format!("sunbird-tab-item-{user}-{index}"),
      colors.hover,
   );
   crate::modal::listen_mouse_down(
      &mut line,
      std::ptr::without_provenance_mut::<u8>(place + 1),
      &ITEM_VTBL,
   );
   if let Some(mut icon) = icon(item) {
      gpui::push_any(&mut line, &mut icon);
   }
   let mut column = gpui::v_stack(0.0)?;
   gpui::style_div(&mut column, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui::gpui_px(0.0));
   });
   column = gpui::push_div(column, text(&item.title, 16.0, 500.0, colors.text, true)?);
   if !item.subtitle.is_empty() {
      column = gpui::push_div(
         column,
         text(&item.subtitle, 12.0, 500.0, colors.muted, true)?,
      );
   }
   Some(gpui::push_div(line, column))
}

fn icon(item: &TabItem) -> Option<RawAnyElement> {
   gpui::image_sized(
      item.icon.as_deref()?,
      zoomed(ICON),
      zoomed(ICON),
      zoomed(ICON / 2.0),
   )
}

/// Tells the plugins an item was pressed. `data` is its place in [`ITEMS`]
/// plus one.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn item_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      let pressed = data.addr().checked_sub(1).and_then(|place| {
         ITEMS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .at(place)
            .cloned()
      });
      if let Some((user, id)) = pressed {
         crate::profile::emit_pressed("tab-item", &id, user);
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_place_stays_with_its_item() {
      let mut items = Items {
         first: 0,
         pairs: VecDeque::new(),
      };
      let first = items.place(1, "a");
      let second = items.place(2, "a");
      assert_ne!(first, second);
      assert_eq!(items.place(1, "a"), first);
      assert_eq!(items.at(second), Some(&(2, "a".to_owned())));
      for id in 0..Items::MOST {
         items.place(3, &id.to_string());
      }
      assert_eq!(items.at(first), None);
      assert_ne!(items.place(1, "a"), first);
   }

   #[test]
   fn a_new_profile_opens_discords_first_tab() {
      assert_eq!(picked(KIND, &[1, 4, KIND]), Some(1));
      assert_eq!(picked(KIND, &[KIND]), Some(KIND));
   }

   #[test]
   fn the_plugins_tab_opens_once_pressed() {
      assert_eq!(picked(PICKED, &[1, 4, KIND]), Some(KIND));
      assert_eq!(picked(PICKED, &[1, 4]), Some(1));
      assert_eq!(picked(4, &[1, 4, KIND]), None);
   }
}
