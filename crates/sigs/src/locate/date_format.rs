//! Discord's own formatter of `<t:secs:style>` timestamps, which writes a date
//! in the account's language and clock.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
      flow,
   },
   locate::{
      message::MessageTimes,
      regs_of,
   },
   one,
};

/// `format(out, secs, style, now, &at) -> out`, a `String` of its own, with
/// `at` the time zone's address, the language's text and length, and the hour
/// cycle's byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DateFormat {
   pub func: usize,
}

/// Where the last argument keeps the language's text and length, after the
/// time zone's address, and the hour cycle.
pub const LANGUAGE: isize = 8;
pub const CYCLE: isize = 0x18;

/// Locates [`DateFormat`]: the view builder of a message asks it for the
/// header's tooltip in style `F`.
pub fn date_format(ix: &Index<'_>, times: &MessageTimes) -> Found<DateFormat> {
   const FULL: u64 = b'F' as u64;
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the date format is only read on x86-64".to_owned());
   }
   let style = usize::from(ix.isa.slot_arg(1).ok_or("no argument registers")?);
   let steps = ix.func(times.func)?.flat_steps();
   let regs = regs_of(ix, &steps);
   let mut asked = Vec::new();
   for (step, regs) in steps.iter().zip(&regs) {
      if let Op::Call(target) = step.op
         && regs[style] == flow::Val::Imm(FULL)
         && !asked.contains(&target)
      {
         asked.push(target);
      }
   }
   asked.retain(|&func| ix.func(func).is_ok_and(|func| formats(ix, &func)));
   one("date formatter", &asked).map(|func| DateFormat { func })
}

/// Whether `func` reads a language and an hour cycle through one argument and
/// hands them to a call that works out the zone's offset as [`encodes_zones`]
/// says.
fn formats(ix: &Index<'_>, func: &Func<'_>) -> bool {
   let steps = func.flat_steps();
   let reads = |base: Reg, offset: isize, size: u8| {
      steps.iter().any(|step| {
         matches!(step.op, Op::Load { base: from, offset: at, size: bytes, .. }
            if from == base && at == offset && bytes == size)
      })
   };
   let through = steps.iter().any(|step| {
      matches!(step.op, Op::Load { base, offset: CYCLE, size: 1, .. }
         if reads(base, 0, 8) && reads(base, LANGUAGE, 8) && reads(base, 2 * LANGUAGE, 8))
   });
   through
      && func.calls().into_iter().any(|inner| {
         ix.func(inner)
            .is_ok_and(|inner| inner.calls().into_iter().any(|zone| encodes_zones(ix, zone)))
      })
}

/// Whether `func` tells time zones apart by the low three bits of their word,
/// and shifts a fixed offset out of the rest, as `jiff` packs them.
fn encodes_zones(ix: &Index<'_>, func: usize) -> bool {
   let Some(bytes) = ix
      .func(func)
      .ok()
      .and_then(|func| ix.image.read(func.start, func.size()))
   else {
      return false;
   };
   packs_zones(bytes)
}

fn packs_zones(code: &[u8]) -> bool {
   // `and r32, 7` and `sar r32, 4`.
   let masks = code
      .windows(3)
      .any(|at| at[0] == 0x83 && at[1] & 0xF8 == 0xE0 && at[2] == 7);
   let shifts = code
      .windows(3)
      .any(|at| at[0] == 0xC1 && at[1] & 0xF8 == 0xF8 && at[2] == 4);
   masks && shifts
}

#[cfg(test)]
mod tests {
   use super::packs_zones;

   #[test]
   fn a_packed_zone_is_masked_and_shifted() {
      assert!(packs_zones(&[0x83, 0xE0, 7, 0x90, 0xC1, 0xFE, 4]));
      assert!(!packs_zones(&[0x83, 0xE0, 7, 0x90, 0xC1, 0xEE, 4]));
      assert!(!packs_zones(&[0xC1, 0xFE, 4]));
   }
}
