//! Discord's own microphone test, which plays your microphone back to you,
//! for the `mic-loopback` tweak.
//!
//! The Mic Test button of the noise suppression popout calls
//! `noise_popout::set_mic_test`, `fn(on: bool, cx: &mut App)`. In a call it
//! deafens you for the test unless you are deafened already, and undoes only
//! its own deafen when the test ends, so nothing else has to.
//!
//! The op it starts is named after it, a few single-caller steps below, and
//! it labels that op `mic test`.

use crate::{
   Found,
   index::Index,
   locate::{
      abi::{
         Abi,
         Arg::{
            Ptr,
            Scalar,
         },
      },
      voice_controls,
   },
};

const OP: &[u8] = b"discord_desktop_voice::voice::op_runner::run<discord_desktop_voice::voice::op_runner::account_op_then<discord_desktop_voice::voice::noise_popout::set_mic_test::";
const LABEL: &[u8] = b"mic test";

/// `set_mic_test`.
pub fn set_mic_test(ix: &Index<'_>) -> Found<usize> {
   let labelled = ix.literal(LABEL);
   let is_labelled = |start| labelled.iter().any(|func| func.start == start);
   let mut func = voice_controls::walk(ix, OP, |caller| is_labelled(caller.start))?;
   if !is_labelled(func.start) {
      func = func.callers().one("the mic test's label")?;
   }
   if !is_labelled(func.start) {
      return Err(format!("{func:?} above the mic test does not label it"));
   }
   Abi::plain(&[Scalar, Ptr]).check(ix, "set_mic_test", func.start)?;
   Ok(func.start)
}
