//! Plugin rows in the message box's `:` autocomplete, after Discord's own
//! emoji matches.
//!
//! Each row is one of Discord's mention items without a user id, which draws
//! its label beside an avatar showing the label's first letter. Discord's
//! accept inserts its text and a space, as for any item. Rows match when the
//! state builder returns, against names lowercased once when a plugin adds
//! them.

use std::sync::{
   Once,
   OnceLock,
   PoisonError,
   RwLock,
   atomic::{
      AtomicBool,
      Ordering,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   UiRefusal,
   WasmCompletions,
};
use phoenix_sigs::locate::autocomplete::{
   self,
   Autocomplete,
   TIME_FIELDS,
   TIME_ROW,
   TimeMentions,
};

use crate::{
   discord::{
      HostAllocFn,
      HostDeallocFn,
   },
   os::{
      DesktopOs,
      Os,
   },
};

/// Some arguments are narrow integers with unspecified high bits. Forward their
/// object representation in the platform's integer registers and stack slots.
type Word = std::mem::MaybeUninit<usize>;
type BuildFn = unsafe extern "C" fn(
   *mut u8,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
) -> *mut u8;

/// An `Option<String>` of a time row or its state that holds none.
const ABSENT: Raw = Raw {
   cap: usize::MAX,
   ptr: std::ptr::null_mut(),
   len: 0,
};

/// The `@time:` state's builder, which is handed as many words.
type TimeFn = unsafe extern "C" fn(*mut u8, Word, Word, Word, Word, Word, Word) -> *mut u8;

/// Discord's emoji search keeps its first 20 matches (gbd95647), and plugin
/// rows stop at as many.
const MAX_ROWS: usize = 20;
/// The longest query read off the state.
const MAX_QUERY: usize = 256;
/// The most items a state is believed to hold.
const MAX_ITEMS: usize = 4096;
/// The longest notice of a list.
const MAX_NOTICE: usize = 64 * 1024;
/// Items hold `u64`s and `String`s.
const ITEM_ALIGN: usize = 8;

/// A plugin's row, with its name lowercased for matching.
#[derive(Clone)]
struct Row {
   key:    String,
   name:   String,
   insert: String,
}

/// A `String` or `Vec` as its three words: capacity, pointer, length.
#[repr(C)]
#[derive(Clone, Copy)]
struct Raw {
   cap: usize,
   ptr: *mut u8,
   len: usize,
}

impl Raw {
   /// Whether it can be a live `Vec` or `String` of at most `most` items
   /// aligned to `align`.
   fn sound(self, most: usize, align: usize) -> bool {
      self.len <= self.cap
         && self.cap <= most
         && (self.cap == 0 || (!self.ptr.is_null() && self.ptr.addr().is_multiple_of(align)))
   }
}

struct Registration {
   id:     u64,
   plugin: String,
   rows:   Vec<Row>,
   bytes:  usize,
}

static FOUND: OnceLock<Autocomplete> = OnceLock::new();
static BUILD: OnceLock<BuildFn> = OnceLock::new();
static TIMES: OnceLock<(TimeFn, TimeMentions)> = OnceLock::new();
static ROWS: RwLock<Vec<Registration>> = RwLock::new(Vec::new());
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Locates and hooks the autocomplete state builder.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   // arm64 returns the state through `x8`, which this detour doesn't take.
   if !crate::X86_CODE {
      return;
   }
   let found = match crate::located::AUTOCOMPLETE.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("autocomplete: {err}");
         return;
      },
   };
   let target = found.build;
   let times = crate::located::get("autocomplete::time_mentions", || {
      autocomplete::time_mentions(ix, &found)
   });
   let _ = FOUND.set(found);
   match times {
      Ok(Some(times)) => install_times(image, times),
      Ok(None) => log::info!("autocomplete: this build has no time suggestions of its own to add to"),
      Err(err) => log::warn!("autocomplete: {err}, plugins can't add @time rows"),
   }
   // SAFETY: the x64 locator verifies the first argument is the return slot and
   // at most fourteen integer words include it. The detour forwards all
   // fourteen; a build taking fewer never reads the rest.
   let Some(orig) = (unsafe {
      crate::hook::<BuildFn>(
         image,
         target,
         build as *const () as usize,
         "autocomplete: hook failed",
      )
   }) else {
      return;
   };
   let _ = BUILD.set(orig);
   log::info!("autocomplete: hooked {target:#x}");
}

