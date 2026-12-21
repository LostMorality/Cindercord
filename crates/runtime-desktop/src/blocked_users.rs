//! The "Blocked accounts" list in Settings with a search box, and a profile
//! button on each blocked or ignored row, for the `blocked-user-tools` tweak
//! ([`phoenix_sigs::locate::blocked_users`]), as Equicord's
//! `BetterBlockedUsers` does.
//!
//! A hook on the section builder draws the box under the blocked section's
//! header. A hook on the collector the section hands its user ids to swaps
//! those ids for the ones the search matches, and puts the profile button in
//! front of each row's own Unblock or Unignore button. A search matching no
//! one leaves Discord's own list, as the original does.
//!
//! Where the page is built of leyline nodes, the box and the buttons are
//! components, which draw once the page is built, so the box keeps its text
//! for the next build ([`TEXT`]).
//!
//! The names searched come from the relationships and users Discord keeps in
//! its local store, read off the UI thread into a cache.

use std::{
   cell::{
      Cell as Slot,
      RefCell,
   },
   collections::HashMap,
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr,
   sync::{
      Arc,
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::store::Cell;
use phoenix_sigs::locate::blocked_users::{
   self,
   CHILD,
   Children,
   LAST_INDEX,
};

use crate::{
   component::{
      self,
      Components,
   },
   gpui::{
      self,
      BtnSize,
      BtnVariant,
      RawAnyElement,
      RcFnVtbl,
   },
};

/// The section builder, `fn(out, page, is_blocked, ids, len, window, cx)`.
type SectionFn =
   unsafe extern "C" fn(*mut RawAnyElement, usize, u8, *const u64, usize, usize, usize) -> usize;
/// The section builder where the page is built of nodes, `fn(page,
/// is_blocked, ids, len, f32, u8, ptr) -> node`.
type NodeSectionFn =
   unsafe extern "C" fn(usize, u8, *const u64, usize, f32, u8, usize) -> usize;
/// `fn(&mut node) -> &mut contents`.
type ContentsFn = unsafe extern "C" fn(*mut usize) -> *mut u8;
/// The rows' collector, `fn(out, closure)`.
type RowsFn = unsafe extern "C" fn(*mut usize, *const usize) -> usize;

/// The words of the collector's closure.
const CLOSURE: usize = 8;
/// The least time between two reads of the store.
const REREAD: Duration = Duration::from_secs(10);
/// The search box's id among the runtime's own text boxes, and the one of
/// the box around it.
pub const FIELD: &str = "cindercord-blocked-search";
const PLACEHOLDER: &str = "Search users...";
/// The search box's width.
const FIELD_WIDTH: f32 = 200.0;
/// The gap between a row's two buttons.
const GAP: f32 = 8.0;
/// Every blocked user with a stored name.
const QUERY: &str = "select json_extract(cast(r.v as text), '$.user_id'), \
                     json_extract(cast(u.v as text), '$.username'), json_extract(cast(u.v as \
                     text), '$.global_name') from relationships r join users u on u.k = r.k where \
                     json_extract(cast(r.v as text), '$.type') = 2";

static SECTION: OnceLock<SectionFn> = OnceLock::new();
static NODE_SECTION: OnceLock<NodeSectionFn> = OnceLock::new();
static ROWS: OnceLock<RowsFn> = OnceLock::new();
static NODES: OnceLock<Nodes> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
static PROFILE_VTBL: RcFnVtbl = RcFnVtbl::for_u64(profile_press as *const c_void);
static SEARCH_VTBL: RcFnVtbl = component::vtable(draw_search);
static BUTTON_VTBL: RcFnVtbl = component::vtable(draw_profile_button);
/// The search box's text, for the page's next build.
static TEXT: Mutex<String> = Mutex::new(String::new());
static NAMES: Mutex<Names> = Mutex::new(Names {
   by_user: None,
   read_at: None,
   reading: false,
});

thread_local! {
   /// The ids the blocked section being built is to show, while a search
   /// matches someone.
   static MATCHES: RefCell<Option<Vec<u64>>> = const { RefCell::new(None) };
   /// Whether a section is being built, so its rows are the page's own.
   static BUILDING: Slot<bool> = const { Slot::new(false) };
}

/// Each blocked user's names in lower case, by user id.
struct Names {
   by_user: Option<HashMap<u64, Vec<String>>>,
   read_at: Option<Instant>,
   reading: bool,
}

/// This build's calls for changing the page's nodes.
struct Nodes {
   components: Components,
   contents:   ContentsFn,
   children:   Children,
}

impl Nodes {
   fn locate(ix: &crate::located::LazyIndex<'_>) -> Result<Self, String> {
      let components = Components::locate(ix)?;
      let children = crate::located::get("blocked_users::children", || {
         let poster = crate::located::FAVORITE_MEDIA
            .get(ix)?
            .poster
            .ok_or("no component node on this build")?;
         blocked_users::children(ix, poster.push)
      })?;
      Ok(Self {
         components,
         // SAFETY: the locator found this call taking a node's handle where a
         // child is added to it, returning the contents.
         contents: unsafe { std::mem::transmute::<usize, ContentsFn>(children.contents) },
         children,
      })
   }

   /// `node` with a component keyed `key` as its child at `at(count)`, where
   /// `count` is how many it had.
   ///
   /// # Safety
   ///
   /// As for [`Components::push`].
   unsafe fn insert(
      &self,
      node: usize,
      key: &str,
      payload: u64,
      vtbl: &'static RcFnVtbl,
      at: impl FnOnce(usize) -> usize,
   ) -> usize {
      // SAFETY: the caller's.
      let mut node = unsafe { self.components.push(node, key, payload, vtbl) };
      // SAFETY: the live node, whose contents hold its children as the
      // locator read them: the list's own once there are two, else the one.
      let children = unsafe {
         let contents = (self.contents)(&raw mut node);
         let data = contents.add(self.children.data);
         let capacity = contents.add(self.children.capacity).cast::<usize>().read_unaligned();
         if capacity < 2 {
            return node;
         }
         let [list, len] = data.cast::<[usize; 2]>().read_unaligned();
         if list == 0 || len < 2 || len > capacity {
            return node;
         }
         std::slice::from_raw_parts_mut(
            ptr::with_exposed_provenance_mut::<[u64; CHILD / size_of::<u64>()]>(list),
            len,
         )
      };
      let at = at(children.len() - 1);
      if let Some(after) = children.get_mut(at..) {
         after.rotate_right(1);
      }
      node
   }
}

/// Finds this build's blocked accounts and hooks them, from
/// [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("blocked_users::blocked_users", || {
      blocked_users::blocked_users(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("blocked users: {err}");
         return;
      },
   };
   if found.nodes {
      match Nodes::locate(ix) {
         Ok(nodes) => {
            let _ = NODES.set(nodes);
         },
         Err(err) => {
            log::warn!("blocked users: {err}");
            return;
         },
      }
   }
   let detour: RowsFn = rows_detour;
   // SAFETY: `found.rows` takes two register arguments, both forwarded.
   match unsafe { image.hook_entry(found.rows, detour as usize) } {
      Ok(orig) => {
         // SAFETY: `orig` runs the collector's displaced prologue, stored
         // before the collector can reach the detour.
         let _ = ROWS.set(unsafe { std::mem::transmute::<usize, RowsFn>(orig) });
      },
      Err(err) => {
         log::warn!("blocked users: rows hook failed: {err}");
         return;
      },
   }
   let detour = if found.nodes {
      node_section_detour as NodeSectionFn as usize
   } else {
      section_detour as SectionFn as usize
   };
   // SAFETY: `found.section` takes the detour's seven arguments, all
   // forwarded.
   match unsafe { image.hook_entry(found.section, detour) } {
      Ok(orig) => {
         // SAFETY: as above, for the section builder of the page's kind.
         unsafe {
            if found.nodes {
               let _ = NODE_SECTION.set(std::mem::transmute::<usize, NodeSectionFn>(orig));
            } else {
               let _ = SECTION.set(std::mem::transmute::<usize, SectionFn>(orig));
            }
         }
         READY.store(true, Ordering::Release);
         log::info!("blocked users: hooked the section @ {:#x}", found.section);
      },
      Err(err) => log::warn!("blocked users: section hook failed: {err}"),
   }
}

