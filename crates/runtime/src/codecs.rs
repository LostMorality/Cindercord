//! Stream codec preferences and the codecs switched off, applied to the codec
//! list a voice connection advertises. They only reorder, reprioritize and stop
//! encoding codecs the client already offers.

use std::{
   collections::BTreeMap,
   str::FromStr,
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use crate::{
   Holding,
   UiRefusal,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
   video:    Option<&'static str>,
   fallback: Option<&'static str>,
   audio:    Option<&'static str>,
   force:    bool,
}

impl FromStr for Preferences {
   type Err = ();

   fn from_str(value: &str) -> Result<Self, ()> {
      let mut parts = value.split(':');
      let video = |s: &str| {
         VIDEO
            .into_iter()
            .find(|&name| name == s)
            .ok_or(())
      };
      let primary = match parts.next().ok_or(())? {
         "auto" => None,
         name => Some(video(name)?),
      };
      let fallback = match parts.next().ok_or(())? {
         "none" => None,
         name => Some(video(name)?),
      };
      let audio = match parts.next().ok_or(())? {
         "auto" => None,
         "opus" => Some("opus"),
         "G722" => Some("G722"),
         _ => return Err(()),
      };
      let force = parts.next().ok_or(())?.parse().map_err(drop)?;
      if parts.next().is_some() {
         return Err(());
      }
      Ok(Self {
         video: primary,
         fallback,
         audio,
         force,
      })
   }
}

/// The video codecs a preference or a switch-off names.
const VIDEO: [&str; 5] = ["AV1", "H265", "H264", "VP9", "VP8"];

/// Video codecs to stop encoding, by their place in [`VIDEO`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Disabled([bool; VIDEO.len()]);

/// One to five codec names, like `AV1,H264`.
impl FromStr for Disabled {
   type Err = ();

   fn from_str(value: &str) -> Result<Self, ()> {
      let mut disabled = Self::default();
      for name in value.split(',') {
         let at = VIDEO.iter().position(|&known| known == name).ok_or(())?;
         if std::mem::replace(&mut disabled.0[at], true) {
            return Err(());
         }
      }
      Ok(disabled)
   }
}

impl Disabled {
   fn add(&mut self, other: Self) {
      for (mine, other) in self.0.iter_mut().zip(other.0) {
         *mine |= other;
      }
   }

   fn has(self, codec: &Codec<'_>) -> bool {
      codec.kind == "video"
         && VIDEO
            .iter()
            .zip(self.0)
            .any(|(name, off)| off && codec.name.eq_ignore_ascii_case(name))
   }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
   Prefer(Preferences),
   Disable(Disabled),
}

/// What is held, by hold id. The newest preferences apply to what every
/// switch-off together leaves on.
static HELD: Mutex<BTreeMap<u64, Hold>> = Mutex::new(BTreeMap::new());
/// Set once the platform hooked the codec list.
static READY: AtomicBool = AtomicBool::new(false);

/// Called by a platform once it rewrites the codec list through [`select`].
pub fn ready() {
   READY.store(true, Ordering::Release);
}

/// # Errors
/// Returns `NotFoundInThisBuild` until the platform hooked the codec list.
pub fn take(preferences: Preferences) -> Result<Holding, UiRefusal> {
   keep(Hold::Prefer(preferences))
}

/// # Errors
/// Returns `NotFoundInThisBuild` until the platform hooked the codec list.
pub fn disable(disabled: Disabled) -> Result<Holding, UiRefusal> {
   keep(Hold::Disable(disabled))
}

fn keep(taken: Hold) -> Result<Holding, UiRefusal> {
   if !READY.load(Ordering::Acquire) {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
   let id = held
      .last_key_value()
      .map_or(0, |(&id, _)| id)
      .checked_add(1)
      .ok_or(UiRefusal::Failed)?;
   held.insert(id, taken);
   drop(held);
   Ok(Holding::StreamCodecs(id))
}

pub fn release(id: u64) {
   HELD
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .remove(&id);
}

/// The codecs to advertise in place of `advertised` under what is held, or
/// `None` to leave the list as it is.
#[must_use]
pub fn select(advertised: &[Codec<'_>]) -> Option<Vec<Pick>> {
   let (mut preferences, mut disabled) = (None, Disabled::default());
   for hold in HELD
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .values()
   {
      match *hold {
         Hold::Prefer(newer) => preferences = Some(newer),
         Hold::Disable(more) => disabled.add(more),
      }
   }
   pick(preferences, disabled, advertised)
}

/// One codec of the client's own list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Codec<'a> {
   pub name:     &'a str,
   /// `"audio"` or `"video"`.
   pub kind:     &'a str,
   pub encode:   Option<bool>,
   pub decode:   Option<bool>,
   /// Lower is preferred.
   pub priority: u32,
}

/// A slot of the list to advertise: advertised codec `index`, with `priority`
/// and `encode` in place of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
   pub index:    usize,
   pub priority: u32,
   pub encode:   Option<bool>,
}

impl Codec<'_> {
   fn sends(&self, kind: &str) -> bool {
      // Repair formats, comfort noise and DTMF accompany the selected encoder.
      const AUXILIARY: &[&str] = &[
         "rtx",
         "red",
         "ulpfec",
         "flexfec-03",
         "cn",
         "telephone-event",
      ];
      self.kind == kind
         && self.encode != Some(false)
         && !AUXILIARY
            .iter()
            .any(|name| self.name.eq_ignore_ascii_case(name))
   }
}

