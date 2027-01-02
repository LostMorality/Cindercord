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
//! own pieces, and under a friend's own line since when they are one.
//!
//! That line is Discord's box after the one named [`NAME`], in the same
//! column, so [`lay_out`] adds to it as the layout reaches it. The row is in a
//! box of ours that names the friend.
//!
//! The dates come from the relationships Discord keeps in its local store,
//! read off the UI thread into a cache. A request the cache does not know yet
//! sorts first, as the newest, and draws no date until the cache is read
//! again.

use std::{
   cell::RefCell,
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
   markup::Clock,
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
   RawAnyElement,
   zoomed,
};

/// `drop_in_place::<Vec<Row>>`, which takes only `rcx`.
type DropFn = unsafe extern "C" fn(*mut u8);
/// The page's drop call through the island, which hands over the frame.
type DropDetour = unsafe extern "C" fn(*mut u8, usize);
/// The list item shim, `fn(closure, state, window, cx)`.
type ItemFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;

/// Discord's box around what a friend's row holds, which is laid out once that
/// around the row has its size.
const ROW: &[u8] = b"friend";
/// Discord's box around a friend's name.
const NAME: &[u8] = b"friend-row-name";
/// Before a friend's id, the name of our box around their row.
const FRIEND_ROW: &str = "sunbird-friend-row-";
/// The original's clock.
const CLOCK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" fill-rule="evenodd" clip-rule="evenodd" d="M12 23a11 11 0 1 0 0-22 11 11 0 0 0 0 22Zm1-18a1 1 0 1 0-2 0v7c0 .27.1.52.3.7l3 3a1 1 0 0 0 1.4-1.4L13 11.58V5Z"/></svg>"##;
/// A friend.
const FRIEND: u8 = 1;
/// A received friend request.
const RECEIVED: u8 = 3;
/// A sent friend request.
const SENT: u8 = 4;
/// `.9rem`, the height of a friend's two lines.
const LINE: f32 = 14.4;
/// The least time between two reads of the store.
const REREAD: Duration = Duration::from_secs(10);
/// The friends and pending requests, since when each is one and which, from
/// the store.
const QUERY: &str = "select json_extract(cast(v as text), '$.user_id'), json_extract(cast(v as \
                     text), '$.since'), json_extract(cast(v as text), '$.type') from \
                     relationships where json_extract(cast(v as text), '$.type') in (1, 3, 4)";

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

thread_local! {
   static ROWS_LAID: RefCell<Laid> = const { RefCell::new(Laid { under_way: Vec::new(), column: None }) };
}

/// The containers whose layout is under way in a friend's row.
struct Laid {
   /// Their `Div`s, outermost first, 0 outside a row.
   under_way: Vec<usize>,
   /// The one with the name and the line under it, once it reached the name,
   /// and the friend.
   column:    Option<(usize, u64)>,
}

/// Since when someone is a friend or their request is there, in seconds since
/// the epoch.
#[derive(Clone, Copy, PartialEq)]
struct Dated {
   friend: bool,
   at:     i64,
}

