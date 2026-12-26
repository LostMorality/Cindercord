//! Friend requests on the Friends page, newest first and dated, for the
//! `sort-friend-requests` and `friend-request-dates` tweaks
//! ([`phoenix_sigs::locate::friend_requests`]), as Equicord's
//! `SortFriendRequests` does.
//!
//! The page rebuilds its rows when its inputs change and drops the old ones
//! right before storing the new ones. A hook on that drop call sorts each run
//! of received or sent request rows in the new list by when the request came,
//! newest first, before the page stores it. Every other row keeps Discord's
//! order. A hook on the list item shim adds the date after a request row's
//! own pieces.
//!
//! The dates come from the relationships Discord keeps in its local store,
//! read off the UI thread into a cache. A request the cache does not know yet
//! sorts first, as the newest, and draws no date until the cache is read
//! again.

use std::{
   collections::HashMap,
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
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   markup::{
      Clock,
      TimeStyle,
   },
   store::Cell,
};
use phoenix_sigs::locate::{
   Frame,
   friend_requests::{
      self,
      RELATIONSHIP,
      ROW_SIZE,
      USER_ID,
   },
};

use crate::gpui::{
   self,
   Piece,
   RawAnyElement,
};

/// `drop_in_place::<Vec<Row>>`, which takes only `rcx`.
type DropFn = unsafe extern "C" fn(*mut u8);
/// The page's drop call through the island, which hands over the frame.
type DropDetour = unsafe extern "C" fn(*mut u8, usize);
/// The list item shim, `fn(closure, state, window, cx)`.
type ItemFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;

/// A received friend request.
const RECEIVED: u8 = 3;
/// A sent friend request.
const SENT: u8 = 4;
/// The least time between two reads of the store.
const REREAD: Duration = Duration::from_secs(10);
/// The pending requests and when each was sent, from the store.
const QUERY: &str = "select json_extract(cast(v as text), '$.user_id'), json_extract(cast(v as \
                     text), '$.since') from relationships where json_extract(cast(v as text), \
                     '$.type') in (3, 4)";

static DROP: OnceLock<DropFn> = OnceLock::new();
static ITEM: OnceLock<ItemFn> = OnceLock::new();
static FRESH: AtomicUsize = AtomicUsize::new(0);
static ROWS: AtomicUsize = AtomicUsize::new(0);
static INDEX: AtomicUsize = AtomicUsize::new(0);
static OUT: AtomicUsize = AtomicUsize::new(0);
static SORT_READY: AtomicBool = AtomicBool::new(false);
static DATES_READY: AtomicBool = AtomicBool::new(false);
static SORT_ON: AtomicBool = AtomicBool::new(false);
static DATES_ON: AtomicBool = AtomicBool::new(false);
static SINCE: Mutex<Since> = Mutex::new(Since {
   by_user: None,
   read_at: None,
   reading: false,
});

/// When each pending request came, by user id, in seconds since the epoch.
struct Since {
   by_user: Option<HashMap<u64, i64>>,
   read_at: Option<Instant>,
   reading: bool,
}

/// Finds this build's rows and hooks them, from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("friend_requests::friend_rows", || {
      friend_requests::friend_rows(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("friend requests: {err}");
         return;
      },
   };
   let as_usize = |value: u32| usize::try_from(value).unwrap_or(0);
   FRESH.store(as_usize(found.fresh), Ordering::Release);
   ROWS.store(as_usize(found.rows), Ordering::Release);
   INDEX.store(as_usize(found.index), Ordering::Release);
   OUT.store(as_usize(found.out), Ordering::Release);
   let abi = phoenix_hook::x86::Abi::of(image);
   let island = Frame::of(abi).island(abi.arg(1));
   let detour: DropDetour = drop_detour;
   // SAFETY: runs from `prepare` before Discord's threads; the callee takes
   // only `rcx`, so the island's `rdx` reaches the detour alone.
   match unsafe { image.hook_call(found.drop_call, &island, detour as usize) } {
      Ok(orig) => {
         // SAFETY: `orig` is the call's own drop, stored before the call can
         // reach the detour.
         let _ = DROP.set(unsafe { std::mem::transmute::<usize, DropFn>(orig) });
         SORT_READY.store(true, Ordering::Release);
         log::info!("friend requests: hooked the rows' drop @ {:#x}", found.drop_call);
      },
      Err(err) => log::warn!("friend requests: rows hook failed: {err}"),
   }
   let detour: ItemFn = item_detour;
   // SAFETY: `found.item` is the list item shim, which takes four register
   // arguments, all forwarded.
   match unsafe { image.hook_entry(found.item, detour as usize) } {
      Ok(orig) => {
         // SAFETY: `orig` runs the shim's displaced prologue, stored before
         // the shim can reach the detour.
         let _ = ITEM.set(unsafe { std::mem::transmute::<usize, ItemFn>(orig) });
         DATES_READY.store(true, Ordering::Release);
         log::info!("friend requests: hooked the list item @ {:#x}", found.item);
      },
      Err(err) => log::warn!("friend requests: list item hook failed: {err}"),
   }
}

