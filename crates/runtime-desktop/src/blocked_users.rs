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
   LAST_INDEX,
};

use crate::gpui::{
   self,
   BtnSize,
   BtnVariant,
   RawAnyElement,
   RcFnVtbl,
};

/// The section builder, `fn(out, page, is_blocked, ids, len, window, cx)`.
type SectionFn =
   unsafe extern "C" fn(*mut RawAnyElement, usize, u8, *const u64, usize, usize, usize) -> usize;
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
static ROWS: OnceLock<RowsFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
static PROFILE_VTBL: RcFnVtbl = RcFnVtbl::for_u64(profile_press as *const c_void);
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
   let detour: SectionFn = section_detour;
   // SAFETY: `found.section` takes these seven arguments, all forwarded.
   match unsafe { image.hook_entry(found.section, detour as usize) } {
      Ok(orig) => {
         // SAFETY: as above, for the section builder.
         let _ = SECTION.set(unsafe { std::mem::transmute::<usize, SectionFn>(orig) });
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
      // SAFETY: the collector wrote a `Vec<AnyElement>` (cap, ptr, len) to
      // `out`, one row for each id.
      let rows = unsafe {
         let [_, rows, len] = out.cast::<[usize; 3]>().read();
         if rows == 0 || len != ids.len() || len == 0 {
            return;
         }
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
   let (mut field, text) = unsafe {
      crate::modal::own_field(
         ptr::with_exposed_provenance_mut(window),
         ptr::with_exposed_provenance_mut(app),
         FIELD,
         PLACEHOLDER,
         &(Arc::new(|_| crate::modal::force_redraw()) as Arc<dyn Fn(String) + Send + Sync>),
      )
   }?;
   // SAFETY: the caller's ids.
   let ids = unsafe { std::slice::from_raw_parts(ids, len) };
   let names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
   let found = matching(ids, names.by_user.as_ref(), &text);
   drop(names);
   MATCHES.set((!found.is_empty()).then_some(found));

   let mut wrap = gpui::raw_div()?;
   gpui::style_div(&mut wrap, |s| {
      s.length(s.at.size[0], gpui::gpui_px(FIELD_WIDTH));
   });
   // Its corners stay round where no `Div` can be named.
   crate::modal::set_div_id(&mut wrap, FIELD);
   gpui::push_any(&mut wrap, &mut field).then_some(())?;
   gpui::div_any(wrap)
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
   let button = gpui::build_raw_button(
      &format!("cindercord-profile-{user}"),
      "Show User Profile",
      BtnVariant::Secondary,
      BtnSize::Medium,
      &raw const PROFILE_VTBL,
      user,
   );
   let (Some(button), Some(pair)) = (button, gpui::h_row(GAP, false)) else {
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