fn install_times(image: &Image<'static>, times: TimeMentions) {
   // SAFETY: runs before Discord's threads, and the locator checked the first
   // argument is the return slot and that no more words are taken than the
   // detour forwards.
   let hooked = unsafe {
      crate::hook::<TimeFn>(
         image,
         times.build,
         time_state as *const () as usize,
         "autocomplete: time hook failed",
      )
   };
   if let Some(original) = hooked {
      log::info!("autocomplete: hooked @time @ {:#x}", times.build);
      let _ = TIMES.set((original, times));
   }
}

/// Whether plugins can add `@time` rows.
pub fn times_hooked() -> bool {
   let (alloc, dealloc) = crate::discord::host_allocator();
   TIMES.get().is_some() && alloc.is_some() && dealloc.is_some()
}

/// A row a plugin adds for an `@time` query, or with `line` the line between
/// two groups of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct TimeRow {
   pub label:  String,
   pub insert: String,
   pub note:   String,
   pub line:   bool,
}

unsafe extern "C" fn time_state(
   out: *mut u8,
   a1: Word,
   a2: Word,
   a3: Word,
   a4: Word,
   a5: Word,
   a6: Word,
) -> *mut u8 {
   let (original, times) = TIMES.wait();
   // SAFETY: forwards Discord's arguments to the original builder.
   let ret = unsafe { original(out, a1, a2, a3, a4, a5, a6) };
   if !out.is_null()
      && let Some(found) = FOUND.get()
      && crate::surfaces::any(phoenix_runtime::Surface::Composer, "time-mention")
   {
      // SAFETY: the builder just built its state in `out`, which its caller
      // owns on this thread.
      let _ = std::panic::catch_unwind(|| unsafe { add_times(found, times, out) });
   }
   ret
}

/// Fills an `@time` state Discord has no rows for with the plugins'.
///
/// # Safety
///
/// `state` is a live autocomplete state laid out as `found` and `times` say,
/// which no other thread touches.
unsafe fn add_times(found: &Autocomplete, times: &TimeMentions, state: *mut u8) {
   // SAFETY: an empty state initializes only the discriminant.
   if unsafe { state.cast::<u32>().read_unaligned() } == found.none {
      return;
   }
   // SAFETY: the open state's own `Vec`s and `String`, three words each.
   let (items, lines, query) = unsafe {
      (
         read_raw(state.add(found.items)),
         read_raw(state.add(times.lines)),
         text_at(state.add(found.query)),
      )
   };
   let (Some(query), true) = (query, items.len == 0 && lines.len == 0) else {
      return;
   };
   let rows = crate::composer::surface::time_rows(&query);
   let (rows, over) = time_groups(rows);
   let (Some(alloc), Some(dealloc)) = crate::discord::host_allocator() else {
      return;
   };
   if rows.is_empty() {
      return;
   }
   // SAFETY: the open state's own notice, three words.
   let shown = unsafe { read_raw(state.add(times.notice)) };
   if shown.cap != ABSENT.cap && !shown.sound(MAX_NOTICE, 1) {
      not_sound();
      return;
   }
   // SAFETY: the state's `Vec`s, from Discord's allocator, and the notice, an
   // absent `String` or one from it too.
   unsafe {
      if !push_times(found, state.add(found.items), &rows, alloc, dealloc) {
         return;
      }
      push_words(state.add(times.lines), &over, alloc, dealloc);
      if shown.cap != ABSENT.cap {
         state.add(times.notice).cast::<[u8; 8]>().write([0xFF; 8]);
         free_string(shown, dealloc);
      }
   }
}

/// Says once that the state is laid out differently from what was measured.
fn not_sound() {
   static SAID: Once = Once::new();
   SAID.call_once(|| {
      log::warn!("autocomplete: the popup's lists look different in this build, rows are left out");
   });
}

