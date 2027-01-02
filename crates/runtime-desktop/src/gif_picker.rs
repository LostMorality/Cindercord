//! Plugin buttons beside the GIF picker's search bar.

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
         AtomicUsize,
         Ordering,
      },
   },
};
#[cfg(any(x86_desktop, target_os = "macos"))]
use std::time::Duration;

use phoenix_hook::image::Image;
use phoenix_runtime::MenuEntry;
use phoenix_sigs::locate::gif_picker::{
   self,
   GifPicker,
};

use crate::{
   accessories,
   composer::buttons::{
      self,
      Button,
   },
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
      style_div,
   },
};
#[cfg(any(x86_desktop, target_os = "macos"))]
use crate::redraw::{
   self,
   EntityId,
};

/// A plugin button, drawn as Discord's own select over `menu` when it has
/// rows, or with `several` as one that takes several picks, stays open while
/// it does and says the button's label.
struct Entry {
   button:  Button,
   menu:    Vec<MenuEntry>,
   several: bool,
}

/// The multi-select whose list is open, by its button.
static LISTED: Mutex<Option<u64>> = Mutex::new(None);
/// The picker drawn last. Another one starts with its lists closed, unless
/// [`refresh`] made it.
static PICKER: AtomicUsize = AtomicUsize::new(0);
static REOPENING: AtomicBool = AtomicBool::new(false);
/// The GIF tab drawn last, as [`PICKER`] is for the picker.
#[cfg(any(x86_desktop, target_os = "macos"))]
static TAB: Mutex<Option<EntityId>> = Mutex::new(None);
/// The picker plugins were told is open, until it is gone.
#[cfg(any(x86_desktop, target_os = "macos"))]
static OPEN: Mutex<Option<EntityId>> = Mutex::new(None);
/// How often the open picker is looked for.
#[cfg(any(x86_desktop, target_os = "macos"))]
const LOOK: Duration = Duration::from_millis(500);
/// Where the press was that closed the list, which its own select doesn't take
/// for one to open it.
static CLOSED_AT: Mutex<Option<(f32, f32)>> = Mutex::new(None);
/// Over the picker, which is one of Discord's windows, and odd as their
/// priorities are even.
const LIST_PRIORITY: usize = 0x7FF_FFFF;
const LIST_GAP: f32 = 4.0;

static BUTTONS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

type SearchBarFn =
   unsafe extern "C" fn(*mut RawDiv, usize, usize, usize, usize, usize) -> *mut RawDiv;

static SEARCH_BAR: OnceLock<SearchBarFn> = OnceLock::new();

/// The search bar's buttons sit this far apart and from the bar.
const GAP_REMS: f32 = 0.75;
const ALIGN_CENTER: u8 = 4;
const POSITION_ABSOLUTE: u8 = 1;
/// Wide enough for the longest provider name and the chevron.
const SELECT_REMS: f32 = 10.0;

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let front = hook_front_page(image, ix);
   hook_tab(image, ix);
   let found = match crate::located::get("gif_picker::gif_picker", || gif_picker::gif_picker(ix)) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("gif picker: {err}, plugin GIF picker additions stay off");
         return;
      },
   };
   if let Some(front) = front {
      hook_search(image, ix, found.render, front);
   }
   // Call-site hooks only rewrite x86 calls, and arm64 keeps the bar hook.
   if let Some(site) = found.header_row.filter(|_| crate::X86_CODE) {
      // SAFETY: runs from `prepare` before Discord's threads, and `row` takes
      // `Div::child`'s return slot, parent and child.
      if let Some(orig) = unsafe {
         crate::hook_call::<ChildFn>(image, site, row as *const () as usize, "gif picker row")
      } {
         let _ = ROW_CHILD.set(orig);
         log::info!("gif picker: hooked the header row @ {site:#x}");
      }
      // Where the render adds the row, `search_bar` names the last children
      // copy after the bar's builder (a `Vec` on Windows and Linux
      // 2.0.100825), which the bar detour must not take for a `Div`.
      return;
   }
   hook_bar(image, &found);
}

type TabRowFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;

static TAB_ROW: OnceLock<TabRowFn> = OnceLock::new();

/// Hooks the header row of the GIF tab that newer builds open in the picker's
/// place.
fn hook_tab(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let site = match crate::located::get("gif_picker::gif_tab_row", || gif_picker::gif_tab_row(ix)) {
      Ok(Some(site)) => site,
      Ok(None) => return,
      Err(err) => {
         log::warn!("gif picker: {err}, plugin buttons stay out of Discord's GIF tab");
         return;
      },
   };
   if !crate::X86_CODE {
      log::info!("gif picker: call sites are hooked on x86-64 only, no buttons in the GIF tab");
      return;
   }
   // SAFETY: runs from `prepare` before Discord's threads, and `child` takes
   // the row and the search box and returns the row.
   if let Some(orig) = unsafe {
      crate::hook_call::<TabRowFn>(image, site, tab_row as *const () as usize, "gif tab row")
   } {
      let _ = TAB_ROW.set(orig);
      log::info!("gif picker: hooked the GIF tab's row @ {site:#x}");
   }
}

/// `child(row, search)`, with the plugin buttons after the search box.
unsafe extern "C" fn tab_row(row: *mut c_void, search: *mut c_void) -> *mut c_void {
   let orig = *TAB_ROW
      .get()
      .expect("the detour only runs once TAB_ROW is set");
   // SAFETY: the call's own arguments.
   let row = unsafe { orig(row, search) };
   // This tab's searches are not seen, so a provider change opens it again.
   *lock(&SEARCHED) = None;
   if lock(&BUTTONS).is_empty() {
      return row;
   }
   buttons::push_component(row, "sunbird-gif-tab", 1, &raw const TAB_VTBL)
}

static TAB_VTBL: RcFnVtbl = RcFnVtbl::for_u64(call_tab as *const c_void);

/// `Fn::call(&self, (&mut Window, &mut App)) -> AnyElement` on x86-64.
unsafe extern "C" fn call_tab(
   out: *mut RawAnyElement,
   _data: *const u64,
   window: usize,
   app: usize,
) -> *mut RawAnyElement {
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   let _ = window;
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the live `Window` GPUI lends, on its thread.
   if let Some(tab) = unsafe { redraw::read_current_view(ptr::with_exposed_provenance_mut(window)) }
      && lock(&TAB).replace(tab) != Some(tab)
      && !REOPENING.swap(false, Ordering::Relaxed)
   {
      *lock(&LISTED) = None;
   }
   let row = || {
      let row = h_row(0.0, false)?;
      Some(
         cells()
            .into_iter()
            .fold(row, |row, (cell, _)| push_div(row, cell)),
      )
   };
   if let Some(element) = buttons::component_element(app, row) {
      // SAFETY: `out` is Discord's `AnyElement` return slot.
      unsafe { out.write(element) };
   }
   out
}

type FrontPageFn = unsafe extern "C" fn(*mut u64, usize, usize) -> *mut u64;

static FRONT_PAGE: OnceLock<FrontPageFn> = OnceLock::new();
/// Set when a plugin's select changed what the picker shows, so the next
/// picker skips Discord's session cache of its categories and trending tile
/// and fetches them again.
static REFETCH: AtomicBool = AtomicBool::new(false);