/// Whether the blocked accounts can be changed on this build.
pub fn ready() -> bool {
   READY.load(Ordering::Acquire)
}

/// Adds the search box and profile buttons while `on`.
pub fn enable(on: bool) {
   let was = ON.swap(on, Ordering::AcqRel);
   if on && !was {
      read_soon();
   }
   if on != was {
      // Puts the hook in or out that squares the box.
      crate::mana_theme::request_apply();
   }
   crate::hidden_runs::enable(on);
}

/// Whether the search box may be on screen, its corners to be drawn square.
pub fn held() -> bool {
   ON.load(Ordering::Acquire) && ready()
}

unsafe extern "C" fn section_detour(
   out: *mut RawAnyElement,
   page: usize,
   is_blocked: u8,
   ids: *const u64,
   len: usize,
   window: usize,
   cx: usize,
) -> usize {
   let Some(&orig) = SECTION.get() else {
      return 0;
   };
   if !ON.load(Ordering::Acquire) {
      // SAFETY: the builder, with its own arguments.
      return unsafe { orig(out, page, is_blocked, ids, len, window, cx) };
   }
   let field = (is_blocked != 0 && len > 0)
      .then(|| {
         panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the page's live ids, window and context.
            unsafe { search(ids, len, window, cx) }
         }))
         .ok()
         .flatten()
      })
      .flatten();
   BUILDING.set(true);
   // SAFETY: the builder, with its own arguments.
   let ret = unsafe { orig(out, page, is_blocked, ids, len, window, cx) };
   BUILDING.set(false);
   MATCHES.take();
   if let Some(field) = field {
      let _ = panic::catch_unwind(AssertUnwindSafe(|| {
         // SAFETY: the builder wrote the section's element to `out`.
         if let Some(root) = unsafe { crate::views::root_div(out) } {
            // SAFETY: `root` is the live `Div` behind that element.
            unsafe { crate::views::insert(root, 1, field) };
         }
      }));
   }
   ret
}

