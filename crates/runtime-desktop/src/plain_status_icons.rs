//! Draws every status as the filled circle of the online one, for the
//! `plain-status-icons` tweak ([`phoenix_sigs::locate::plain_status_icons`]).
//!
//! Avatars fill a mask of the status' shape with its color, so what makes the
//! mask is asked for the online one ([`mask`]). The way an avatar draws from one
//! status to the next is worked out in another function, which is patched. What
//! else shows a status draws one of Mana's five status icons, a picture that
//! takes its color from who draws it, so it is handed the online one instead: by
//! `Svg::path` ([`shown`]), and as an icon is painted ([`painted`]), which is
//! all that Mana's own icon element goes through and needs the paint hooks of
//! [`crate::elements`].

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   atomic::{
      AtomicBool,
      AtomicUsize,
      Ordering,
   },
};

#[cfg(x86_desktop)]
use phoenix_sigs::locate::{
   CodePatch,
   apply_all,
};
use phoenix_hook::image::Image;
use phoenix_sigs::locate::plain_status_icons;

use crate::patch_hold::PatchHold;

const ONLINE: &str = "mana/status-online.svg";
/// Online among Discord's statuses, before idle, do not disturb, streaming and
/// offline.
const ONLINE_STATUS: u8 = 0;
const OFFLINE: u8 = 4;

/// `fn(out, status, width, is_mobile) -> out`, from
/// [`plain_status_icons::status_mask`]. Only the last one's low byte is set.
type MaskFn = unsafe extern "C" fn(*mut u8, u8, f32, u8) -> *mut u8;

static PATCH: PatchHold = PatchHold::new("status shapes");
static ORIG_MASK: OnceLock<MaskFn> = OnceLock::new();
/// `fn(out, &size, status, is_mobile, is_typing) -> out`, the shape between two
/// statuses.
#[cfg(x86_desktop)]
type ChangeFn = unsafe extern "C" fn(*mut u8, *const f32, u8, u8, u8) -> *mut u8;
#[cfg(x86_desktop)]
static ORIG_CHANGE: OnceLock<ChangeFn> = OnceLock::new();
/// What keeps the phone to online people, for `color-mobile-status`.
#[cfg(x86_desktop)]
static PHONES: OnceLock<Vec<CodePatch>> = OnceLock::new();
/// Plugins holding `color-mobile-status`.
static PHONE_HOLDERS: Mutex<usize> = Mutex::new(0);
static PHONE_HELD: AtomicBool = AtomicBool::new(false);
/// Plugins holding the tweak.
static HOLDERS: Mutex<usize> = Mutex::new(0);
static HELD: AtomicBool = AtomicBool::new(false);

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("plain_status_icons::status_mask", || {
      plain_status_icons::status_mask(ix)
   }) {
      // SAFETY: from `prepare`, before Discord's threads run, and the locator
      // checked that the function takes `MaskFn`'s arguments.
      Ok(func) => {
         if let Some(orig) = unsafe {
            crate::hook_sret::<MaskFn>(image, func, mask as *const () as usize, "status mask")
         } {
            let _ = ORIG_MASK.set(orig);
         }
      },
      Err(err) => log::warn!("status mask: {err}, avatars keep the shapes of their statuses"),
   }
   PATCH.install(crate::located::get("plain_status_icons::online_shape", || {
      plain_status_icons::online_shape(ix)
   }));
   #[cfg(x86_desktop)]
   install_phone(image, ix);
}

#[cfg(x86_desktop)]
fn install_phone(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::get("plain_status_icons::phone_status", || {
      plain_status_icons::phone_status(ix)
   });
   let outcome = found.and_then(|found| {
      // SAFETY: from `prepare`, before Discord's threads run, and the locator
      // checked the function's arguments.
      let orig = unsafe {
         crate::hook_sret::<ChangeFn>(
            image,
            found.change,
            change as *const () as usize,
            "changing status",
         )
      }
      .ok_or("the shape of a changing status is not hookable")?;
      let _ = ORIG_CHANGE.set(orig);
      if ORIG_MASK.get().is_none() {
         return Err("the status mask is not hooked".to_owned());
      }
      let _ = PHONES.set(found.patches);
      Ok(())
   });
   crate::health::record("phone_status_color", crate::health::Kind::Feature, outcome);
}