/// The rows to draw of `rows`, and which of them have a line over them.
fn time_groups(rows: Vec<TimeRow>) -> (Vec<TimeRow>, Vec<usize>) {
   let (mut drawn, mut over) = (Vec::new(), Vec::new());
   for row in rows {
      if !row.line {
         if drawn.len() == MAX_ROWS {
            break;
         }
         drawn.push(row);
      } else if !drawn.is_empty() && over.last() != Some(&drawn.len()) {
         over.push(drawn.len());
      }
   }
   over.retain(|&at| at < drawn.len());
   (drawn, over)
}

/// Pushes a time item per row onto the empty items `Vec` at `vec`. `false`
/// when nothing was added.
///
/// # Safety
///
/// As for [`push`].
unsafe fn push_times(
   found: &Autocomplete,
   vec: *mut u8,
   rows: &[TimeRow],
   alloc: HostAllocFn,
   dealloc: HostDeallocFn,
) -> bool {
   let size = found.item_size;
   // SAFETY: the caller's `Vec`, three words.
   let raw = unsafe { read_raw(vec) };
   if raw.len != 0 {
      return false;
   }
   if !raw.sound(MAX_ITEMS, ITEM_ALIGN) {
      not_sound();
      return false;
   }
   let data = if raw.cap >= rows.len() {
      raw.ptr
   } else {
      // SAFETY: the allocation is this `Vec`'s, with nothing in it.
      let Some(grown) =
         (unsafe { grow(raw.ptr, raw.cap, 0, rows.len(), size, alloc, dealloc) })
      else {
         return false;
      };
      // SAFETY: the header is exclusively borrowed.
      unsafe {
         vec.cast::<Raw>().write_unaligned(Raw {
            cap: rows.len(),
            ptr: grown,
            len: 0,
         });
      }
      grown
   };
   for (index, row) in rows.iter().enumerate() {
      let mut texts = Vec::with_capacity(TIME_FIELDS.len());
      for text in [Some(&row.label), Some(&row.insert), Some(&row.note).filter(|note| !note.is_empty())] {
         let Some(text) = text.map_or(Some(ABSENT), |text| host_string(text, alloc)) else {
            for text in texts {
               // SAFETY: none has moved into an item yet.
               unsafe { free_string(text, dealloc) };
            }
            return index > 0;
         };
         texts.push(text);
      }
      // SAFETY: `data` has room for `rows.len()` items. The locator found the
      // tag and the three `String`s Discord writes for such a row, and the
      // rest of the item isn't read for it.
      unsafe {
         let next = data.add(index * size);
         next.write_bytes(0, size);
         next.cast::<u64>().write_unaligned(TIME_ROW);
         for (at, text) in TIME_FIELDS.into_iter().zip(texts) {
            next.add(at).cast::<Raw>().write_unaligned(text);
         }
         vec.add(16).cast::<usize>().write_unaligned(index + 1);
      }
   }
   true
}

/// Fills the empty `Vec<usize>` at `vec` with `words`, or leaves it.
///
/// # Safety
///
/// `vec` is a live `Vec` from Discord's allocator which nothing else touches.
unsafe fn push_words(vec: *mut u8, words: &[usize], alloc: HostAllocFn, dealloc: HostDeallocFn) {
   // SAFETY: the caller's `Vec`, three words.
   let raw = unsafe { read_raw(vec) };
   if words.is_empty() || raw.len != 0 {
      return;
   }
   if !raw.sound(MAX_ITEMS, ITEM_ALIGN) {
      not_sound();
      return;
   }
   // SAFETY: the allocation is this `Vec`'s, and `grow` gives one that holds
   // `words`.
   unsafe {
      let Some(grown) = grow(raw.ptr, raw.cap, 0, words.len(), size_of::<usize>(), alloc, dealloc)
      else {
         return;
      };
      std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), grown, size_of_val(words));
      vec.cast::<Raw>().write_unaligned(Raw {
         cap: words.len(),
         ptr: grown,
         len: words.len(),
      });
   }
}

/// Whether the builder is hooked, for the `composer` surface's
/// `autocomplete` filter.
pub fn hooked() -> bool {
   BUILD.get().is_some()
}