unsafe extern "C" fn node_section_detour(
   page: usize,
   is_blocked: u8,
   ids: *const u64,
   len: usize,
   size: f32,
   flag: u8,
   context: usize,
) -> usize {
   let Some(&orig) = NODE_SECTION.get() else {
      return 0;
   };
   let nodes = NODES.get().filter(|_| ON.load(Ordering::Acquire));
   let Some(nodes) = nodes else {
      // SAFETY: the builder, with its own arguments.
      return unsafe { orig(page, is_blocked, ids, len, size, flag, context) };
   };
   let searched = is_blocked != 0 && len > 0;
   if searched {
      let _ = panic::catch_unwind(|| {
         read_soon();
         let text = TEXT.lock().unwrap_or_else(PoisonError::into_inner);
         // SAFETY: the page's `len` live ids.
         keep_matches(unsafe { std::slice::from_raw_parts(ids, len) }, &text);
      });
   }
   BUILDING.set(true);
   // SAFETY: the builder, with its own arguments.
   let node = unsafe { orig(page, is_blocked, ids, len, size, flag, context) };
   BUILDING.set(false);
   MATCHES.take();
   if !searched || node == 0 {
      return node;
   }
   // SAFETY: the section's node, not yet handed to the page. The box goes
   // under its header, the first child.
   unsafe { nodes.insert(node, FIELD, 0, &SEARCH_VTBL, |count| count.min(1)) }
}