/// Has idle people and those on do not disturb keep the phone while they are
/// on one. False where this build's checks were not found.
#[cfg(x86_desktop)]
pub fn acquire_phones() -> bool {
   let Some(patches) = PHONES.get() else {
      return false;
   };
   let mut holders = PHONE_HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   if *holders == 0 && !write_phones(patches, true) {
      write_phones(patches, false);
      return false;
   }
   *holders += 1;
   PHONE_HELD.store(true, Ordering::Release);
   drop(holders);
   crate::mana_theme::repaint();
   true
}

#[cfg(not(x86_desktop))]
pub const fn acquire_phones() -> bool {
   false
}

/// Drops a hold [`acquire_phones`] took.
pub fn release_phones() {
   let mut holders = PHONE_HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   *holders = holders.saturating_sub(1);
   if *holders == 0 {
      PHONE_HELD.store(false, Ordering::Release);
      #[cfg(x86_desktop)]
      if let Some(patches) = PHONES.get() {
         write_phones(patches, false);
      }
   }
   drop(holders);
   crate::mana_theme::repaint();
}

#[cfg(x86_desktop)]
fn write_phones(patches: &[CodePatch], on: bool) -> bool {
   let Some(state) = phoenix_runtime::state() else {
      return false;
   };
   // SAFETY: each patch is one byte, and between the two of the check a
   // status is compared for equal with 3 or for under 0, which no phone passes.
   unsafe { apply_all(&state.image, patches, on) }
      .inspect_err(|err| log::error!("phone status: {err}"))
      .is_ok()
}

/// Asks for the online shape, which the phone hangs on, for anyone drawn as
/// one.
#[cfg(x86_desktop)]
unsafe extern "C" fn change(
   out: *mut u8,
   size: *const f32,
   status: u8,
   is_mobile: u8,
   is_typing: u8,
) -> *mut u8 {
   let Some(orig) = ORIG_CHANGE.get().copied() else {
      return out;
   };
   let phone = PHONE_HELD.load(Ordering::Acquire);
   let (status, is_mobile) = drawn_as(held(), phone, status, is_mobile);
   // SAFETY: Discord's own arguments, the status one it has.
   unsafe { orig(out, size, status, is_mobile, is_typing) }
}

pub fn acquire() -> bool {
   // Without the patch only the moment a status changes keeps its shapes.
   let held = PATCH.acquire() || ORIG_MASK.get().is_some();
   if held {
      hold(|holders| holders + 1);
   }
   held
}

pub fn release() {
   PATCH.release();
   hold(|holders| holders.saturating_sub(1));
}

fn hold(change: impl FnOnce(usize) -> usize) {
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   *holders = change(*holders);
   HELD.store(*holders > 0, Ordering::Release);
   drop(holders);
   crate::mana_theme::repaint();
}

pub fn held() -> bool {
   HELD.load(Ordering::Acquire)
}

/// Makes every status' mask that of the online one while the tweak is held. A
/// phone stays one where its status is online, or everywhere with
/// `color-mobile-status`.
unsafe extern "C" fn mask(out: *mut u8, status: u8, width: f32, is_mobile: u8) -> *mut u8 {
   let Some(orig) = ORIG_MASK.get().copied() else {
      return out;
   };
   let phone = PHONE_HELD.load(Ordering::Acquire);
   let (status, is_mobile) = drawn_as(held(), phone, status, is_mobile);
   // SAFETY: Discord's own arguments, the status one it has.
   unsafe { orig(out, status, width, is_mobile) }
}