/// Keep the address for search. Once hooked, the entry no longer shows
/// the frame setup the front-page locator checks on arm64.
fn hook_front_page(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Option<usize> {
   let at = match crate::located::get("gif_picker::gif_front_page", || {
      gif_picker::gif_front_page(ix)
   }) {
      Ok(at) => at,
      Err(err) => {
         log::warn!("gif picker: {err}, a provider change shows on the next start");
         return None;
      },
   };
   // SAFETY: runs from `prepare` before Discord's threads, and `front_page`
   // has the read's signature with the return slot first.
   if let Some(orig) = unsafe {
      crate::hook_sret::<FrontPageFn>(
         image,
         at,
         front_page as *const () as usize,
         "gif picker: front page hook failed",
      )
   } {
      let _ = FRONT_PAGE.set(orig);
   }
   Some(at)
}

/// The front page cache read, answering a miss (`u64::MAX` in the slot's
/// first word) once after [`REFETCH`] is set, so Discord fetches and caches
/// it again.
unsafe extern "C" fn front_page(out: *mut u64, client: usize, format: usize) -> *mut u64 {
   if REFETCH.swap(false, Ordering::Relaxed) {
      // SAFETY: `out` is the caller's return slot, whose first word is the
      // `None` niche the read itself writes on a miss.
      unsafe { out.write(u64::MAX) };
      return out;
   }
   let orig = *FRONT_PAGE
      .get()
      .expect("the detour only runs once FRONT_PAGE is set");
   // SAFETY: the call's own arguments.
   unsafe { orig(out, client, format) }
}

type SearchFn = unsafe extern "C" fn(*mut u8, *mut RawString, *mut c_void);
type QueryChangedFn = unsafe extern "C" fn(*mut u8, *mut c_void, *mut c_void);
type SpawnFn = unsafe extern "C" fn(*mut u8, usize, usize, usize, usize, usize) -> *mut u8;
type RenderFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut c_void, *mut c_void) -> *mut u8;

/// Rust's `String` as Discord lays it out.
#[repr(C)]
struct RawString {
   capacity: usize,
   bytes:    *const u8,
   len:      usize,
}

/// What the picker last searched for.
#[derive(Clone)]
enum Searched {
   /// The search field's text, which its change handler reads again.
   Field,
   /// A category's name.
   Text(Box<[u8]>),
}

static SEARCH: OnceLock<SearchFn> = OnceLock::new();
static QUERY_CHANGED: OnceLock<QueryChangedFn> = OnceLock::new();
static SPAWN: OnceLock<SpawnFn> = OnceLock::new();
static RENDER: OnceLock<RenderFn> = OnceLock::new();
/// The open picker and what its results are for, `None` on its front page.
static SEARCHED: Mutex<Option<(usize, Searched)>> = Mutex::new(None);
/// Set when the picker's next draw searches again for [`SEARCHED`].
static SEARCH_AGAIN: AtomicBool = AtomicBool::new(false);

thread_local! {
   /// Whether the change handler running now spawned a search.
   static SPAWNED: Cell<bool> = const { Cell::new(false) };
}

