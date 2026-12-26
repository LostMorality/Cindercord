//! Dates in the language and clock of the Discord account, written by
//! Discord's own formatter of `<t:..>` timestamps.
//!
//! Every message Discord lays out asks that formatter for its tooltip, with
//! the account's language and hour cycle. A detour keeps a copy of both, so
//! markup drawn elsewhere can ask the same way, with the time zone given as a
//! fixed offset instead of Discord's own zone.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
};

use phoenix_hook::image::Image;
use phoenix_runtime::markup::{
   TimeStyle,
   local_offset,
};
use phoenix_sigs::locate::date_format;

/// `format(out, secs, style, now, &at) -> out`.
type FormatFn = unsafe extern "C" fn(*mut u8, i64, u32, i64, *const At) -> *mut u8;

/// What the formatter reads through its last argument.
#[repr(C)]
struct At {
   zone:  *const u64,
   text:  *const u8,
   len:   usize,
   cycle: u8,
}

const _: () = {
   assert!(std::mem::offset_of!(At, text) == date_format::LANGUAGE.unsigned_abs());
   assert!(std::mem::offset_of!(At, cycle) == date_format::CYCLE.unsigned_abs());
};

/// The account's language tag, like `en-US`, and its hour cycle.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Spoken {
   tag:   [u8; Self::MOST],
   len:   usize,
   cycle: u8,
}

impl Spoken {
   /// The longest language tag Discord has is `es-419`.
   const MOST: usize = 16;

   fn of(tag: &[u8], cycle: u8) -> Option<Self> {
      let plain = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'-';
      if tag.is_empty() || tag.len() > Self::MOST || !tag.iter().all(plain) {
         return None;
      }
      let mut kept = [0; Self::MOST];
      kept[..tag.len()].copy_from_slice(tag);
      Some(Self {
         tag: kept,
         len: tag.len(),
         cycle,
      })
   }
}

static ORIGINAL: OnceLock<FormatFn> = OnceLock::new();
static SPOKEN: Mutex<Option<Spoken>> = Mutex::new(None);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::DATE_FORMAT.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("dates: {err}, dates in markup stay English");
         return;
      },
   };
   // SAFETY: runs before Discord's threads, and `detour` takes and forwards
   // every word the formatter reads.
   let original = unsafe {
      crate::hook::<FormatFn>(
         image,
         found.func,
         detour as *const () as usize,
         "dates: formatter hook failed",
      )
   };
   if let Some(original) = original {
      let _ = ORIGINAL.set(original);
      log::info!("dates: hooked the date formatter @ {:#x}", found.func);
   }
}

unsafe extern "C" fn detour(
   out: *mut u8,
   secs: i64,
   style: u32,
   now: i64,
   at: *const At,
) -> *mut u8 {
   // SAFETY: Discord's own arguments, its language text live for the call.
   unsafe {
      if let Some(at) = at.as_ref()
         && !at.text.is_null()
         && at.len <= Spoken::MOST
         && let Some(spoken) =
            Spoken::of(std::slice::from_raw_parts(at.text, at.len), at.cycle)
      {
         *SPOKEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(spoken);
      }
      // The jump is written just before `ORIGINAL` is set, all before Discord
      // runs.
      ORIGINAL.wait()(out, secs, style, now, at)
   }
}

/// `jiff`'s word for a time zone `offset` seconds east of UTC, `None` past the
/// offsets it takes.
fn fixed_zone(offset: i64) -> Option<u64> {
   const FIXED: u64 = 3;
   const MOST: u32 = 93_599;
   let offset = i32::try_from(offset).ok().filter(|by| by.unsigned_abs() <= MOST)?;
   Some(u64::from((offset << 4).cast_unsigned()) | FIXED)
}

/// `secs` in `style` as Discord writes it for this account, or `None` before
/// Discord first wrote a date and where its formatter was not found.
pub fn format(secs: i64, style: TimeStyle, now: i64) -> Option<String> {
   /// Longer than any date Discord writes.
   const MOST: usize = 256;
   /// Past these Discord draws no date of its own.
   const RANGE: std::ops::RangeInclusive<i64> = -62_000_000_000..=253_000_000_000;
   let original = *ORIGINAL.get()?;
   let (_, Some(dealloc)) = crate::discord::host_allocator() else {
      return None;
   };
   if !RANGE.contains(&secs) {
      return None;
   }
   let spoken = (*SPOKEN.lock().unwrap_or_else(PoisonError::into_inner))?;
   let zone = fixed_zone(local_offset(secs))?;
   let at = At {
      zone:  &raw const zone,
      text:  spoken.tag.as_ptr(),
      len:   spoken.len,
      cycle: spoken.cycle,
   };
   let mut out = [0usize; 3];
   // SAFETY: the formatter borrows its arguments for the call and fills `out`
   // with a `String` from Discord's allocator, freed here once.
   unsafe {
      original(
         out.as_mut_ptr().cast(),
         secs,
         u32::from(style.letter()),
         now,
         &raw const at,
      );
      let [cap, text, len] = out;
      let text = std::ptr::with_exposed_provenance_mut::<u8>(text);
      if text.is_null() || len > MOST || cap < len {
         return None;
      }
      let shown = std::str::from_utf8(std::slice::from_raw_parts(text, len))
         .ok()
         .map(ToOwned::to_owned);
      if cap != 0 {
         dealloc(text, cap, 1);
      }
      shown.filter(|shown| !shown.is_empty())
   }
}

#[cfg(test)]
mod tests {
   use super::{
      Spoken,
      fixed_zone,
   };

   #[test]
   fn zones_are_packed_as_fixed_offsets() {
      let unpacked = |word: u64| {
         let low = u32::try_from(word).expect("fits").cast_signed();
         (low & 7, low >> 4)
      };
      assert_eq!(fixed_zone(-18_000).map(unpacked), Some((3, -18_000)));
      assert_eq!(fixed_zone(20_700).map(unpacked), Some((3, 20_700)));
      assert_eq!(fixed_zone(200_000), None);
   }

   #[test]
   fn only_language_tags_are_kept() {
      assert!(Spoken::of(b"es-419", 0).is_some());
      assert!(Spoken::of(b"", 0).is_none());
      assert!(Spoken::of(b"no tag", 0).is_none());
      assert!(Spoken::of(b"far-too-long-for-a-tag", 0).is_none());
   }
}