fn prefer(
   entries: &mut Vec<(usize, Codec<'_>)>,
   kind: &str,
   primary: &str,
   fallback: Option<&str>,
   force: bool,
) {
   let rank = |entry: &Codec<'_>| {
      if entry.name.eq_ignore_ascii_case(primary) {
         0
      } else if fallback.is_some_and(|s| entry.name.eq_ignore_ascii_case(s)) {
         1
      } else {
         2
      }
   };
   if !entries
      .iter()
      .any(|(_, entry)| entry.sends(kind) && rank(entry) < 2)
   {
      return;
   }
   // Disabling an encoder must not remove the matching decoder or its RTX mapping.
   if force {
      entries.retain_mut(|(_, entry)| {
         if !entry.sends(kind) || rank(entry) < 2 {
            return true;
         }
         if entry.decode == Some(false) {
            return false;
         }
         entry.encode = Some(false);
         true
      });
   }
   let mut selected: Vec<_> = entries
      .iter()
      .filter(|(_, entry)| entry.sends(kind))
      .copied()
      .collect();
   selected.sort_by_key(|(_, entry)| rank(entry));
   let slots = entries.iter_mut().filter(|(_, entry)| entry.sends(kind));
   for ((slot, mut entry), priority) in slots.zip(selected).zip(1_u32..) {
      entry.1.priority = priority.saturating_mul(1000);
      *slot = entry;
   }
}