fn hook_search(
   image: &Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
   render: usize,
   front: usize,
) {
   let found = match crate::located::get("gif_picker::gif_search", || {
      gif_picker::gif_search(ix, front)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("gif picker: {err}, a provider change goes back to the picker's front page");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord's threads, and each detour
   // takes its target's arguments, the builder's and the render's with the
   // return slot first.
   unsafe {
      let Some(search) = crate::hook::<SearchFn>(
         image,
         found.search,
         searched as *const () as usize,
         "gif search",
      ) else {
         return;
      };
      let Some(changed) = crate::hook::<QueryChangedFn>(
         image,
         found.query_changed,
         query_changed as *const () as usize,
         "gif search field",
      ) else {
         return;
      };
      let Some(spawn) = crate::hook_sret::<SpawnFn>(
         image,
         found.spawn,
         spawned as *const () as usize,
         "gif picker: search task hook failed",
      ) else {
         return;
      };
      let _ = (
         SEARCH.set(search),
         QUERY_CHANGED.set(changed),
         SPAWN.set(spawn),
      );
      if let Some(orig) = crate::hook_sret::<RenderFn>(
         image,
         render,
         rendered as *const () as usize,
         "gif picker: render hook failed",
      ) {
         let _ = RENDER.set(orig);
      }
   }
}

/// `GifPicker::search`, noting the text a category searches for.
unsafe extern "C" fn searched(picker: *mut u8, query: *mut RawString, cx: *mut c_void) {
   // SAFETY: `query` points to the `String` the caller moves in, read before
   // the search takes it.
   let text = unsafe {
      query.as_ref().and_then(|query| {
         (query.len <= query.capacity && query.len < 4096 && !query.bytes.is_null())
            .then(|| Box::<[u8]>::from(std::slice::from_raw_parts(query.bytes, query.len)))
      })
   };
   *lock(&SEARCHED) = text
      .filter(|text| !text.is_empty())
      .map(|text| (picker as usize, Searched::Text(text)));
   let orig = *SEARCH
      .get()
      .expect("the detour only runs once SEARCH is set");
   // SAFETY: the call's own arguments.
   unsafe { orig(picker, query, cx) };
}

/// The search field's change handler, noting whether it searched or went
/// back to the front page.
unsafe extern "C" fn query_changed(picker: *mut u8, window: *mut c_void, cx: *mut c_void) {
   SPAWNED.set(false);
   let orig = *QUERY_CHANGED
      .get()
      .expect("the detour only runs once QUERY_CHANGED is set");
   // SAFETY: the call's own arguments.
   unsafe { orig(picker, window, cx) };
   *lock(&SEARCHED) = SPAWNED.get().then_some((picker as usize, Searched::Field));
}

unsafe extern "C" fn spawned(
   out: *mut u8,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
) -> *mut u8 {
   SPAWNED.set(true);
   let orig = *SPAWN.get().expect("the detour only runs once SPAWN is set");
   // SAFETY: forwards every register argument the builder may take.
   unsafe { orig(out, a1, a2, a3, a4, a5) }
}

/// The picker's render, first searching again when a provider change asked
/// for it.
unsafe extern "C" fn rendered(
   out: *mut u8,
   picker: *mut u8,
   window: *mut c_void,
   cx: *mut c_void,
) -> *mut u8 {
   let known = PICKER.swap(picker as usize, Ordering::Relaxed) == picker as usize;
   if !known && !REOPENING.swap(false, Ordering::Relaxed) {
      *lock(&LISTED) = None;
   }
   if lock(&LISTED).is_some() && !cx.is_null() {
      // SAFETY: the render's `Context`, whose first word is its `&mut App`.
      let app = unsafe { cx.cast::<*mut c_void>().read() };
      crate::modal::register_dismiss("sunbird-gif-select", window, app);
   }
   #[cfg(any(x86_desktop, target_os = "macos"))]
   if !cx.is_null() && tells_open() && crate::composer::surface::picker_heard() {
      // SAFETY: the render's `Context`, its `&mut App` and then the picker's
      // `WeakEntity`, which opens with its entity id.
      opened(unsafe { cx.byte_add(size_of::<usize>()).cast::<EntityId>().read() });
   }
   if SEARCH_AGAIN.swap(false, Ordering::Relaxed) {
      let again = lock(&SEARCHED)
         .as_ref()
         .filter(|(at, _)| *at == picker as usize)
         .map(|(_, searched)| searched.clone());
      match again {
         Some(Searched::Field) => {
            if let Some(&orig) = QUERY_CHANGED.get() {
               // SAFETY: the render's own picker, window and `Context`, which
               // the handler takes as its subscription does.
               unsafe { orig(picker, window, cx) };
            }
         },
         Some(Searched::Text(text)) => {
            if let Some(&orig) = SEARCH.get() {
               // ponytail: leaks the text once per provider change, since the
               // task reads it after this returns and a capacity of 0 never
               // frees it.
               let text = Box::leak(text);
               let mut query = RawString {
                  capacity: 0,
                  bytes:    text.as_ptr(),
                  len:      text.len(),
               };
               // SAFETY: the render's own `&mut GifPicker` and `Context`, and
               // a `String` that borrows leaked bytes, which dropping it
               // never frees.
               unsafe { orig(picker, &raw mut query, cx) };
            }
         },
         None => {},
      }
   }
   let orig = *RENDER
      .get()
      .expect("the detour only runs once RENDER is set");
   // SAFETY: the call's own arguments.
   unsafe { orig(out, picker, window, cx) }
}

/// Whether plugins can be told when the picker opens and closes.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn tells_open() -> bool {
   RENDER.get().is_some() && redraw::available()
}

/// Whether plugins can be told when the picker opens and closes.
#[cfg(not(any(x86_desktop, target_os = "macos")))]
pub const fn tells_open() -> bool {
   false
}

/// Tells plugins the picker `drawn` opened, and that it closed once GPUI has
/// let go of it, as a closed one just stops being drawn.
#[cfg(any(x86_desktop, target_os = "macos"))]
fn opened(drawn: EntityId) {
   if lock(&OPEN).replace(drawn).is_some() {
      return;
   }
   crate::composer::surface::picker_shown(true);
   let watched = std::thread::Builder::new()
      .name("sunbird-gif-picker".to_owned())
      .spawn(|| {
         loop {
            std::thread::sleep(LOOK);
            let (tx, rx) = std::sync::mpsc::channel();
            let asked = redraw::with_app(Box::new(move |app| {
               let live = (*lock(&OPEN)).is_some_and(|id| {
                  // SAFETY: the task runs with the live App on the UI thread.
                  unsafe { redraw::is_entity_live(app, &raw const id) }
               });
               if !live {
                  *lock(&OPEN) = None;
               }
               let _ = tx.send(live);
            }));
            // Dropped unrun, the task takes its sender with it.
            if asked && rx.recv().unwrap_or(false) {
               continue;
            }
            *lock(&OPEN) = None;
            break;
         }
         crate::composer::surface::picker_shown(false);
      });
   if watched.is_err() {
      *lock(&OPEN) = None;
      crate::composer::surface::picker_shown(false);
   }
}

/// What a provider change does to the open picker: searches again for what
/// it shows, or closes and opens it again to load its front page.
fn refresh() {
   // Also makes the front page the picker goes back to load again.
   REFETCH.store(true, Ordering::Relaxed);
   if RENDER.get().is_some() && lock(&SEARCHED).is_some() {
      SEARCH_AGAIN.store(true, Ordering::Relaxed);
   } else {
      reopen();
   }
}

/// Whether the next picker is one [`refresh`] opens again.
pub fn reopening() -> bool {
   REOPENING.load(Ordering::Relaxed)
}

/// Closes and opens the picker through Discord's own Ctrl+G.
#[cfg(any(x86_desktop, target_os = "macos"))]
fn reopen() {
   REOPENING.store(true, Ordering::Relaxed);
   crate::gpui_shortcuts::press_after_input(&[b"g", b"g"]);
}

/// Linux arm64 has no key dispatch to press Ctrl+G with, so the next picker
/// shows the change.
#[cfg(not(any(x86_desktop, target_os = "macos")))]
const fn reopen() {}

type ChildFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *mut RawDiv) -> *mut RawDiv;

