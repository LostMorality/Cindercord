//! Presses on the badges beside a profile's name, `pressed` with `what:
//! "badge"`.
//!
//! Discord turns a profile's badges into items, each with a closure a press
//! runs. The detour on the function that does it puts one of this module's in
//! place of Discord's vtable, so the closure stays Discord's to free, and
//! remembers whose badge it is by the closure's address until Discord drops
//! it, however often other windows draw their own. A listener that names
//! badges in its options takes their presses over.

use std::{
   cell::Cell,
   collections::BTreeMap,
   ffi::c_void,
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   sync::{
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::Surface;
use phoenix_sigs::locate::profile_badges::ProfileBadges;
use serde::Deserialize;

use crate::{
   gpui::{
      self,
      RcFnVtbl,
      RcInner,
   },
   members::MIN_SNOWFLAKE,
   profile::{
      PRESSED,
      emit_pressed,
   },
   surfaces,
};

type RowFn = unsafe extern "C" fn(
   *mut c_void,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
) -> *mut c_void;
type PressFn = unsafe extern "C" fn(*const c_void, usize, usize, usize);
type DropFn = unsafe extern "C-unwind" fn(*mut c_void);

/// More badges than any profile has, past which the list is not one.
const MOST_BADGES: usize = 256;
const LONGEST_ID: usize = 256;
/// Kinds of press Discord has, each with a vtable of its own, with room for
/// more.
const KINDS: usize = 16;

static AT: OnceLock<ProfileBadges> = OnceLock::new();
static ROW: OnceLock<RowFn> = OnceLock::new();
static COLLECT: OnceLock<RowFn> = OnceLock::new();
/// The badges whose presses are known, by the address of the closure the item
/// holds, each until that is dropped.
static PRESSES: Mutex<BTreeMap<usize, Press>> = Mutex::new(BTreeMap::new());
/// A vtable of Discord's and the copy that takes its place.
struct Copied {
   from:  usize,
   press: PressFn,
   drop:  Option<DropFn>,
   /// Runs [`pressed`] ahead of `press`, and [`forget`] ahead of `drop`.
   copy:  RcFnVtbl,
}

static VTABLES: [OnceLock<Copied>; KINDS] = [const { OnceLock::new() }; KINDS];
static OWN_VTABLE: RcFnVtbl = RcFnVtbl {
   drop_in_place: own_dropped as *const c_void,
   ..RcFnVtbl::for_u64(own_pressed as *const c_void)
};

thread_local! {
   /// Whose badges are being drawn on this thread, 0 outside of a row.
   static USER: Cell<u64> = const { Cell::new(0) };
}

struct Press {
   badge: String,
   user:  u64,
}

/// `pressed` options.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Options {
   badges: Vec<String>,
}

/// The badges `options` takes over from Discord.
fn named(options: &str) -> Vec<String> {
   serde_json::from_str::<Option<Options>>(options)
      .ok()
      .flatten()
      .unwrap_or_default()
      .badges
}

/// Whether this build reports the presses.
pub fn hooked() -> bool {
   COLLECT.get().is_some()
}

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::PROFILE_BADGES.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile badges: {err}, their presses are not reported");
         return;
      },
   };
   let (row, collect) = (found.row, found.collect);
   let _ = AT.set(found);
   // SAFETY: runs from `prepare` before Discord threads execute; `sigs`
   // checked each function takes no more than its detour passes on.
   unsafe {
      let Some(original) = crate::hook_sret::<RowFn>(
         image,
         row,
         row_detour as *const () as usize,
         "profile badges: row",
      ) else {
         return;
      };
      let _ = ROW.set(original);
      if let Some(original) = crate::hook_sret::<RowFn>(
         image,
         collect,
         collect_detour as *const () as usize,
         "profile badges: items",
      ) {
         let _ = COLLECT.set(original);
         log::info!("profile badges: row @ {row:#x}, items @ {collect:#x}");
      }
   }
}