/// The status and whether it is on a phone, whose shape is drawn for `status`.
const fn drawn_as(plain: bool, phone: bool, status: u8, is_mobile: u8) -> (u8, u8) {
   if phone && is_mobile & 1 != 0 && status != OFFLINE {
      (ONLINE_STATUS, is_mobile)
   } else if plain && status != ONLINE_STATUS {
      (ONLINE_STATUS, 0)
   } else {
      (status, is_mobile)
   }
}

/// The asset to draw for the status icon at `path` while the tweak is held.
pub fn shown(path: &str) -> Option<&'static str> {
   (held() && shaped(path.as_bytes())).then_some(ONLINE)
}

/// Whether `path` is the icon of a status with a shape of its own.
fn shaped(path: &[u8]) -> bool {
   path
      .strip_prefix(b"mana/status-")
      .and_then(|rest| rest.strip_suffix(b".svg"))
      .is_some_and(|status| matches!(status, b"idle" | b"dnd" | b"streaming" | b"offline"))
}

/// GPUI's `SharedString`, the `SmolStr` of its `smol_str`: up to 23 bytes of
/// text are kept in it after their length. A longer text is elsewhere, its
/// pointer and length in the second and third word, after a tag that says
/// whether it is static or in an `Arc<str>`.
#[derive(Clone, Copy)]
#[repr(C, align(8))]
pub struct Text([u8; 24]);

const STATIC: u8 = 24;
const SHARED: u8 = 25;
/// The strong and the weak count before the text of an `Arc<str>`.
const COUNTS: usize = 16;

impl Text {
   pub const EMPTY: Self = Self([0; 24]);

   const fn inline(text: &str) -> Self {
      let mut bytes = [0; 24];
      #[expect(clippy::cast_possible_truncation, reason = "at most 23 bytes fit below")]
      let len = text.len() as u8;
      bytes[0] = len;
      let (_, rest) = bytes.split_at_mut(1);
      let (place, _) = rest.split_at_mut(text.len());
      place.copy_from_slice(text.as_bytes());
      Self(bytes)
   }

   fn word(&self, at: usize) -> usize {
      let mut word = [0; size_of::<usize>()];
      word.copy_from_slice(&self.0[at..at + size_of::<usize>()]);
      usize::from_ne_bytes(word)
   }

   /// The text, `None` where it is longer than a status icon's path.
   ///
   /// # Safety
   /// A live string, which outlives what is returned.
   unsafe fn read(&self) -> Option<&[u8]> {
      /// Longer than any status icon's path.
      const LONGEST: usize = 32;
      let (at, len) = (self.word(8), self.word(16));
      let at = match self.0[0] {
         len @ 0..STATIC => return Some(&self.0[1..=usize::from(len)]),
         _ if at == 0 || len > LONGEST => return None,
         STATIC => at,
         SHARED => at + COUNTS,
         _ => return None,
      };
      // SAFETY: the caller's string keeps its text there.
      Some(unsafe { std::slice::from_raw_parts(at as *const u8, len) })
   }
}

/// The path to paint instead of the status icon's at `path` while the tweak is
/// held. The path it replaces is dropped, as the function it was for would
/// have.
///
/// # Safety
/// `path` is null or points to a live `SharedString` its reader takes over.
pub unsafe fn painted(path: *mut Text) -> Option<Text> {
   if !held() || path.is_null() {
      return None;
   }
   // SAFETY: the caller's string, which is not null.
   unsafe { swapped(path) }
}