static ROW_CHILD: OnceLock<ChildFn> = OnceLock::new();

/// `Div::child(out, header, row)`, with the buttons floated over the end of
/// `row` first. 2.0.101321's row is a block div around the bar, which would
/// stack children pushed after it under the input.
unsafe extern "C" fn row(out: *mut RawDiv, header: *mut RawDiv, child: *mut RawDiv) -> *mut RawDiv {
   let orig = *ROW_CHILD
      .get()
      .expect("the detour only runs once ROW_CHILD is set");
   if !child.is_null() {
      let _ = panic::catch_unwind(AssertUnwindSafe(|| join(child)));
   }
   // SAFETY: the call's own arguments.
   unsafe { orig(out, header, child) }
}

fn hook_bar(image: &Image<'static>, found: &GifPicker) {
   // SAFETY: runs from `prepare` before Discord's threads, and `bar` has the
   // builder's signature with the return slot first.
   if let Some(orig) = unsafe {
      crate::hook_sret::<SearchBarFn>(
         image,
         found.search_bar,
         bar as *const () as usize,
         "gif picker: search bar hook failed",
      )
   } {
      let _ = SEARCH_BAR.set(orig);
      log::info!(
         "gif picker: hooked the search bar @ {:#x}",
         found.search_bar
      );
   }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn buttons_ready() -> bool {
   SEARCH_BAR.get().is_some() || ROW_CHILD.get().is_some() || TAB_ROW.get().is_some()
}

/// Whether a multi-select can open its list over the picker.
pub fn takes_several() -> bool {
   buttons_ready() && crate::deferred::ready()
}

/// Closes the open multi-select's list. False when none was open.
pub fn close_list() -> bool {
   let open = lock(&LISTED).take().is_some();
   if open {
      accessories::invalidate_discord_windows();
   }
   open
}

/// Adds or replaces the button with `button.id` and redraws.
pub fn set_button(button: Button, menu: Vec<MenuEntry>, several: bool) {
   let mut changed = false;
   let mut buttons = lock(&BUTTONS);
   match buttons
      .iter_mut()
      .find(|known| known.button.id == button.id)
   {
      Some(known) => {
         if !known.menu.iter().map(|row| row.on).eq(menu.iter().map(|row| row.on)) {
            REFETCH.store(true, Ordering::Relaxed);
            changed = several && *lock(&LISTED) == Some(button.id);
         }
         known.button = button;
         known.menu = menu;
         known.several = several;
      },
      None => {
         buttons.push(Entry {
            button,
            menu,
            several,
         });
      },
   }
   drop(buttons);
   // The plugin took a pick from the open list.
   if changed {
      refresh();
   }
   accessories::invalidate_discord_windows();
}

/// Whether the plain button `id` sits in the picker. Rows with a menu are
/// Discord's select, which keeps the picker open.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn holds(id: u64) -> bool {
   lock(&BUTTONS)
      .iter()
      .any(|entry| entry.button.id == id && entry.menu.is_empty())
}