/// `advertised` with every codec in `disabled` kept but not encoded, then as
/// `preferences` order it, or `None` where that changes nothing.
#[must_use]
fn pick(
   preferences: Option<Preferences>,
   disabled: Disabled,
   advertised: &[Codec<'_>],
) -> Option<Vec<Pick>> {
   if advertised.len() > 256 {
      return None;
   }
   let mut entries = advertised.iter().copied().enumerate().collect::<Vec<_>>();
   for (_, entry) in entries.iter_mut().filter(|(_, entry)| disabled.has(entry)) {
      entry.encode = Some(false);
   }
   if let Some(wanted) = preferences {
      if let Some(name) = wanted.video {
         prefer(&mut entries, "video", name, wanted.fallback, wanted.force);
      }
      if let Some(name) = wanted.audio {
         prefer(&mut entries, "audio", name, None, wanted.force);
      }
   }
   let unchanged = entries.len() == advertised.len()
      && entries
         .iter()
         .enumerate()
         .all(|(at, &(index, entry))| index == at && entry == advertised[at]);
   (!unchanged).then(|| {
      entries
         .into_iter()
         .map(|(index, entry)| {
            Pick {
               index,
               priority: entry.priority,
               encode: entry.encode,
            }
         })
         .collect()
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   const fn codec(
      name: &'static str,
      kind: &'static str,
      priority: u32,
      encode: Option<bool>,
      decode: Option<bool>,
   ) -> Codec<'static> {
      Codec {
         name,
         kind,
         encode,
         decode,
         priority,
      }
   }

   const OFFER: [Codec<'static>; 6] = [
      codec("VP8", "video", 1, Some(false), Some(true)),
      codec("H264", "video", 2, None, None),
      codec("opus", "audio", 3, None, None),
      codec("av1", "video", 4, None, None),
      codec("RTX", "video", 5, None, None),
      codec("VP9", "video", 6, None, Some(false)),
   ];

   fn apply(options: &str, offer: &[Codec<'static>]) -> Option<Vec<Codec<'static>>> {
      picked(Some(options.parse().unwrap()), Disabled::default(), offer)
   }

   fn picked(
      preferences: Option<Preferences>,
      disabled: Disabled,
      offer: &[Codec<'static>],
   ) -> Option<Vec<Codec<'static>>> {
      let picks = pick(preferences, disabled, offer)?;
      Some(
         picks
            .into_iter()
            .map(|pick| {
               Codec {
                  priority: pick.priority,
                  encode: pick.encode,
                  ..offer[pick.index]
               }
            })
            .collect(),
      )
   }

   #[test]
   fn switching_off_changes_nothing_but_encoding() {
      let entries = picked(None, "H264,VP9,AV1".parse().unwrap(), &OFFER).unwrap();
      for (entry, mut offered) in entries.iter().zip(OFFER) {
         if ["H264", "VP9", "av1"].contains(&offered.name) {
            offered.encode = Some(false);
         }
         assert_eq!(*entry, offered);
      }
      assert_eq!(entries.len(), OFFER.len());
      // Never encoded here, or not offered.
      assert!(picked(None, "VP8,H265".parse().unwrap(), &OFFER).is_none());
      assert!(picked(None, Disabled::default(), &OFFER).is_none());
   }

   #[test]
   fn preferences_pick_from_what_is_left_on() {
      let off = "AV1".parse().unwrap();
      let entries = picked(Some("AV1:H264:auto:true".parse().unwrap()), off, &OFFER).unwrap();
      let sends = |entries: &[Codec<'static>]| {
         entries
            .iter()
            .filter(|entry| entry.sends("video"))
            .map(|entry| entry.name)
            .collect::<Vec<_>>()
      };
      assert_eq!(sends(&entries), ["H264"]);
      // Its only codec is off, so the preference has nothing to apply to.
      let entries = picked(Some("AV1:none:auto:true".parse().unwrap()), off, &OFFER).unwrap();
      assert_eq!(sends(&entries), ["H264", "VP9"]);
   }

   #[test]
   fn parses_the_codecs_to_switch_off() {
      assert_eq!("AV1".parse(), Ok(Disabled([true, false, false, false, false])));
      assert_eq!("VP8,VP9,H264,H265,AV1".parse(), Ok(Disabled([true; 5])));
      for bad in ["", "av1", "AV1,", "AV1,AV1", "AV1:H264", "opus"] {
         assert!(bad.parse::<Disabled>().is_err(), "{bad}");
      }
   }

   #[test]
   fn newest_hold_wins_until_released() {
      ready();
      let acquire = |value: &str| {
         let Holding::StreamCodecs(id) = take(value.parse().unwrap()).unwrap() else {
            panic!()
         };
         id
      };
      assert!(select(&OFFER).is_none());
      let first = acquire("AV1:none:auto:false");
      assert_eq!(select(&OFFER).unwrap()[1].index, 3);
      let second = acquire("auto:none:auto:true");
      assert!(select(&OFFER).is_none());
      release(second);
      assert_eq!(select(&OFFER).unwrap()[1].index, 3);
      let off = |value: &str| {
         let Holding::StreamCodecs(id) = disable(value.parse().unwrap()).unwrap() else {
            panic!()
         };
         id
      };
      // The preference for AV1 still holds, and every switch-off counts.
      let (one, other) = (off("H264"), off("VP9"));
      let picks = select(&OFFER).unwrap();
      let shown = |index| picks.iter().find(|pick| pick.index == index).unwrap();
      assert_eq!(shown(1).encode, Some(false));
      assert_eq!(shown(5).encode, Some(false));
      assert_eq!((shown(3).encode, shown(3).priority), (None, 1000));
      release(one);
      release(other);
      release(first);
      assert!(select(&OFFER).is_none());
   }

   #[test]
   fn forced_selection_preserves_decoding_and_other_media() {
      let entries = apply("AV1:none:auto:true", &OFFER).unwrap();
      assert_eq!(entries.len(), 5);
      assert_eq!(entries[0].encode, Some(false));
      assert_eq!(entries[1].encode, Some(false));
      assert_eq!(entries[2].priority, 3);
      assert_eq!(entries[3].name, "av1");
      assert_eq!(entries[3].priority, 1000);
      assert_eq!(entries[4].name, "RTX");
   }

   #[test]
   fn fallback_and_auto_do_not_invent_encoders() {
      for options in [
         "auto:H264:auto:true",
         "VP8:none:auto:true",
         "H265:none:G722:false",
      ] {
         assert!(apply(options, &OFFER).is_none());
      }
      let entries = apply("H265:H264:auto:true", &OFFER).unwrap();
      assert_eq!(entries[1].name, "H264");
      assert_eq!(entries[1].priority, 1000);
      let entries = apply("AV1:H264:auto:false", &OFFER).unwrap();
      assert_eq!(entries[1].name, "av1");
      assert_eq!(entries[3].name, "H264");
      assert_eq!(entries[5].name, "VP9");
      assert_eq!(entries[2].priority, 3);
   }

   #[test]
   fn audio_preference_does_not_reorder_video() {
      let offer = [
         codec("G722", "audio", 1, None, Some(true)),
         codec("VP9", "video", 50, None, None),
         codec("OPUS", "audio", 2, None, None),
      ];
      let entries = apply("auto:none:opus:false", &offer).unwrap();
      assert_eq!(entries[0].name, "OPUS");
      assert_eq!(entries[1].name, "VP9");
      assert_eq!(entries[1].priority, 50);
      assert_eq!(entries[2].name, "G722");
      let entries = apply("auto:none:opus:true", &offer).unwrap();
      assert_eq!(entries[0].encode, Some(false));
      assert_eq!(entries[0].decode, Some(true));
   }

   #[test]
   fn forcing_media_keeps_repair_formats_and_dtmf() {
      let mut offer = vec![
         codec("AV1", "video", 1, None, None),
         codec("opus", "audio", 2, None, None),
      ];
      for name in [
         "RTX",
         "red",
         "ulpfec",
         "flexfec-03",
         "CN",
         "telephone-event",
      ] {
         let kind = if matches!(name, "CN" | "telephone-event") {
            "audio"
         } else {
            "video"
         };
         offer.push(codec(name, kind, 3, None, Some(false)));
      }
      let selected = apply("AV1:none:opus:true", &offer).unwrap();
      assert_eq!(selected[2..], offer[2..]);
      assert!(apply("AV1:none:opus:true", &selected).is_none());
   }

   #[test]
   fn malformed_options_pass_through() {
      assert!("AV1:none:auto:true:extra".parse::<Preferences>().is_err());
      assert!("invalid:none:auto:false".parse::<Preferences>().is_err());
   }
}
