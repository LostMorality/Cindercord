//! Puts our windows where Discord puts its own dialogs: GPUI draws a
//! `Deferred` element, and takes its clicks, after everything around it.
//!
//! Discord draws some bars over a chat that way, the new messages one among
//! them, so what is only laid out later than the chat is still drawn under
//! them and pressed through them.

use std::{
   cell::RefCell,
   mem::MaybeUninit,
   ptr,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         AtomicU8,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
pub use phoenix_sigs::locate::deferred::UNDER_FLOATING;

use crate::{
   gpui::{
      self,
      RawAnyElement,
   },
   sret_wrap,
};

type IntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut Deferred) -> *mut RawAnyElement;

/// GPUI's `Deferred`: its child, always there until it is drawn, and its
/// priority.
#[repr(C)]
struct Deferred {
   child:    RawAnyElement,
   priority: usize,
}

struct Symbols {
   into_any: IntoAnyFn,
   vtables:  [usize; 2],
}

static SYMBOLS: OnceLock<Symbols> = OnceLock::new();
static ORIG: OnceLock<IntoAnyFn> = OnceLock::new();

thread_local! {
   /// The windows Discord drew since the page last drew its overlays. Its
   /// dialogs are drawn by a view of their own, after those.
   static WINDOWS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// What the page's last render of its overlays drew: [`FLOATS`] when Discord
/// drew one of its own over [`UNDER_FLOATING`], [`LIFTED`] when ours went there.
static DREW: AtomicU8 = AtomicU8::new(0);
const FLOATS: u8 = 1;
const LIFTED: u8 = 2;
/// Whether this build draws Settings and its like in the tree, where a lifted
/// window of the page would go over them.
static IN_TREE: AtomicBool = AtomicBool::new(false);
const HEALTH: &str = "windows_over_chat";

/// Finds how Discord boxes a `Deferred`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::DEFERRED.get(ix).and_then(|found| {
      let into_any = sret_wrap(found.into_any)?;
      // SAFETY: from `prepare`, before Discord's threads run, and the locator
      // checked that it takes a return slot and one pointer.
      if let Some(orig) = unsafe {
         crate::hook_sret::<IntoAnyFn>(
            image,
            found.into_any,
            boxing as *const () as usize,
            "windows over the page",
         )
      } {
         let _ = ORIG.set(orig);
      }
      Ok((into_any, found.vtables))
   });
   match found {
      Ok((into_any, vtables)) => {
         let _ = SYMBOLS.set(Symbols {
            // SAFETY: the locator checked that it takes a return slot and one
            // pointer.
            into_any: unsafe { std::mem::transmute::<usize, IntoAnyFn>(into_any) },
            vtables,
         });
         log::info!("desktop modal: drawing over the chat's bars with {into_any:#x}");
      },
      Err(err) => log::warn!("desktop modal: {err}, windows stay under the chat's bars and Discord's own windows"),
   }
}

/// Notes a window of Discord's as it is boxed.
unsafe extern "C" fn boxing(
   out: *mut RawAnyElement,
   deferred: *mut Deferred,
) -> *mut RawAnyElement {
   // SAFETY: the caller's `Deferred`, still its own.
   let priority = unsafe { (*deferred).priority };
   if is_window(priority) {
      // A thread that is ending draws nothing.
      let _ = WINDOWS.try_with(|windows| {
         let mut windows = windows.borrow_mut();
         if !windows.contains(&priority) {
            windows.push(priority);
         }
      });
   }
   // SAFETY: Discord's own arguments, passed on. The hook runs only once
   // `hook_sret` returned, and nothing draws before `install` is done.
   unsafe { (ORIG.wait())(out, deferred) }
}

/// Whether Discord gives `priority` to a window that opened: twice how many
/// did before it, over [`UNDER_FLOATING`]. What goes with a window, and what
/// goes where one would while none is open, gets the odd number after it.
const fn is_window(priority: usize) -> bool {
   const MORE_BANDS: usize = 0x800_0000;
   UNDER_FLOATING < priority && priority < MORE_BANDS && priority.is_multiple_of(2)
}

/// The priorities of Discord's windows drawn since this was last called, for
/// each time the page draws its overlays.
pub fn take_windows() -> Vec<usize> {
   WINDOWS.with(RefCell::take)
}

/// The priority of `element` when it is a `Deferred`, which keeps it `at` bytes
/// in.
///
/// # Safety
///
/// `element` is a live element of the frame being built.
unsafe fn priority(sym: &Symbols, at: usize, element: &RawAnyElement) -> Option<usize> {
   let [_, data, vtable, _] = crate::views::words(element);
   (data != 0 && sym.vtables.contains(&vtable)).then(|| {
      // SAFETY: the vtable says a `Deferred` is there, as `shape` saw it.
      unsafe {
         ptr::with_exposed_provenance::<u8>(data)
            .add(at)
            .cast::<usize>()
            .read_unaligned()
      }
   })
}

fn boxed(sym: &Symbols, child: RawAnyElement, priority: usize) -> RawAnyElement {
   let mut deferred = Deferred { child, priority };
   let mut out = MaybeUninit::<RawAnyElement>::uninit();
   // SAFETY: it takes the `Deferred` over and writes the whole element.
   unsafe {
      (sym.into_any)(out.as_mut_ptr(), &raw mut deferred);
      out.assume_init()
   }
}