/// Whether requests can be sorted on this build.
pub fn sort_ready() -> bool {
   SORT_READY.load(Ordering::Acquire)
}

/// Whether requests can be dated on this build.
pub fn dates_ready() -> bool {
   DATES_READY.load(Ordering::Acquire)
}

/// Sorts requests while `on`.
pub fn enable_sort(on: bool) {
   SORT_ON.store(on, Ordering::Release);
   if on {
      read_soon();
   }
}

/// Dates requests while `on`.
pub fn enable_dates(on: bool) {
   DATES_ON.store(on, Ordering::Release);
   if on {
      read_soon();
   }
}

unsafe extern "C" fn drop_detour(old: *mut u8, frame: usize) {
   if SORT_ON.load(Ordering::Acquire) {
      let fresh = frame.wrapping_add(FRESH.load(Ordering::Acquire));
      // SAFETY: the island handed over the page's `rbp`, whose frame holds
      // the new rows' `Vec` at `fresh` until the page stores it.
      let _ = panic::catch_unwind(AssertUnwindSafe(|| unsafe { sort_vec(fresh) }));
   }
   if let Some(drop) = DROP.get() {
      // SAFETY: the original drop of the page's old rows.
      unsafe { drop(old) };
   }
}

unsafe extern "C" fn item_detour(closure: usize, state: usize, window: usize, cx: usize) -> usize {
   let Some(&orig) = ITEM.get() else {
      return 0;
   };
   // SAFETY: the shim's closure holds its arguments and the element's slot,
   // both read before the shim takes them.
   let target = DATES_ON
      .load(Ordering::Acquire)
      .then(|| unsafe { item_target(closure) })
      .flatten();
   // SAFETY: the shim, with its own arguments.
   let ret = unsafe { orig(closure, state, window, cx) };
   if let Some((index, out)) = target {
      let _ = panic::catch_unwind(AssertUnwindSafe(|| {
         // SAFETY: the shim wrote the row's element to `out` and reads its
         // rows from `state`.
         unsafe { date_row(state, index, out) };
      }));
   }
   ret
}

/// The item's index and its element's slot, from the shim's closure.
///
/// # Safety
///
/// `closure` is the shim's live closure.
unsafe fn item_target(closure: usize) -> Option<(usize, *mut RawAnyElement)> {
   if closure == 0 {
      return None;
   }
   // SAFETY: the caller's closure, a pointer to the arguments first.
   let args = unsafe { ptr::with_exposed_provenance::<usize>(closure).read() };
   if args == 0 {
      return None;
   }
   // SAFETY: the arguments hold the index at the located offset.
   let index = unsafe {
      ptr::with_exposed_provenance::<usize>(args + INDEX.load(Ordering::Acquire)).read()
   };
   // SAFETY: the closure holds the slot's pointer at the located offset.
   let out = unsafe {
      ptr::with_exposed_provenance::<usize>(closure + OUT.load(Ordering::Acquire)).read()
   };
   (out != 0).then(|| (index, ptr::with_exposed_provenance_mut(out)))
}

/// A request row's user id and type.
///
/// # Safety
///
/// `row` points at a live row.
unsafe fn request(row: *const u8) -> Option<(u64, u8)> {
   // SAFETY: the caller's row: a tag word, the id and the type inside it.
   unsafe {
      if row.cast::<u64>().read_unaligned() >= 2 {
         return None;
      }
      let kind = row.add(RELATIONSHIP).read();
      matches!(kind, RECEIVED | SENT).then(|| (row.add(USER_ID).cast::<u64>().read_unaligned(), kind))
   }
}

/// The rows' pointer and length in the `Vec` (cap, ptr, len) at `vec`.
///
/// # Safety
///
/// `vec` points at a live `Vec` of rows.
const unsafe fn rows_of(vec: usize) -> (*mut u8, usize) {
   let words = ptr::with_exposed_provenance::<usize>(vec);
   // SAFETY: the caller's `Vec`.
   unsafe {
      (
         ptr::with_exposed_provenance_mut::<u8>(words.add(1).read()),
         words.add(2).read(),
      )
   }
}