/// Takes down whatever `id` names, if it is ours.
pub fn remove(id: u64) {
   let mut buttons = lock(&BUTTONS);
   let before = buttons.len();
   buttons.retain(|entry| entry.button.id != id);
   let gone = buttons.len() != before;
   drop(buttons);
   if gone {
      lock(&LISTED).take_if(|open| *open == id);
      accessories::invalidate_discord_windows();
   }
}

unsafe extern "C" fn bar(
   out: *mut RawDiv,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
) -> *mut RawDiv {
   let orig = *SEARCH_BAR
      .get()
      .expect("the detour only runs once SEARCH_BAR is set");
   // SAFETY: forwards every register argument the builder may take.
   let out = unsafe { orig(out, a1, a2, a3, a4, a5) };
   if !out.is_null() {
      let _ = panic::catch_unwind(AssertUnwindSafe(|| join(out)));
   }
   out
}

/// Floats the plugin buttons over the bar's right end and pads the bar so its
/// input stops short of them. The render adds the input to the bar after its
/// builder returns, so a button pushed here as a child would come before it.
fn join(slot: *mut RawDiv) {
   let cells = cells();
   if cells.is_empty() {
      return;
   }
   let width = cells.iter().map(|&(_, rems)| rems).sum::<f32>() + GAP_REMS;
   let Some(mut over) = h_row(0.0, false) else {
      return;
   };
   style_div(&mut over, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[0], s.at.inset[1], s.at.inset[2]], gpui_px(0.0));
      s.length(s.at.padding[1], gpui_rems(GAP_REMS));
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   let over = cells
      .into_iter()
      .fold(over, |row, (cell, _)| push_div(row, cell));
   with_div(slot, |mut bar| {
      style_div(&mut bar, |s| s.length(s.at.padding[1], gpui_rems(width)));
      push_div(bar, over)
   });
}