/// # Safety
/// As [`painted`], and `path` is not null.
unsafe fn swapped(path: *mut Text) -> Option<Text> {
   // SAFETY: the caller's string.
   let text = unsafe { path.read() };
   // SAFETY: as above.
   if !unsafe { text.read() }.is_some_and(shaped) {
      return None;
   }
   if text.0[0] == SHARED {
      // SAFETY: an `Arc` starts with its strong count, and `path` holds one.
      let strong = unsafe { &*(text.word(8) as *const AtomicUsize) };
      // The last one would have to free the text too. An icon keeps its path
      // while it paints, so this never is.
      strong
         .try_update(Ordering::Release, Ordering::Relaxed, |count| {
            (count > 1).then(|| count - 1)
         })
         .ok()?;
   }
   Some(Text::inline(ONLINE))
}

#[cfg(test)]
mod tests {
   use std::sync::Arc;

   use super::*;

   fn elsewhere(tag: u8, at: usize, len: usize) -> Text {
      let mut text = Text::EMPTY;
      text.0[0] = tag;
      text.0[8..16].copy_from_slice(&at.to_ne_bytes());
      text.0[16..].copy_from_slice(&len.to_ne_bytes());
      text
   }

   fn shape(mut text: Text) -> Option<Vec<u8>> {
      // SAFETY: the tests' own strings.
      unsafe { swapped(&raw mut text) }.map(|text| {
         // SAFETY: as above.
         unsafe { text.read() }.expect("a path").to_vec()
      })
   }

   #[test]
   fn a_status_is_a_circle_unless_it_is_online_on_a_phone() {
      for status in 1..5 {
         assert_eq!(drawn_as(true, false, status, 1), (ONLINE_STATUS, 0));
         assert_eq!(drawn_as(false, false, status, 1), (status, 1));
      }
      assert_eq!(drawn_as(true, false, ONLINE_STATUS, 1), (ONLINE_STATUS, 1));
   }

   #[test]
   fn a_phone_stays_one_whatever_its_status() {
      for status in 0..OFFLINE {
         assert_eq!(drawn_as(false, true, status, 1), (ONLINE_STATUS, 1));
         assert_eq!(drawn_as(true, true, status, 1), (ONLINE_STATUS, 1));
         assert_eq!(drawn_as(false, true, status, 0), (status, 0));
      }
      assert_eq!(drawn_as(false, true, OFFLINE, 1), (OFFLINE, 1));
   }

   #[test]
   fn only_the_other_statuses_take_the_online_icon() {
      for status in ["idle", "dnd", "streaming", "offline"] {
         assert!(shaped(format!("mana/status-{status}.svg").as_bytes()), "{status}");
      }
      for path in [ONLINE, "mana/status-online-mobile.svg", "icons/status-idle.svg", "mana/status-idle"] {
         assert!(!shaped(path.as_bytes()), "{path}");
      }
   }

   #[test]
   fn a_painted_status_takes_the_online_icon() {
      const STREAMING: &str = "mana/status-streaming.svg";
      let online = Some(ONLINE.as_bytes().to_vec());
      for path in ["mana/status-idle.svg", "mana/status-dnd.svg", "mana/status-offline.svg"] {
         assert_eq!(shape(Text::inline(path)), online, "{path}");
      }
      assert_eq!(shape(Text::inline("icons/Star.svg")), None);
      assert_eq!(shape(Text::EMPTY), None);
      assert_eq!(shape(elsewhere(0xFF, 8, 25)), None);
      assert_eq!(shape(elsewhere(STATIC, 8, 4096)), None);
      assert_eq!(shape(elsewhere(STATIC, STREAMING.as_ptr() as usize, STREAMING.len())), online);

      // One reference is the call's, which the swap drops in its place.
      let icon: Arc<str> = STREAMING.into();
      let counts = Arc::into_raw(Arc::clone(&icon)).cast::<u8>() as usize - COUNTS;
      assert_eq!(shape(elsewhere(SHARED, counts, STREAMING.len())), online);
      assert_eq!(Arc::strong_count(&icon), 1);
      assert_eq!(shape(elsewhere(SHARED, counts, STREAMING.len())), None, "the last one stays");
      assert_eq!(Arc::strong_count(&icon), 1);
   }
}