/// What the store said last, by user id.
struct Since {
   by_user: Option<HashMap<u64, Dated>>,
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

/// Dates requests and friends while `on`.
pub fn enable_dates(on: bool) {
   DATES_ON.store(on, Ordering::Release);
   if on {
      read_soon();
   }
   // The hook the friends' dates go in with goes in, and out, at the next
   // flush.
   crate::mana_theme::request_apply();
}

/// Whether friends' rows are dated, as their layout reaches them.
pub fn dating() -> bool {
   DATES_ON.load(Ordering::Acquire) && dates_ready()
}

/// Notes that the layout of `div` begins and dates a friend's line under their
/// name. True when [`laid_out`] has to follow as it ends.
///
/// # Safety
/// `div` is the live `Div` named `name` whose layout begins, on the UI thread.
/// `names` answers those of the boxes it is in.
pub unsafe fn lay_out<'a>(
   div: *mut u8,
   name: Option<&[u8]>,
   names: impl FnOnce() -> Vec<&'a [u8]>,
) -> bool {
   let friend = name.and_then(friend_of);
   ROWS_LAID
      .try_with(|laid| {
         let Ok(mut laid) = laid.try_borrow_mut() else {
            return false;
         };
         if laid.under_way.is_empty() && friend.is_none() && name != Some(ROW) {
            return false;
         }
         if name == Some(NAME) {
            // The name is in a row with its badges, and that in the column.
            // SAFETY: containers whose layout is under way are live.
            let column = laid
               .under_way
               .iter()
               .rev()
               .take(4)
               .find(|&&above| unsafe { is_column(above) })
               .copied();
            laid.column = column.zip(names().into_iter().rev().find_map(friend_of));
         } else if let Some((column, user)) = laid.column
            && laid.under_way.last() == Some(&column)
         {
            laid.column = None;
            if let Some(line) = since(user, true).and_then(added) {
               // SAFETY: the caller's live `Div`, before it reads its style
               // and children.
               unsafe {
                  gpui::restyle(div, |s| {
                     s.length(s.at.line_height, zoomed(LINE));
                     s.set(s.at.flex_wrap, crate::modal::FLEX_WRAP);
                  });
                  crate::views::fill(div, Vec::new(), vec![line], false);
               }
            }
         }
         laid.under_way.push(div.addr());
         true
      })
      .unwrap_or(false)
}

/// Notes that the layout of the last container of [`lay_out`] ended.
pub fn laid_out() {
   let _ = ROWS_LAID.try_with(|laid| {
      if let Ok(mut laid) = laid.try_borrow_mut() {
         let ended = laid.under_way.pop();
         laid.column.take_if(|(column, _)| Some(*column) == ended);
      }
   });
}

/// # Safety
/// `div` is a live `Div` no one else touches during the call.
unsafe fn is_column(div: usize) -> bool {
   // SAFETY: the caller's guarantee.
   unsafe { gpui::is_column_at(ptr::with_exposed_provenance_mut(div)) }
}


/// Whose row the box `name` of ours is around.
fn friend_of(name: &[u8]) -> Option<u64> {
   std::str::from_utf8(name)
      .ok()?
      .strip_prefix(FRIEND_ROW)?
      .parse()
      .ok()
}

/// Since when `user` is in `known` as a friend, or else as a request, which
/// has a time of its own.
fn dated(known: Option<&HashMap<u64, Dated>>, user: u64, friend: bool) -> Option<i64> {
   known?
      .get(&user)
      .filter(|dated| dated.friend == friend)
      .map(|dated| dated.at)
}

/// Since when `user` is a friend, or else their request is there. Asks the
/// store again for one not known.
fn since(user: u64, friend: bool) -> Option<i64> {
   let known = dated(
      SINCE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .by_user
         .as_ref(),
      user,
      friend,
   );
   if known.is_none() {
      read_soon();
   }
   known
}

/// The original's line of when a friend was added.
fn added(at_time: i64) -> Option<RawAnyElement> {
   let color = crate::popout::token(
      "input-placeholder-text",
      crate::popout::Colors::now().muted,
   );
   let text_color = crate::popout::token("text-subtle", crate::popout::Colors::now().muted);
   let mut line = gpui::h_row(4.0, false)?;
   // A line of its own, under Discord's.
   gpui::style_div(&mut line, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.float(s.at.flex_shrink, 0.0);
      s.hsla(s.at.text_color, text_color);
      s.length(s.at.font_size, zoomed(14.0));
   });
   if let Some(mut clock) = crate::icons::register(CLOCK)
      .and_then(|path| gpui::svg_any(path, zoomed(8.0), color))
   {
      gpui::push_any(&mut line, &mut clock);
   }
   let text = format!("Added \u{2014} {}", Clock::local(true).date_string(at_time));
   gpui::push_any(&mut line, &mut gpui::str_to_any(gpui::intern_str(&text))?);
   gpui::div_any(line)
}