/// Replaces the div in `slot` with what `edit` makes of it.
fn with_div(slot: *mut RawDiv, edit: impl FnOnce(RawDiv) -> RawDiv) {
   // The slot holds only Discord's own `Div`, smaller than `RawDiv` (0x88 of
   // 0x100 bytes on 2498): moving a whole `RawDiv` overwrites the caller's
   // locals past it.
   let Some(size) = gpui::layout().map(|layout| layout.div.size) else {
      return;
   };
   let mut div = RawDiv::zeroed();
   // SAFETY: `slot` holds a `size`-byte div, which `size` fits in `RawDiv`
   // (checked by `sigs`), moved out here and the edited one moved back.
   unsafe { ptr::copy_nonoverlapping(slot.cast::<u8>(), div.as_mut_ptr(), size) };
   let div = edit(div);
   // SAFETY: as above, writing only the slot's own `size` bytes.
   unsafe { ptr::copy_nonoverlapping(div.as_ptr(), slot.cast::<u8>(), size) };
}

/// Each plugin button in a cell spaced from what it follows, with the cell's
/// width in rems: Discord's own select over its rows, or a button like the
/// chat bar's.
fn cells() -> Vec<(RawDiv, f32)> {
   let buttons = lock(&BUTTONS);
   let listed = *lock(&LISTED);
   let built: Vec<(RawDiv, f32)> = buttons
      .iter()
      .filter_map(|entry| {
         let mut element = if entry.menu.is_empty() {
            buttons::element(&entry.button)
         } else if entry.several && takes_several() {
            multi_select(entry, listed == Some(entry.button.id))
         } else {
            let labels: Vec<&str> = entry.menu.iter().map(|row| row.label.as_str()).collect();
            let chosen = entry.menu.iter().position(|row| row.on);
            let id = format!("sunbird-gif-{}", entry.button.id);
            gpui::native_select(&id, &labels, chosen, &raw const SELECT_VTBL, entry.button.id)
         }?;
         let mut cell = raw_div()?;
         let select = !entry.menu.is_empty();
         style_div(&mut cell, |s| {
            s.length(s.at.padding[3], gpui_rems(GAP_REMS));
            s.float(s.at.flex_shrink, 0.0);
            if select {
               s.length(s.at.size[0], gpui_rems(SELECT_REMS + GAP_REMS));
            }
         });
         let rems = GAP_REMS + if select { SELECT_REMS } else { buttons::ICON_REMS };
         push_any(&mut cell, &mut element).then_some((cell, rems))
      })
      .collect();
   drop(buttons);
   if !built.is_empty() {
      crate::health::slot_drawn(phoenix_runtime::MountSlot::GifPicker);
   }
   built
}

/// A select like the ones of a plugin's settings, with its list over the
/// picker while `open`.
fn multi_select(entry: &Entry, open: bool) -> Option<RawAnyElement> {
   let options: Vec<(&str, bool)> = entry
      .menu
      .iter()
      .map(|row| (row.label.as_str(), row.on))
      .collect();
   let press = |mut div: RawDiv, option: Option<usize>| {
      gpui::pointing(&mut div);
      match option {
         None => {
            let id = ptr::without_provenance_mut(usize::try_from(entry.button.id).unwrap_or(0));
            crate::modal::listen_mouse_down(&mut div, id, &LIST_VTBL);
         },
         Some(at) => {
            crate::modal::listen_mouse_down(
               &mut div,
               ptr::without_provenance_mut(at + 1),
               &OPTION_VTBL,
            );
         },
      }
      div
   };
   let (mut select, list) = gpui::dropdown(&entry.button.label, open, &options, true, press)?;
   style_div(&mut select, |s| s.length(s.at.size[0], gpui::W_FULL));
   let mut cell = push_div(raw_div()?, select);
   if let Some(mut list) = list {
      style_div(&mut list, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui::W_FULL);
         s.length(s.at.inset[3], gpui_px(0.0));
         s.length(s.at.margin[0], gpui_px(LIST_GAP));
         s.length(s.at.size[0], gpui::W_FULL);
      });
      crate::modal::swallow_presses(&mut list);
      crate::modal::listen_mouse_down(&mut list, ptr::dangling_mut::<u8>(), &OUTSIDE_VTBL);
      let mut list = crate::deferred::overlay(gpui::div_any(list)?, Some(LIST_PRIORITY));
      push_any(&mut cell, &mut list);
   }
   gpui::div_any(cell)
}