unsafe extern "C" fn rows_detour(out: *mut usize, closure: *const usize) -> usize {
   let Some(&orig) = ROWS.get() else {
      return 0;
   };
   if !BUILDING.get() || !ON.load(Ordering::Acquire) {
      // SAFETY: the collector, with its own arguments.
      return unsafe { orig(out, closure) };
   }
   // SAFETY: the section's live closure of `CLOSURE` words, copied since the
   // collector only reads it.
   let mut words = unsafe { closure.cast::<[usize; CLOSURE]>().read() };
   let shown = words[1].saturating_sub(words[0]) / size_of::<u64>();
   let mut ids = MATCHES.take().unwrap_or_default();
   ids.truncate(shown);
   if ids.is_empty() {
      // SAFETY: the closure's own iterator over `shown` ids, when it has any.
      ids = if shown == 0 {
         Vec::new()
      } else {
         unsafe {
            std::slice::from_raw_parts(ptr::with_exposed_provenance::<u64>(words[0]), shown)
         }
         .to_vec()
      };
   }
   let last = ids.len().wrapping_sub(1);
   let range = ids.as_ptr_range();
   words[0] = range.start.expose_provenance();
   words[1] = range.end.expose_provenance();
   words[LAST_INDEX / size_of::<usize>()] = (&raw const last).expose_provenance();
   // SAFETY: the collector, over ids and a last index that outlive the call.
   let ret = unsafe { orig(out, words.as_ptr()) };
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      // SAFETY: the collector wrote a `Vec` (cap, ptr, len) to `out`, one row
      // for each id.
      let [_, rows, len] = unsafe { out.cast::<[usize; 3]>().read() };
      if rows == 0 || len != ids.len() || len == 0 {
         return;
      }
      if let Some(nodes) = NODES.get() {
         // SAFETY: on this page the rows are nodes.
         let rows = unsafe {
            std::slice::from_raw_parts_mut(ptr::with_exposed_provenance_mut::<usize>(rows), len)
         };
         for (row, &user) in rows.iter_mut().zip(&ids) {
            let key = format!("cindercord-profile-{user}");
            // SAFETY: `row` is the live node built for `user`, its own button
            // last.
            *row = unsafe {
               nodes.insert(*row, &key, user, &BUTTON_VTBL, |count| count.saturating_sub(1))
            };
         }
         return;
      }
      // SAFETY: elsewhere they are elements.
      let rows = unsafe {
         std::slice::from_raw_parts_mut(
            ptr::with_exposed_provenance_mut::<RawAnyElement>(rows),
            len,
         )
      };
      for (row, &user) in rows.iter_mut().zip(&ids) {
         // SAFETY: `row` is the live element built for `user`.
         unsafe { add_profile_button(row, user) };
      }
   }));
   ret
}

/// Draws the search box and keeps whoever it matches for the rows built
/// next.
///
/// # Safety
///
/// `ids` points at `len` user ids, `window` is the render's window and `cx`
/// its `Context`, whose first word is the app.
unsafe fn search(ids: *const u64, len: usize, window: usize, cx: usize) -> Option<RawAnyElement> {
   read_soon();
   // SAFETY: the caller's live `Context`.
   let app = unsafe { ptr::with_exposed_provenance::<usize>(cx).read() };
   // SAFETY: the render's live window and app.
   let (field, text) = unsafe { search_box(window, app) }?;
   // SAFETY: the caller's ids.
   keep_matches(unsafe { std::slice::from_raw_parts(ids, len) }, &text);
   Some(field)
}

/// Keeps whoever of `ids` `text` matches for the rows built next.
fn keep_matches(ids: &[u64], text: &str) {
   let names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
   let found = matching(ids, names.by_user.as_ref(), text);
   drop(names);
   MATCHES.set((!found.is_empty()).then_some(found));
}