/// Sorts each run of same-type request rows in the `Vec` at `vec`, newest
/// first.
///
/// # Safety
///
/// `vec` points at a live `Vec` of rows no one else touches during the call.
unsafe fn sort_vec(vec: usize) {
   // SAFETY: the caller's guarantee.
   let (rows, len) = unsafe { rows_of(vec) };
   if rows.is_null() || len < 2 {
      return;
   }
   // SAFETY: `len` rows of `ROW_SIZE` bytes, owned by the `Vec`.
   let bytes = unsafe { std::slice::from_raw_parts_mut(rows, len * ROW_SIZE) };
   let kinds = (0..len)
      .map(|at| {
         // SAFETY: row `at` of the slice.
         unsafe { request(bytes.as_ptr().add(at * ROW_SIZE)) }
      })
      .collect::<Vec<_>>();
   if kinds.iter().all(Option::is_none) {
      return;
   }
   let mut missing = false;
   let since = SINCE.lock().unwrap_or_else(PoisonError::into_inner);
   let known = since.by_user.as_ref();
   let mut start = 0;
   while start < len {
      let Some((_, kind)) = kinds[start] else {
         start += 1;
         continue;
      };
      let end = (start..len)
         .find(|&at| kinds[at].is_none_or(|(_, other)| other != kind))
         .unwrap_or(len);
      let mut order = (start..end)
         .map(|at| {
            let user = kinds[at].map_or(0, |(user, _)| user);
            let at_time = known.and_then(|known| known.get(&user)).copied();
            missing |= at_time.is_none();
            (at, at_time.unwrap_or(i64::MAX))
         })
         .collect::<Vec<_>>();
      order.sort_by_key(|&(_, at_time)| std::cmp::Reverse(at_time));
      if order.iter().enumerate().any(|(slot, &(at, _))| at != start + slot) {
         let run = bytes[start * ROW_SIZE..end * ROW_SIZE].to_vec();
         for (slot, &(at, _)) in order.iter().enumerate() {
            let from = (at - start) * ROW_SIZE;
            let to = (start + slot) * ROW_SIZE;
            bytes[to..to + ROW_SIZE].copy_from_slice(&run[from..from + ROW_SIZE]);
         }
      }
      start = end;
   }
   drop(since);
   if missing {
      read_soon();
   }
}

/// Adds the date after the request row at `index`'s own pieces.
///
/// # Safety
///
/// `state` is the page's live state and `out` the element the shim just
/// wrote for row `index`.
unsafe fn date_row(state: usize, index: usize, out: *mut RawAnyElement) {
   // SAFETY: the caller's state holds the rows' `Vec` at the located offset.
   let (rows, len) = unsafe { rows_of(state + ROWS.load(Ordering::Acquire)) };
   if rows.is_null() || index >= len {
      return;
   }
   // SAFETY: row `index` of `len`.
   let Some((user, _)) = (unsafe { request(rows.add(index * ROW_SIZE)) }) else {
      return;
   };
   let at_time = {
      let since = SINCE.lock().unwrap_or_else(PoisonError::into_inner);
      since
         .by_user
         .as_ref()
         .and_then(|known| known.get(&user))
         .copied()
   };
   let Some(at_time) = at_time else {
      read_soon();
      return;
   };
   let text = Clock::local(false).format(at_time, TimeStyle::ShortDate, 0);
   let pieces = [Piece {
      text,
      color: None,
      theme: None,
      icons: Vec::new(),
      press: None,
      tag:   false,
      badge: false,
      owner: None,
      tip:   None,
   }];
   let Some(date) = crate::views::row(&pieces) else {
      return;
   };
   // SAFETY: the caller's element.
   if let Some(root) = unsafe { crate::views::root_div(out) } {
      // SAFETY: `root` is the live `Div` behind the row's element.
      unsafe { crate::views::fill(root, Vec::new(), date, false) };
      return;
   }
   let Some(mut wrapped) = gpui::h_row(8.0, false) else {
      return;
   };
   // SAFETY: the shim wrote a whole element to `out`, which moves into the
   // row and comes back as the row's element.
   let mut element = unsafe { ptr::read(out) };
   if !gpui::push_any(&mut wrapped, &mut element) {
      // SAFETY: the element was not moved; it goes back where it came from.
      unsafe { ptr::write(out, element) };
      return;
   }
   for mut piece in date {
      gpui::push_any(&mut wrapped, &mut piece);
   }
   gpui::write_any(wrapped, out);
}