/// The original's date of a request, with the whole of it on hover.
fn requested(user: u64, at_time: i64) -> Option<RawAnyElement> {
   let clock = Clock::local(true);
   let color = crate::popout::token("text-muted", crate::popout::Colors::now().muted);
   let mut date = gpui::raw_div()?;
   gpui::style_div(&mut date, |s| {
      s.length(s.at.font_size, zoomed(12.0));
      s.shared_string(
         s.at.font_family,
         gpui::SharedString::from_static(crate::modal::MONO_FONT),
      );
      s.hsla(s.at.text_color, color);
      s.float(s.at.flex_shrink, 0.0);
   });
   let text = clock.numeric_date(at_time);
   gpui::push_any(&mut date, &mut gpui::str_to_any(gpui::intern_str(&text))?);
   if crate::hover_bar::has_tooltips() {
      let id = format!("friend-request-{user}");
      return crate::hover_bar::with_tooltip(date, &id, &clock.long_date(at_time));
   }
   gpui::div_any(date)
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

/// A person row's user id and relationship type.
///
/// # Safety
///
/// `row` points at a live row.
const unsafe fn person(row: *const u8) -> Option<(u64, u8)> {
   // SAFETY: the caller's row: a tag word, the id and the type inside it.
   unsafe {
      if row.cast::<u64>().read_unaligned() >= 2 {
         return None;
      }
      let kind = row.add(RELATIONSHIP).read();
      Some((row.add(USER_ID).cast::<u64>().read_unaligned(), kind))
   }
}

/// A request row's user id and type.
///
/// # Safety
///
/// As [`person`].
unsafe fn request(row: *const u8) -> Option<(u64, u8)> {
   // SAFETY: the caller's row.
   unsafe { person(row) }.filter(|(_, kind)| matches!(*kind, RECEIVED | SENT))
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
            let at_time = dated(known, user, false);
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

/// Puts a friend's row in a box that names them, for [`lay_out`].
///
/// # Safety
///
/// `out` is the element the shim just wrote.
unsafe fn name_row(user: u64, out: *mut RawAnyElement) {
   if !crate::modal::supports_div_id() {
      return;
   }
   let Some(mut named) = gpui::raw_div() else {
      return;
   };
   gpui::style_div(&mut named, |s| s.length(s.at.size[0], gpui::W_FULL));
   if !crate::modal::set_div_id(&mut named, &format!("{FRIEND_ROW}{user}")) {
      return;
   }
   // SAFETY: the shim wrote a whole element to `out`, which moves into the
   // box and comes back as the row's element.
   let mut element = unsafe { ptr::read(out) };
   if !gpui::push_any(&mut named, &mut element) {
      // SAFETY: the element was not moved; it goes back where it came from.
      unsafe { ptr::write(out, element) };
      return;
   }
   gpui::write_any(named, out);
}

/// Adds the date after the request row at `index`'s own pieces, or names a
/// friend's row.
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
   let Some((user, kind)) = (unsafe { person(rows.add(index * ROW_SIZE)) }) else {
      return;
   };
   if kind == FRIEND {
      // SAFETY: the caller's element.
      unsafe { name_row(user, out) };
      return;
   }
   if !matches!(kind, RECEIVED | SENT) {
      return;
   }
   let Some(date) = since(user, false).and_then(|at_time| requested(user, at_time)) else {
      return;
   };
   let date = vec![date];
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

/// The friends' and requests' dates in the store, by user id.
fn read_store() -> Result<HashMap<u64, Dated>, String> {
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
         let friend = matches!(row.get(2)?, Cell::Integer(kind) if *kind == i64::from(FRIEND));
         Some((user, Dated { friend, at: parse_iso(since)? }))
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
   fn a_friends_box_says_whose_it_is() {
      let name = format!("{FRIEND_ROW}42");
      assert_eq!(friend_of(name.as_bytes()), Some(42));
      assert_eq!(friend_of(NAME), None);
   }

   #[test]
   fn a_friend_is_not_dated_by_their_request() {
      let known = HashMap::from([(1, Dated {
         friend: false,
         at:     10,
      })]);
      assert_eq!(dated(Some(&known), 1, false), Some(10));
      assert_eq!(dated(Some(&known), 1, true), None);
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
         since.by_user = Some(
            [(1, 10), (2, 30), (3, 20), (4, 5), (5, 50)]
               .map(|(user, at)| (user, Dated { friend: false, at }))
               .into(),
         );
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
