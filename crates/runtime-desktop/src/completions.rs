//! Plugin rows in the message box's `:` autocomplete, after Discord's own
//! emoji matches.
//!
//! Each row is one of Discord's mention items without a user id, which draws
//! its label beside an avatar showing the label's first letter. Discord's
//! accept inserts its text and a space, as for any item. Rows match when the
//! state builder returns, against names lowercased once when a plugin adds
//! them.

use std::sync::{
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
use phoenix_sigs::locate::autocomplete::Autocomplete;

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
) -> *mut u8;

/// Discord's emoji search keeps its first 20 matches (gbd95647), and plugin
/// rows stop at as many.
const MAX_ROWS: usize = 20;
/// The longest query read off the state.
const MAX_QUERY: usize = 256;
/// The most items a state is believed to hold.
const MAX_ITEMS: usize = 4096;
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

struct Registration {
   id:     u64,
   plugin: String,
   rows:   Vec<Row>,
   bytes:  usize,
}

static FOUND: OnceLock<Autocomplete> = OnceLock::new();
static BUILD: OnceLock<BuildFn> = OnceLock::new();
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
   let _ = FOUND.set(found);
   // SAFETY: the x64 locator verifies the first argument is the return slot and
   // exactly twelve integer words include it. The native C ABI forwards the
   // Win64 shadow space and eight stack arguments, or the six SysV stack
   // arguments, before inspecting out.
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
) -> *mut u8 {
   // The jump is written just before `BUILD` is set, all before Discord runs.
   let original = *BUILD.wait();
   // SAFETY: forwards Discord's arguments to the original builder.
   let ret = unsafe { original(out, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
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
   if len > cap
      || cap > MAX_ITEMS
      || (cap > 0 && (data.is_null() || !data.addr().is_multiple_of(ITEM_ALIGN)))
   {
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
   let Raw { cap, ptr, len } = unsafe { read_raw(vec) };
   if len > cap
      || cap > MAX_ITEMS
      || (cap > 0 && (ptr.is_null() || !ptr.addr().is_multiple_of(ITEM_ALIGN)))
   {
      return false;
   }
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