/// Where a boxed `Deferred` keeps its priority, right after its child, read off
/// one built here. `None` when that is not there, and nothing is lifted then.
fn shape(sym: &Symbols) -> Option<usize> {
   static SHAPE: OnceLock<Option<usize>> = OnceLock::new();
   *SHAPE.get_or_init(|| {
      let child = gpui::raw_div().and_then(gpui::div_any)?;
      let inner = crate::views::words(&child);
      let element = boxed(sym, child, UNDER_FLOATING);
      let [_, data, vtable, _] = crate::views::words(&element);
      let found = (data != 0 && sym.vtables.contains(&vtable))
         .then(|| {
            // SAFETY: an element vtable's second word is the size of what the
            // element's data holds.
            let seen = unsafe {
               let size = ptr::with_exposed_provenance::<usize>(vtable).add(1).read();
               std::slice::from_raw_parts(
                  ptr::with_exposed_provenance::<MaybeUninit<usize>>(data),
                  size / size_of::<usize>(),
               )
            };
            find(seen, inner)
         })
         .flatten();
      if found.is_none() {
         failed("a deferred element looks different");
      }
      found
   })
}

/// The byte offset of the priority after the child whose words are `inner`.
fn find(seen: &[MaybeUninit<usize>], inner: [usize; 4]) -> Option<usize> {
   let wanted = [inner[0], inner[1], inner[2], inner[3], UNDER_FLOATING];
   let at = seen.windows(wanted.len()).position(|words| {
      words
         .iter()
         .zip(wanted)
         // SAFETY: plain words of a live allocation; padding reads as any value.
         .all(|(word, wanted)| unsafe { word.assume_init_read() } == wanted)
   })?;
   Some((at + inner.len()) * size_of::<usize>())
}

/// Records at run time that windows stay under the chat's bars.
fn failed(why: &str) {
   crate::health::record(
      HEALTH,
      crate::health::Kind::Feature,
      Err(format!("{why}, windows stay under the chat's bars and Discord's own windows")),
   );
}

/// Called with what Discord drew over the page, before anything of ours. The
/// priorities of its floating ones.
///
/// # Safety
///
/// `drawn` holds live elements of the frame being built.
pub unsafe fn start(drawn: &[RawAnyElement]) -> Vec<usize> {
   let mut floats = Vec::new();
   if let Some(sym) = SYMBOLS.get()
      && let Some(at) = shape(sym)
   {
      floats.extend(
         drawn
            .iter()
            // SAFETY: the caller's guarantee, at the offset read off this build.
            .filter_map(|element| unsafe { priority(sym, at, element) })
            .filter(|own| *own > UNDER_FLOATING),
      );
   }
   DREW.store(if floats.is_empty() { 0 } else { FLOATS }, Ordering::Release);
   floats
}

/// Whether [`overlay`] can draw over everything else.
pub fn ready() -> bool {
   SYMBOLS.get().is_some()
}

/// `element`, one of the page's overlays, over the page's bars, or as it was
/// where this build can't have it there. Ones lifted keep the order they are
/// drawn in. A `priority` from [`crate::stacking`] puts it over a window of
/// Discord's.
pub fn overlay(element: RawAnyElement, priority: Option<usize>) -> RawAnyElement {
   let Some(sym) = SYMBOLS.get() else {
      return element;
   };
   if shape(sym).is_none() {
      return element;
   }
   if let Some(priority) = priority {
      return boxed(sym, element, priority);
   }
   if IN_TREE.load(Ordering::Acquire) || !crate::modal::sees_layers() {
      return element;
   }
   DREW.fetch_or(LIFTED, Ordering::AcqRel);
   boxed(sym, element, UNDER_FLOATING)
}

/// Called when a layer like Settings renders over the page, `open` when it drew
/// anything. Discord draws those among the page's overlays, higher than ours
/// go. A build that doesn't gets the overlays drawn again in the tree, and from
/// then on.
pub fn layer_drew(open: bool) {
   if open && covers(DREW.load(Ordering::Acquire)) && !IN_TREE.swap(true, Ordering::AcqRel) {
      failed("Discord draws Settings in the page");
      crate::modal::refresh_overlays();
   }
}

/// Whether ours were lifted over a page Discord itself drew nothing as high on.
const fn covers(drew: u8) -> bool {
   drew & (FLOATS | LIFTED) == LIFTED
}

#[cfg(test)]
mod tests {
   use std::mem::MaybeUninit;

   use super::{
      FLOATS,
      LIFTED,
      UNDER_FLOATING,
      covers,
      find,
      is_window,
   };

   /// As 2.0.101652 gives them.
   #[test]
   fn a_window_is_told_from_what_goes_with_it() {
      for window in [0x408, 0x40A, 0x412] {
         assert!(is_window(window), "{window:#x}");
      }
      for other in [UNDER_FLOATING, 0x405, 0x413, 0x1000_0800, 0x2000_0001, 0x4000_0006] {
         assert!(!is_window(other), "{other:#x}");
      }
   }

   #[test]
   fn finds_the_priority_right_after_the_child() {
      let words = |words: &[usize]| {
         words
            .iter()
            .copied()
            .map(MaybeUninit::new)
            .collect::<Vec<_>>()
      };
      let child = [7, 8, 9, 0];
      assert_eq!(
         find(&words(&[1, 7, 8, 9, 0, UNDER_FLOATING, 3]), child),
         Some(40)
      );
      assert_eq!(
         find(&words(&[1, 7, 8, 9, 0, 5, UNDER_FLOATING]), child),
         None
      );
      assert_eq!(find(&words(&[7, 8, 9, 0]), child), None);
   }

   #[test]
   fn ours_cover_a_layer_only_where_nothing_floats() {
      assert!(covers(LIFTED));
      assert!(!covers(LIFTED | FLOATS));
      assert!(!covers(FLOATS));
      assert!(!covers(0));
   }
}