unsafe extern "C" fn row_detour(
   out: *mut c_void,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   props: usize,
   a6: usize,
   a7: usize,
   a8: usize,
   a9: usize,
   a10: usize,
   a11: usize,
) -> *mut c_void {
   let user = AT.get().filter(|_| props >= 0x1_0000).map_or(0, |at| {
      // SAFETY: Discord's row reads its user from the same field of the same
      // argument as it opens.
      unsafe { std::ptr::with_exposed_provenance::<u64>(props + at.user).read_unaligned() }
   });
   let before = USER.with(|cell| cell.replace(user));
   // SAFETY: forwards every argument to Discord's function.
   let returned = unsafe { ROW.wait()(out, a1, a2, a3, a4, props, a6, a7, a8, a9, a10, a11) };
   USER.with(|cell| cell.set(before));
   returned
}

unsafe extern "C" fn collect_detour(
   out: *mut c_void,
   badges: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
   a8: usize,
   a9: usize,
   a10: usize,
   a11: usize,
) -> *mut c_void {
   let user = USER.with(Cell::get);
   let ids = (user >= MIN_SNOWFLAKE && surfaces::any(Surface::Profile, PRESSED))
      .then(|| {
         catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Discord's own argument, not used up yet.
            unsafe { ids(badges as *const [usize; 2], AT.wait().badge) }
         }))
      })
      .and_then(Result::ok)
      .flatten();
   // SAFETY: forwards every argument to Discord's function.
   let returned =
      unsafe { COLLECT.wait()(out, badges, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
   if let Some(ids) = ids {
      let _ = catch_unwind(AssertUnwindSafe(|| {
         // SAFETY: `out` is the `Vec` Discord just filled.
         unsafe { watch(out.cast(), ids, user) };
      }));
   }
   returned
}

/// The ids of the badges from `ends[0]` up to `ends[1]`, `size` bytes each.
///
/// # Safety
///
/// `ends` points to the two ends of a live slice of badges, each of which
/// starts with a `String`.
unsafe fn ids(ends: *const [usize; 2], size: usize) -> Option<Vec<String>> {
   // SAFETY: the caller's guarantee.
   let [first, end] = unsafe { *ends };
   let bytes = end.checked_sub(first)?;
   if first == 0 || !bytes.is_multiple_of(size) || bytes / size > MOST_BADGES {
      return None;
   }
   (first..end)
      .step_by(size)
      .map(|badge| {
         // SAFETY: as above; a `String` is its capacity, address and length.
         let [_, text, len] = unsafe { *(badge as *const [usize; 3]) };
         if text == 0 || len > LONGEST_ID {
            return None;
         }
         // SAFETY: as above.
         let text = unsafe { std::slice::from_raw_parts(text as *const u8, len) };
         std::str::from_utf8(text).ok().map(str::to_owned)
      })
      .collect()
}

/// Watches the presses of `items`, made one by one from the badges `ids`.
///
/// # Safety
///
/// `items` is a live `Vec` of items as [`ProfileBadges`] describes them.
unsafe fn watch(items: *const [usize; 3], ids: Vec<String>, user: u64) {
   let at = AT.wait();
   // SAFETY: the caller's guarantee; a `Vec` is its capacity, address and
   // length.
   let [_, first, len] = unsafe { *items };
   if len != ids.len() {
      return;
   }
   let taken = taken();
   for (index, badge) in ids.into_iter().enumerate() {
      let press = (first + index * at.item + at.click) as *mut [usize; 2];
      // SAFETY: the item's `Option<Rc<dyn Fn>>`, null for none.
      let [rc, vtable] = unsafe { *press };
      let watched = if rc == 0 {
         taken
            .contains(&badge)
            .then(|| gpui::alloc_rc_u64(0))
            .flatten()
            .map(|rc| (rc as usize, &raw const OWN_VTABLE))
      } else {
         // SAFETY: the vtable of the closure the item holds.
         unsafe { watched(vtable) }.map(|vtable| (rc, vtable))
      };
      let Some((rc, vtable)) = watched else {
         continue;
      };
      remember(rc + RcInner::VALUE, Press { badge, user });
      // SAFETY: as above; the item is not drawn yet.
      unsafe { *press = [rc, vtable as usize] };
   }
}

fn presses() -> MutexGuard<'static, BTreeMap<usize, Press>> {
   PRESSES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn remember(closure: usize, press: Press) {
   presses().insert(closure, press);
}

fn forget(closure: usize) {
   presses().remove(&closure);
}

/// Every badge a listener takes over.
fn taken() -> Vec<String> {
   surfaces::of(Surface::Profile, PRESSED)
      .iter()
      .flat_map(|listener| named(&listener.options))
      .collect()
}

/// The copy of Discord's `vtable` that reports the press, made when it is
/// first seen. `None` for one whose value does not start at [`RcInner::VALUE`], and past
/// [`KINDS`].
///
/// # Safety
///
/// `vtable` is a `dyn Fn` vtable of Discord's.
unsafe fn watched(vtable: usize) -> Option<*const RcFnVtbl> {
   let calls = &const { calls() };
   for (slot, (call, dropped)) in VTABLES.iter().zip(calls) {
      let Copied { from, copy, .. } = slot.get_or_init(|| {
         // SAFETY: the caller's guarantee: six words that live as long as
         // Discord does, the last the closure's press.
         let [drop, size, align, once, mutable, press] =
            unsafe { *(vtable as *const [usize; 6]) };
         Copied {
            from:  vtable,
            // SAFETY: as above.
            press: unsafe { std::mem::transmute::<usize, PressFn>(press) },
            // SAFETY: as above, null where there is nothing to drop.
            drop:  unsafe { std::mem::transmute::<usize, Option<DropFn>>(drop) },
            copy:  RcFnVtbl {
               drop_in_place: *dropped as *const c_void,
               size,
               align,
               call_once: once as *const c_void,
               call_mut: mutable as *const c_void,
               call: *call as *const c_void,
               extra: std::ptr::null(),
            },
         }
      });
      if *from == vtable {
         return (copy.align <= RcInner::VALUE).then_some(copy);
      }
   }
   None
}

/// One [`native_pressed`] and [`native_dropped`] per slot of [`VTABLES`], which
/// a call alone can't tell apart.
const fn calls() -> [(PressFn, DropFn); KINDS] {
   [
      (native_pressed::<0>, native_dropped::<0>),
      (native_pressed::<1>, native_dropped::<1>),
      (native_pressed::<2>, native_dropped::<2>),
      (native_pressed::<3>, native_dropped::<3>),
      (native_pressed::<4>, native_dropped::<4>),
      (native_pressed::<5>, native_dropped::<5>),
      (native_pressed::<6>, native_dropped::<6>),
      (native_pressed::<7>, native_dropped::<7>),
      (native_pressed::<8>, native_dropped::<8>),
      (native_pressed::<9>, native_dropped::<9>),
      (native_pressed::<10>, native_dropped::<10>),
      (native_pressed::<11>, native_dropped::<11>),
      (native_pressed::<12>, native_dropped::<12>),
      (native_pressed::<13>, native_dropped::<13>),
      (native_pressed::<14>, native_dropped::<14>),
      (native_pressed::<15>, native_dropped::<15>),
   ]
}

unsafe extern "C" fn native_pressed<const SLOT: usize>(
   closure: *const c_void,
   a1: usize,
   a2: usize,
   a3: usize,
) {
   if catch_unwind(|| pressed(closure.addr())).unwrap_or(false) {
      return;
   }
   if let Some(Copied { press, .. }) = VTABLES[SLOT].get() {
      // SAFETY: the press of the vtable this one was copied from, whose
      // closure `closure` is.
      unsafe { press(closure, a1, a2, a3) };
   }
}

unsafe extern "C-unwind" fn native_dropped<const SLOT: usize>(closure: *mut c_void) {
   let _ = catch_unwind(|| forget(closure.addr()));
   if let Some(Copied {
      drop: Some(drop), ..
   }) = VTABLES[SLOT].get()
   {
      // SAFETY: the drop of the vtable this one was copied from, whose closure
      // `closure` is, called once in its place.
      unsafe { drop(closure) };
   }
}

unsafe extern "C-unwind" fn own_dropped(closure: *mut c_void) {
   let _ = catch_unwind(|| forget(closure.addr()));
}

unsafe extern "C" fn own_pressed(closure: *const c_void, _a1: usize, _a2: usize, _a3: usize) {
   let _ = catch_unwind(|| pressed(closure.addr()));
}

/// Reports the press of `closure`'s badge, answering whether a listener takes
/// it over.
fn pressed(closure: usize) -> bool {
   let held = presses()
      .get(&closure)
      .map(|press| (press.badge.clone(), press.user));
   let Some((badge, user)) = held else {
      return false;
   };
   let taken = taken().contains(&badge);
   emit_pressed("badge", &badge, user);
   taken
}

#[cfg(test)]
mod tests {
   use std::sync::atomic::{
      AtomicUsize,
      Ordering,
   };

   use super::*;

   #[test]
   fn badges_are_read_by_their_ids() {
      let (one, two) = ("premium", "2100000003");
      let badge = |id: &str| [id.len(), id.as_ptr().expose_provenance(), id.len(), 0];
      let list = [badge(one), badge(two)];
      let first = list.as_ptr().expose_provenance();
      let size = size_of_val(&list[0]);
      // SAFETY: `list` is a live slice laid out as `ids` reads it.
      unsafe {
         let all = [first, first + size * 2];
         assert_eq!(ids(&raw const all, size), Some(vec![one.to_owned(), two.to_owned()]));
         assert_eq!(ids(&raw const all, size + 8), None);
         let none = [first, first];
         assert_eq!(ids(&raw const none, size), Some(Vec::new()));
         let backwards = [first + size, first];
         assert_eq!(ids(&raw const backwards, size), None);
      }
   }

   #[test]
   fn options_name_badges() {
      assert_eq!(named(r#"{"badges":["1","2"]}"#), ["1", "2"]);
      for none in ["null", "{}", "["] {
         assert_eq!(named(none).len(), 0, "{none}");
      }
   }

   fn badge(closure: usize) -> Option<String> {
      presses().get(&closure).map(|press| press.badge.clone())
   }

   fn press(badge: &str) -> Press {
      Press {
         badge: badge.to_owned(),
         user:  MIN_SNOWFLAKE,
      }
   }

   /// One window may draw its badges any number of times while another keeps
   /// the ones it drew once.
   #[test]
   fn a_badge_is_known_until_its_closure_is_dropped() {
      remember(0x1000, press("old"));
      remember(0x1000, press("kept"));
      for closure in 0x1001..0x1801 {
         remember(closure, press("other"));
      }
      assert_eq!(badge(0x1000).as_deref(), Some("kept"));
      for closure in 0x1000..0x1801 {
         forget(closure);
      }
      assert_eq!(badge(0x1000), None);
      assert_eq!(badge(0x1800), None);
   }

   #[test]
   fn a_copied_vtable_keeps_all_but_the_press_and_the_drop() {
      static DROPPED: AtomicUsize = AtomicUsize::new(0);

      unsafe extern "C" fn nothing(_: *const c_void, _: usize, _: usize, _: usize) {}
      unsafe extern "C-unwind" fn dropping(closure: *mut c_void) {
         DROPPED.store(closure.addr(), Ordering::Relaxed);
      }
      let of = |drop: usize| {
         let vtable: &'static [usize; 6] =
            Box::leak(Box::new([drop, 40, 8, 5, 6, nothing as *const () as usize]));
         let from = vtable.as_ptr().expose_provenance();
         // SAFETY: `vtable` is laid out as one and lives on.
         let copy = unsafe { watched(from) }.expect("a free slot");
         // SAFETY: as above.
         assert_eq!(unsafe { watched(from) }, Some(copy));
         // SAFETY: the copy lives in a static.
         let copy = unsafe { &*copy };
         assert_eq!((copy.size, copy.align), (40, 8));
         assert_ne!(copy.call.addr(), nothing as *const () as usize);
         copy
      };
      let drop = |copy: &RcFnVtbl, closure: usize| {
         remember(closure, press("mine"));
         // SAFETY: the copy's own drop, whose argument is only an address here.
         unsafe {
            std::mem::transmute::<*const c_void, DropFn>(copy.drop_in_place)(
               std::ptr::without_provenance_mut(closure),
            );
         }
         assert_eq!(badge(closure), None);
      };
      drop(of(dropping as *const () as usize), 0x3000);
      assert_eq!(DROPPED.load(Ordering::Relaxed), 0x3000);
      // One with nothing to drop.
      drop(of(0), 0x3008);
      assert_eq!(DROPPED.load(Ordering::Relaxed), 0x3000);
   }
}