/// The search box and the text in it.
///
/// # Safety
///
/// `window` and `app` are the ones being drawn.
unsafe fn search_box(window: usize, app: usize) -> Option<(RawAnyElement, String)> {
   // SAFETY: the caller's.
   let (mut field, text) = unsafe {
      crate::modal::own_field(
         ptr::with_exposed_provenance_mut(window),
         ptr::with_exposed_provenance_mut(app),
         FIELD,
         PLACEHOLDER,
         &(Arc::new(|text: String| {
            keep_text(&text);
            crate::modal::force_redraw();
         }) as Arc<dyn Fn(String) + Send + Sync>),
      )
   }?;
   let mut wrap = gpui::raw_div()?;
   gpui::style_div(&mut wrap, |s| {
      s.length(s.at.size[0], gpui::gpui_px(FIELD_WIDTH));
   });
   // Its corners stay round where no `Div` can be named.
   crate::modal::set_div_id(&mut wrap, FIELD);
   gpui::push_any(&mut wrap, &mut field).then_some(())?;
   Some((gpui::div_any(wrap)?, text))
}

/// Keeps the box's `text` for the page's next build, and whether it changed.
fn keep_text(text: &str) -> bool {
   let mut kept = TEXT.lock().unwrap_or_else(PoisonError::into_inner);
   if *kept == text {
      return false;
   }
   text.clone_into(&mut kept);
   drop(kept);
   true
}

/// The search box's component.
unsafe extern "C" fn draw_search(
   out: *mut RawAnyElement,
   _: *const u64,
   window: usize,
   app: usize,
) -> *mut RawAnyElement {
   let field = panic::catch_unwind(|| {
      // SAFETY: the window and app GPUI draws the component with.
      let (field, text) = unsafe { search_box(window, app) }?;
      if keep_text(&text) {
         crate::modal::force_redraw();
      }
      Some(field)
   });
   // SAFETY: `out` is the component's own return slot.
   unsafe { finish(out, field.ok().flatten()) }
}

/// A row's profile button's component, with the row's user id.
unsafe extern "C" fn draw_profile_button(
   out: *mut RawAnyElement,
   user: *const u64,
   _window: usize,
   _app: usize,
) -> *mut RawAnyElement {
   let button = panic::catch_unwind(|| {
      // SAFETY: the component's payload, the id `rows_detour` gave it.
      let button = profile_button(unsafe { user.read() })?;
      let mut wrap = gpui::raw_div()?;
      gpui::style_div(&mut wrap, |s| {
         s.length(s.at.margin[1], gpui::gpui_px(GAP));
      });
      gpui::div_any(gpui::push_raw_button(wrap, button))
   });
   // SAFETY: `out` is the component's own return slot.
   unsafe { finish(out, button.ok().flatten()) }
}

/// Writes `element` to `out`, or an empty one, as Discord needs one back.
///
/// # Safety
///
/// `out` is a component's return slot.
unsafe fn finish(out: *mut RawAnyElement, element: Option<RawAnyElement>) -> *mut RawAnyElement {
   if let Some(element) = element.or_else(|| gpui::div_any(gpui::raw_div()?)) {
      // SAFETY: the caller's.
      unsafe { out.write(element) };
   }
   out
}

/// The users of `ids` whose id is `text` or whose names hold it, none for an
/// empty search.
fn matching(ids: &[u64], names: Option<&HashMap<u64, Vec<String>>>, text: &str) -> Vec<u64> {
   let text = text.trim().to_lowercase();
   if text.is_empty() {
      return Vec::new();
   }
   ids.iter()
      .copied()
      .filter(|id| {
         id.to_string() == text
            || names
               .and_then(|names| names.get(id))
               .is_some_and(|names| names.iter().any(|name| name.contains(&text)))
      })
      .collect()
}