/// Reads the requests' dates from the store on a worker thread, unless a
/// read ran in the last [`REREAD`] or is running.
fn read_soon() {
   {
      let mut since = SINCE.lock().unwrap_or_else(PoisonError::into_inner);
      if since.reading || since.read_at.is_some_and(|at| at.elapsed() < REREAD) {
         return;
      }
      since.reading = true;
   }
   let spawned = std::thread::Builder::new()
      .name("friend-request-dates".to_owned())
      .spawn(|| {
         let read = read_store();
         let mut since = SINCE.lock().unwrap_or_else(PoisonError::into_inner);
         since.reading = false;
         since.read_at = Some(Instant::now());
         match read {
            Ok(read) => {
               let changed = since.by_user.as_ref() != Some(&read);
               since.by_user = Some(read);
               drop(since);
               if changed && DATES_ON.load(Ordering::Acquire) {
                  crate::modal::force_redraw();
               }
            },
            Err(err) => log::warn!("friend requests: reading their dates: {err}"),
         }
      });
   if spawned.is_err() {
      SINCE.lock().unwrap_or_else(PoisonError::into_inner).reading = false;
   }
}

/// The pending requests' dates in the store, by user id.
fn read_store() -> Result<HashMap<u64, i64>, String> {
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
         let Cell::Text(since) = row.get(1)? else {
            return None;
         };
         Some((user, parse_iso(since)?))
      })
      .collect())
}

/// Seconds since the epoch for an ISO 8601 time like Discord's
/// `2026-11-17T23:11:21.837000+00:00`.
fn parse_iso(text: &str) -> Option<i64> {
   let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
   let bytes = text.as_bytes();
   if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[13] != b':' {
      return None;
   }
   let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
   let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
   if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
      return None;
   }
   let rest = &text[19..];
   let zone = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
   let offset = match zone.as_bytes().first() {
      None | Some(b'Z' | b'z') => 0,
      Some(&sign @ (b'+' | b'-')) => {
         let hours = zone.get(1..3)?.parse::<i64>().ok()?;
         let minutes = zone.get(4..6).map_or(Some(0), |m| m.parse::<i64>().ok())?;
         let offset = hours * 3600 + minutes * 60;
         if sign == b'-' { -offset } else { offset }
      },
      Some(_) => return None,
   };
   Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Days since 1970-01-01 of a proleptic Gregorian date, after Howard
/// Hinnant's `days_from_civil`.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let yoe = year - era * 400;
   let shifted = if month > 2 { month - 3 } else { month + 9 };
   let doy = (153 * shifted + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn reads_discord_times() {
      assert_eq!(parse_iso("1970-01-01T00:00:00+00:00"), Some(0));
      assert_eq!(
         parse_iso("2026-11-17T23:11:21.837000+00:00"),
         Some(1_794_957_081)
      );
      assert_eq!(parse_iso("2026-11-18T01:11:21+02:00"), Some(1_794_957_081));
      assert_eq!(parse_iso("2026-11-17T23:11:21Z"), Some(1_794_957_081));
      assert_eq!(parse_iso("not a time"), None);
   }

   #[test]
   fn sorts_request_runs_newest_first() {
      let row = |tag: u64, user: u64, kind: u8| {
         let mut row = [0_u8; ROW_SIZE];
         row[..8].copy_from_slice(&tag.to_le_bytes());
         row[USER_ID..USER_ID + 8].copy_from_slice(&user.to_le_bytes());
         row[RELATIONSHIP] = kind;
         row
      };
      let header = row(3, 0, 0);
      let mut rows = [
         header,
         row(0, 1, RECEIVED),
         row(1, 2, RECEIVED),
         row(0, 3, RECEIVED),
         header,
         row(0, 4, SENT),
         row(0, 5, SENT),
      ]
      .concat();
      {
         let mut since = SINCE.lock().unwrap_or_else(PoisonError::into_inner);
         since.by_user = Some(HashMap::from([(1, 10), (2, 30), (3, 20), (4, 5), (5, 50)]));
         since.read_at = Some(Instant::now());
      }
      let vec = [rows.len() / ROW_SIZE, rows.as_mut_ptr().expose_provenance(), rows.len() / ROW_SIZE];
      // SAFETY: a `Vec`-shaped (cap, ptr, len) view of `rows`.
      unsafe { sort_vec(vec.as_ptr().expose_provenance()) };
      let users = rows
         .chunks(ROW_SIZE)
         .map(|row| u64::from_le_bytes(row[USER_ID..USER_ID + 8].try_into().unwrap()))
         .collect::<Vec<_>>();
      assert_eq!(users, [0, 2, 3, 1, 0, 5, 4]);
   }
}