pub fn added(completions: WasmCompletions) -> Result<(), UiRefusal> {
   let (alloc, dealloc) = crate::discord::host_allocator();
   if BUILD.get().is_none() || alloc.is_none() || dealloc.is_none() {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   let rows: Vec<_> = completions
      .rows
      .into_iter()
      .map(|row| {
         Row {
            key:    row.name.to_lowercase(),
            name:   row.name,
            insert: row.insert,
         }
      })
      .collect();
   let bytes = rows
      .iter()
      .map(|row| row.key.len() + row.name.len() + row.insert.len())
      .sum::<usize>();
   let mut all = ROWS.write().unwrap_or_else(PoisonError::into_inner);
   let own = all
      .iter()
      .filter(|set| set.plugin == completions.plugin)
      .map(|set| set.rows.len())
      .sum::<usize>();
   if own + rows.len() > 1024
      || all.iter().map(|set| set.rows.len()).sum::<usize>() + rows.len() > 4096
      || all.iter().map(|set| set.bytes).sum::<usize>() + bytes > 1024 * 1024
   {
      return Err(UiRefusal::Failed);
   }
   ACTIVE.store(true, Ordering::Release);
   all.push(Registration {
      id: completions.id,
      plugin: completions.plugin,
      rows,
      bytes,
   });
   drop(all);
   Ok(())
}

pub fn removed(id: u64) {
   let mut all = ROWS.write().unwrap_or_else(PoisonError::into_inner);
   all.retain(|set| set.id != id);
   ACTIVE.store(!all.is_empty(), Ordering::Release);
}

unsafe extern "C" fn build(
   out: *mut u8,
   a1: Word,
   a2: Word,
   a3: Word,
   a4: Word,
   a5: Word,
   a6: Word,
   a7: Word,
   a8: Word,
   a9: Word,
   a10: Word,
   a11: Word,
   a12: Word,
   a13: Word,
) -> *mut u8 {
   // The jump is written just before `BUILD` is set, all before Discord runs.
   let original = *BUILD.wait();
   // SAFETY: forwards Discord's arguments to the original builder.
   let ret = unsafe { original(out, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13) };
   if ACTIVE.load(Ordering::Acquire)
      && !out.is_null()
      && let Some(found) = FOUND.get()
   {
      // SAFETY: the builder just built its state in `out`, which its caller
      // owns on this thread.
      let _ = std::panic::catch_unwind(|| unsafe { append(found, out) });
   }
   if !out.is_null()
      && let Some(found) = FOUND.get()
      && crate::surfaces::any(phoenix_runtime::Surface::Composer, "autocomplete")
   {
      // SAFETY: as above.
      let _ = std::panic::catch_unwind(|| unsafe { reorder(found, out) });
   }
   ret
}

/// Appends the rows matching an open `:` query to the state at `state`.
///
/// # Safety
///
/// `state` is a live autocomplete state laid out as `found` says, which no
/// other thread touches.
unsafe fn append(found: &Autocomplete, state: *mut u8) {
   // SAFETY: an empty state initializes only the discriminant.
   if unsafe { state.cast::<u32>().read_unaligned() } == found.none {
      return;
   }
   // SAFETY: the returned state is open and the locator bounds its trigger
   // field.
   if unsafe { state.add(found.trigger).cast::<u32>().read_unaligned() } != u32::from(':') {
      return;
   }
   // SAFETY: the query is a `String` inside the state.
   let Some(query) = (unsafe { query_at(state.add(found.query)) }) else {
      return;
   };
   let rows = matching(&query);
   if rows.is_empty() {
      return;
   }
   let (Some(alloc), Some(dealloc)) = crate::discord::host_allocator() else {
      return;
   };
   // SAFETY: the items are a `Vec` inside the state, from Discord's allocator.
   unsafe { push(found, state.add(found.items), &rows, alloc, dealloc) };
}

/// Sorts the open state's items as the `composer` surface's `autocomplete`
/// filter answers, moving whole items so each keeps what it owns.
///
/// # Safety
///
/// As for [`append`].
unsafe fn reorder(found: &Autocomplete, state: *mut u8) {
   // SAFETY: an empty state initializes only the discriminant.
   if unsafe { state.cast::<u32>().read_unaligned() } == found.none {
      return;
   }
   // SAFETY: the returned state is open and the locator bounds its trigger
   // field.
   let trigger = unsafe { state.add(found.trigger).cast::<u32>().read_unaligned() };
   let Some(trigger) = char::from_u32(trigger) else {
      return;
   };
   // SAFETY: the query is a `String` inside the state.
   let query = unsafe { text_at(state.add(found.query)) }.unwrap_or_default();
   let query = query.strip_prefix(trigger).unwrap_or(&query).to_owned();
   // SAFETY: the items are a `Vec` inside the state.
   let raw = unsafe { read_raw(state.add(found.items)) };
   if raw.len < 2 || raw.len > raw.cap || raw.cap > MAX_ITEMS || raw.ptr.is_null() {
      return;
   }
   let size = found.item_size;
   // Only mention items keep a `String` label there; command and other items
   // hold unrelated words, so any label that doesn't read as text leaves the
   // order alone.
   let Some(labels) = (0..raw.len)
      // SAFETY: every item below `len` is initialized and `item_size` long.
      .map(|index| unsafe { text_at(raw.ptr.add(index * size + found.label)) })
      .collect::<Option<Vec<String>>>()
   else {
      return;
   };
   let Some(order) = crate::composer::surface::autocomplete_order(trigger, &query, &labels) else {
      return;
   };
   if order.len() != raw.len || order.iter().enumerate().all(|(at, &from)| at == from) {
      return;
   }
   let mut copy = vec![0u8; raw.len * size];
   // SAFETY: `len` initialized items, moved out bitwise then back in the
   // new order, each exactly once since `order` is a permutation.
   unsafe {
      std::ptr::copy_nonoverlapping(raw.ptr, copy.as_mut_ptr(), copy.len());
      for (at, &from) in order.iter().enumerate() {
         std::ptr::copy_nonoverlapping(
            copy.as_ptr().add(from * size),
            raw.ptr.add(at * size),
            size,
         );
      }
   }
}

/// The text of the `String` at `field`, when it reads as one. The bytes are
/// copied with a checked read, so three words that only look like a `String`
/// give `None` instead of a fault.
///
/// # Safety
///
/// `field` points at three readable words.
unsafe fn text_at(field: *const u8) -> Option<String> {
   // SAFETY: the caller's three words.
   let raw = unsafe { read_raw(field) };
   if raw.len > raw.cap || raw.len > MAX_QUERY * 64 || isize::try_from(raw.cap).is_err() {
      return None;
   }
   if raw.len == 0 {
      return Some(String::new());
   }
   if raw.ptr.is_null() {
      return None;
   }
   let bytes = Os::read_memory(raw.ptr.addr(), raw.len)?;
   if bytes.len() != raw.len {
      return None;
   }
   String::from_utf8(bytes).ok()
}

/// The lowercased text after `:`, when there is any.
///
/// # Safety
///
/// `field` is a live `String`.
unsafe fn query_at(field: *const u8) -> Option<String> {
   // SAFETY: the caller's `String`, three words.
   if unsafe { read_raw(field) }.len > MAX_QUERY {
      return None;
   }
   // SAFETY: as above.
   let text = unsafe { text_at(field) }?;
   let text = text.strip_prefix(':').unwrap_or(&text);
   (!text.is_empty()).then(|| text.to_lowercase())
}

/// The rows whose name starts with `query`, at most [`MAX_ROWS`].
fn matching(query: &str) -> Vec<Row> {
   ROWS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .flat_map(|set| &set.rows)
      .filter(|row| row.key.starts_with(query))
      .take(MAX_ROWS)
      .cloned()
      .collect()
}

/// Pushes a mention item per row onto the items `Vec` at `vec`, growing it
/// through Discord's allocator.
///
/// # Safety
///
/// `vec` is a live `Vec` of `found.item_size`-byte items Discord allocated,
/// which no other thread touches.
unsafe fn push(
   found: &Autocomplete,
   vec: *mut u8,
   rows: &[Row],
   alloc: HostAllocFn,
   dealloc: HostDeallocFn,
) {
   let size = found.item_size;
   // SAFETY: the caller's `Vec`, three words.
   let raw = unsafe { read_raw(vec) };
   let (cap, data, len) = (raw.cap, raw.ptr, raw.len);
   if !raw.sound(MAX_ITEMS, ITEM_ALIGN) {
      return;
   }
   let total = len + rows.len();
   if total > MAX_ITEMS {
      return;
   }
   let data = if cap >= total {
      data
   } else {
      // SAFETY: the original allocation and its initialized prefix belong to
      // this Vec.
      let Some(grown) = (unsafe { grow(data, cap, len, total, size, alloc, dealloc) }) else {
         return;
      };
      // SAFETY: the header is exclusively borrowed. The new buffer owns its old
      // prefix.
      unsafe {
         vec.cast::<Raw>().write_unaligned(Raw {
            cap: total,
            ptr: grown,
            len,
         });
      }
      grown
   };
   for (index, row) in rows.iter().enumerate() {
      let Some(label) = host_string(&row.name, alloc) else {
         break;
      };
      let Some(insert) = host_string(&row.insert, alloc) else {
         // SAFETY: label has not moved into an item yet.
         unsafe { free_string(label, dealloc) };
         break;
      };
      // SAFETY: the locator reads every owned field off the item's drop glue,
      // and the stride off the builder. Zero leaves the id, color, flags and
      // kind as plain values the drop never frees. Each nullable String and the
      // optional server avatar have a verified absent niche. Publish length
      // only after both owned Strings and every niche are initialized.
      unsafe {
         let next = data.add((len + index) * size);
         next.write_bytes(0, size);
         for &offset in &found.absent {
            next.add(offset).cast::<u64>().write_unaligned(u64::MAX);
         }
         next.add(found.label).cast::<Raw>().write_unaligned(label);
         next.add(found.insert).cast::<Raw>().write_unaligned(insert);
         vec.add(16).cast::<usize>().write_unaligned(len + index + 1);
      }
   }
}

/// A buffer of `total` items holding the first `len` of `data`, which it
/// frees.
///
/// # Safety
///
/// `data` holds `cap` items of `size` bytes from Discord's allocator, `len`
/// of them initialized.
unsafe fn grow(
   data: *mut u8,
   cap: usize,
   len: usize,
   total: usize,
   size: usize,
   alloc: HostAllocFn,
   dealloc: HostDeallocFn,
) -> Option<*mut u8> {
   let bytes = total.checked_mul(size)?;
   // SAFETY: Discord's `__rust_alloc`, which returns null when it fails.
   let grown = unsafe { alloc(bytes, ITEM_ALIGN) };
   if grown.is_null() {
      return None;
   }
   if cap > 0 {
      // SAFETY: the old buffer's `len` items move to the new one, which no
      // longer overlaps it, and the old one goes back with its own layout.
      unsafe {
         std::ptr::copy_nonoverlapping(data, grown, len * size);
         dealloc(data, cap * size, ITEM_ALIGN);
      }
   }
   Some(grown)
}

/// `text` copied to Discord's heap.
fn host_string(text: &str, alloc: HostAllocFn) -> Option<Raw> {
   if text.is_empty() {
      return Some(Raw {
         cap: 0,
         ptr: std::ptr::NonNull::<u8>::dangling().as_ptr(),
         len: 0,
      });
   }
   // SAFETY: Discord's `__rust_alloc`, which returns null when it fails.
   let ptr = unsafe { alloc(text.len(), 1) };
   if ptr.is_null() {
      return None;
   }
   // SAFETY: `ptr` holds `text.len()` fresh bytes.
   unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), ptr, text.len()) };
   Some(Raw {
      cap: text.len(),
      ptr,
      len: text.len(),
   })
}