static LIST_VTBL: RcFnVtbl = RcFnVtbl::zst(list_press as *const c_void);
static OPTION_VTBL: RcFnVtbl = RcFnVtbl::zst(option_press as *const c_void);
static OUTSIDE_VTBL: RcFnVtbl = RcFnVtbl::zst(outside_press as *const c_void);

/// Opens the list of the multi-select whose button `data` is.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn list_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      let closed = lock(&CLOSED_AT).take();
      let closed_it =
         closed.is_some() && closed == crate::double_click::press_position(event.cast());
      if !closed_it && let Ok(id) = u64::try_from(data.addr()) {
         *lock(&LISTED) = Some(id);
         accessories::invalidate_discord_windows();
      }
   });
}

/// Closes the list on a press beside it.
///
/// # Safety
/// As [`list_press`].
unsafe fn outside_press(
   _data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_CAPTURE
         && !crate::modal::hovered(hitbox, window)
         && close_list()
      {
         *lock(&CLOSED_AT) = crate::double_click::press_position(event.cast());
      }
   });
}

/// Turns the open list's row `data`, counted from one, on or off. The plugin
/// answers with the rows as they are then.
///
/// # Safety
/// As [`list_press`].
unsafe fn option_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      let Some(id) = *lock(&LISTED) else {
         return;
      };
      let row = lock(&BUTTONS)
         .iter()
         .find(|entry| entry.button.id == id)
         .and_then(|entry| entry.menu.get(data.addr().checked_sub(1)?))
         .map(|row| (row.tag, !row.on));
      if let Some((tag, on)) = row {
         tell(id, tag, on);
      }
   });
}

/// Tells the plugin about a pick, off Discord's UI thread.
fn tell(id: u64, tag: u32, on: bool) {
   let _ = std::thread::Builder::new()
      .name("sunbird-gif-menu".into())
      .spawn(move || phoenix_runtime::wasm::imports::menu_toggled(id, tag, on));
}

static SELECT_VTBL: RcFnVtbl = RcFnVtbl::for_u64(select_changed as *const c_void);

/// A native `Select`'s `on_change(&self, &value, window, app)`, its value the
/// picked row's index and its action id the button's.
unsafe fn select_changed(
   self_ptr: *const u64,
   value: *const gpui::SharedString,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if self_ptr.is_null() || value.is_null() {
      return;
   }
   let _ = panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to `RcInner.action_id`, and `value` is the
      // `SharedString` Discord lends for this call.
      let (id, value) = unsafe { (*self_ptr, gpui::shared_str(value)) };
      let Some(row) = value.and_then(|at| at.parse::<usize>().ok()) else {
         return;
      };
      let mut buttons = lock(&BUTTONS);
      let Some(entry) = buttons.iter_mut().find(|entry| entry.button.id == id) else {
         return;
      };
      let Some(tag) = entry.menu.get(row).map(|picked| picked.tag) else {
         return;
      };
      // Drawn at once, before the plugin answers with its own update.
      for (at, option) in entry.menu.iter_mut().enumerate() {
         option.on = at == row;
      }
      drop(buttons);
      refresh();
      tell(id, tag, true);
      accessories::invalidate_discord_windows();
   });
}