/// Puts the profile button in front of `row`'s own button, its last child.
///
/// # Safety
///
/// `row` is a live row element no one else touches during the call.
unsafe fn add_profile_button(row: &mut RawAnyElement, user: u64) {
   // SAFETY: the caller's element.
   let Some(root) = (unsafe { crate::views::root_div(row) }) else {
      return;
   };
   let (Some(button), Some(pair)) = (profile_button(user), gpui::h_row(GAP, false)) else {
      return;
   };
   let mut pair = gpui::push_raw_button(pair, button);
   // SAFETY: `root` is the live `Div` behind the row, whose last child moves
   // into `pair`, which takes its place.
   unsafe {
      crate::views::replace_last(root, |mut native| {
         if gpui::push_any(&mut pair, &mut native) {
            gpui::div_any(pair).ok_or(None)
         } else {
            Err(Some(native))
         }
      });
   }
}

fn profile_button(user: u64) -> Option<gpui::RawButton> {
   gpui::build_raw_button(
      &format!("cindercord-profile-{user}"),
      "Show User Profile",
      BtnVariant::Secondary,
      BtnSize::Medium,
      &raw const PROFILE_VTBL,
      user,
   )
}

/// The profile button's press, with the user id it was built with.
unsafe extern "C" fn profile_press(
   user: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   // SAFETY: GPUI hands over the closure's data, the `u64` it was built with.
   crate::open_profile(unsafe { user.read() });
}

/// Reads the blocked users' names from the store on a worker thread, unless a
/// read ran in the last [`REREAD`] or is running.
fn read_soon() {
   {
      let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
      if names.reading || names.read_at.is_some_and(|at| at.elapsed() < REREAD) {
         return;
      }
      names.reading = true;
   }
   let spawned = std::thread::Builder::new()
      .name("blocked-user-names".to_owned())
      .spawn(|| {
         let read = read_store();
         let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
         names.reading = false;
         names.read_at = Some(Instant::now());
         match read {
            Ok(read) => {
               let changed = names.by_user.as_ref() != Some(&read);
               names.by_user = Some(read);
               drop(names);
               if changed && ON.load(Ordering::Acquire) {
                  crate::modal::force_redraw();
               }
            },
            Err(err) => log::warn!("blocked users: reading their names: {err}"),
         }
      });
   if spawned.is_err() {
      NAMES.lock().unwrap_or_else(PoisonError::into_inner).reading = false;
   }
}

/// The blocked users' names in the store, by user id.
fn read_store() -> Result<HashMap<u64, Vec<String>>, String> {
   let state = phoenix_runtime::state().ok_or("Cindercord has not started")?;
   let database =
      phoenix_runtime::store::database(&state.files_dir()).map_err(|err| err.to_string())?;
   let rows =
      phoenix_runtime::store::query(&database, QUERY, &[]).map_err(|err| err.to_string())?;
   Ok(rows
      .rows
      .iter()
      .filter_map(|row| {
         let user = match row.first()? {
            Cell::Text(text) => text.parse().ok()?,
            Cell::Integer(value) => u64::try_from(*value).ok()?,
            _ => return None,
         };
         let names = row[1..]
            .iter()
            .filter_map(|cell| match cell {
               Cell::Text(name) => Some(name.to_lowercase()),
               _ => None,
            })
            .collect();
         Some((user, names))
      })
      .collect())
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn matches_ids_and_either_name() {
      let names = HashMap::from([
         (11, vec!["ash.tree".to_owned(), "cinder".to_owned()]),
         (12, vec!["birch".to_owned()]),
      ]);
      let ids = [13, 12, 11];
      let search = |text| matching(&ids, Some(&names), text);
      assert_eq!(search(" ASH "), [11]);
      assert_eq!(search("cind"), [11]);
      assert_eq!(search("r"), [12, 11]);
      assert_eq!(search("13"), [13]);
      assert_eq!(search("1"), [] as [u64; 0]);
      assert_eq!(search("  "), [] as [u64; 0]);
      assert_eq!(matching(&ids, None, "12"), [12]);
   }
}