/// # Safety
///
/// `raw` came from [`host_string`] and nothing else holds it.
unsafe fn free_string(raw: Raw, dealloc: HostDeallocFn) {
   if raw.cap > 0 {
      // SAFETY: allocated by Discord's allocator with this size and align.
      unsafe { dealloc(raw.ptr, raw.cap, 1) };
   }
}

/// Pushes `{kind, text}` onto the `Vec` of kinds and labels at `vec`.
///
/// # Safety
///
/// `vec` is a live `Vec` Discord allocated, of 0x20-byte items with a byte
/// first and a `SharedString` at 8, which nothing else touches.
#[cfg(all(windows, x86_desktop))]
pub unsafe fn push_labelled(vec: *mut u8, kind: u8, text: &str) -> bool {
   const SIZE: usize = 0x20;
   const LABEL: usize = 8;
   let (Some(alloc), Some(dealloc)) = crate::discord::host_allocator() else {
      return false;
   };
   // SAFETY: the caller's `Vec`, three words.
   let raw = unsafe { read_raw(vec) };
   if !raw.sound(MAX_ITEMS, ITEM_ALIGN) {
      return false;
   }
   let Raw { cap, ptr, len } = raw;
   let total = len + 1;
   let data = if cap >= total {
      ptr
   } else {
      // SAFETY: the allocation and its items are this `Vec`'s.
      let Some(grown) = (unsafe { grow(ptr, cap, len, total, SIZE, alloc, dealloc) }) else {
         return false;
      };
      grown
   };
   let label = crate::gpui::SharedString::from_str(text);
   // SAFETY: `data` has room for `total` items, and the header is ours alone.
   unsafe {
      let item = data.add(len * SIZE);
      item.write_bytes(0, SIZE);
      item.write(kind);
      item
         .add(LABEL)
         .cast::<crate::gpui::SharedString>()
         .write_unaligned(label);
      vec.cast::<Raw>().write_unaligned(Raw {
         cap: cap.max(total),
         ptr: data,
         len: total,
      });
   }
   true
}

/// # Safety
///
/// `field` points at three readable words.
const unsafe fn read_raw(field: *const u8) -> Raw {
   // SAFETY: the live String or Vec has the three-word host layout.
   unsafe { field.cast::<Raw>().read_unaligned() }
}

#[cfg(test)]
mod tests {
   use super::{
      ABSENT,
      ITEM_ALIGN,
      MAX_ITEMS,
      Raw,
      TimeRow,
      push_words,
      time_groups,
   };

   unsafe extern "C" fn no_alloc(_: usize, _: usize) -> *mut u8 {
      panic!("nothing is allocated")
   }

   unsafe extern "C" fn no_dealloc(_: *mut u8, _: usize, _: usize) {
      panic!("nothing is freed")
   }

   #[test]
   fn only_sound_headers_are_used() {
      let mut words = [0_u64; 2];
      let at = words.as_mut_ptr().cast::<u8>();
      let raw = |cap, ptr, len| Raw { cap, ptr, len };
      let sound = |raw: Raw| raw.sound(MAX_ITEMS, ITEM_ALIGN);
      let null = std::ptr::null_mut();
      assert!(sound(raw(2, at, 0)));
      assert!(sound(raw(0, null, 0)));
      assert!(!sound(raw(1, null, 0)));
      assert!(!sound(raw(1, at.wrapping_add(1), 0)));
      assert!(!sound(raw(1, at, 2)));
      assert!(!sound(raw(MAX_ITEMS + 1, at, 0)));
      assert!(!sound(ABSENT));

      let mut broken = raw(1, null, 0);
      // SAFETY: a live header, which is refused before its buffer is touched.
      unsafe { push_words((&raw mut broken).cast(), &[1], no_alloc, no_dealloc) };
      assert_eq!((broken.cap, broken.len), (1, 0));
   }

   #[test]
   fn lines_stand_only_between_rows() {
      let row = |label: &str| {
         TimeRow {
            label: label.to_owned(),
            ..TimeRow::default()
         }
      };
      let line = || {
         TimeRow {
            line: true,
            ..TimeRow::default()
         }
      };
      let rows = vec![line(), row("a"), line(), line(), row("b"), row("c"), line()];
      let (drawn, over) = time_groups(rows);
      let labels = drawn.iter().map(|row| row.label.as_str()).collect::<Vec<_>>();
      assert_eq!(labels, ["a", "b", "c"]);
      assert_eq!(over, [1]);
   }
}
