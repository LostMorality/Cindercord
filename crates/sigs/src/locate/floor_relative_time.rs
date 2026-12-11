//! Relative times like "2 years ago", which the `floor-relative-time` tweak
//! rounds down the way moment's `relativeTimeRounding(Math.floor)` does, so
//! 1.6 years reads "a year ago" instead of "2 years ago".
//!
//! `intl/src/relative.rs` ports moment's `relativeTime`. A picker turns the
//! elapsed seconds into a unit and a count, rounding seconds, `s / 60`,
//! `s / 3600`, days (`s / 86400`), months (`days * 4800 / 146097`) and years
//! (`months / 12`) with six calls to `round`, then walks moment's thresholds
//! (44 s, 45 s, 45 min, 22 h, 26 d, 11 months). Sending those calls to `floor`
//! is the whole tweak. They go through a `jmp floor` thunk in the `int3`
//! padding beside `round`, so each call's `rel32` changes in its low byte
//! alone, where pointing it at `floor` itself can change bytes on both sides
//! of a word boundary.
//!
//! A refresh timer beside it works out when the shown text next changes, from
//! where `round` flips: `ceil(unit * (round(count / unit) + 0.5))` for a count,
//! `unit * 1.5` for "a minute" and its kin, and 44.5 s for "a few seconds".
//! Under `floor` those are `unit * (floor(count / unit) + 1.0)`, `unit * 2.0`
//! and 45 s, so its `round` goes to `floor` too and its three constants'
//! loads move to copies of 1.0, 2.0 and 45.0 in read-only data. The values
//! the timer reads are elapsed seconds as `u64`, never negative, so `floor`
//! matches moment's rounding of the duration's absolute value.
//!
//! Windows builds link a CPU-dispatched `floor` that jumps to `roundsd xmm0,
//! xmm0, 9` when SSE4.1 is there and to a portable body otherwise. Each patch
//! rewrites only the bytes of a `rel32` or `disp32` that change, inside one
//! aligned word, so a thread sees the old or the new instruction whole.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Mnemonic,
};
use phoenix_hook::{
   image::Format,
   pattern::Pattern,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
   },
   locate::CodePatch,
};

/// moment's days-to-months divisor, which only the picker loads.
const DAYS_PER_400_YEARS: f64 = 146_097.0;

/// `roundsd xmm0, xmm0, 9; ret`: SSE4.1 `floor`.
const ROUNDSD_FLOOR: [u8; 7] = [0x66, 0x0F, 0x3A, 0x0B, 0xC0, 0x09, 0xC3];

/// The constants the refresh timer loads under `round`, the instruction that
/// loads each, and what it loads under `floor`.
const REFRESH_CONSTANTS: [(f64, Mnemonic, f64); 3] = [
   (0.5, Mnemonic::Addsd, 1.0),
   (1.5, Mnemonic::Mulsd, 2.0),
   (44.5, Mnemonic::Movsd, 45.0),
];

/// Two for the thunk, seven calls and three constant loads.
const PATCHES: usize = 12;

/// The patches that round relative times down.
///
/// Apply them in order and undo them in reverse: the thunk's `jmp floor` in two
/// pieces, the picker's six `round` calls and the refresh timer's one sent to
/// the thunk, then the timer's `+ 0.5`, `* 1.5` and `44.5` loads.
pub fn floor_rounding(ix: &Index<'_>) -> Found<[CodePatch; PATCHES]> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) || ix.image.format != Format::Pe {
      return Err("floor relative time is only mapped on Windows x86-64".to_owned());
   }
   let relative = ix.source("intl/src/relative.rs");
   let mut pickers = relative
      .iter()
      .flat_map(Func::calls)
      .filter_map(|callee| ix.function(callee))
      .filter(|func| loads_f64(ix, func, DAYS_PER_400_YEARS))
      .map(|func| func.start)
      .collect::<Vec<usize>>();
   pickers.sort_unstable();
   pickers.dedup();
   let [picker] = pickers[..] else {
      return Err(format!(
         "{} relative time pickers load {DAYS_PER_400_YEARS}",
         pickers.len()
      ));
   };
   let picker = ix
      .function(picker)
      .ok_or_else(|| format!("{picker:#x} is in no function"))?;
   let calls = picker.calls_at();
   let round = match calls[..] {
      [(_, first), ..] if calls.len() == 6 && calls.iter().all(|&(_, to)| to == first) => first,
      _ => {
         return Err(format!(
            "relative time picker {picker:?} makes {} calls, not 6 to round",
            calls.len()
         ));
      },
   };
   let floor = floor_fn(ix)?;
   let refresh = relative
      .filter(|func| {
         let calls = func.calls();
         calls.contains(&picker.start) && calls.contains(&round)
      })
      .one("relative time refresh")?;

   let insns = decode(ix, &refresh)?;
   let round_calls = insns
      .iter()
      .filter(|(insn, _)| insn.mnemonic() == Mnemonic::Call && insn.near_branch64() == round as u64)
      .collect::<Vec<_>>();
   let [(call, _)] = round_calls[..] else {
      return Err(format!(
         "relative time refresh {refresh:?} calls round {} times",
         round_calls.len()
      ));
   };
   let sites = calls
      .iter()
      .map(|&(site, _)| site)
      .chain([addr(call.ip())?])
      .collect::<Vec<usize>>();
   let (thunk, calls) = thunk_near(ix, round, &sites)?;

   let mut patches = Vec::with_capacity(PATCHES);
   patches.extend(write_jump(ix, thunk, floor)?);
   patches.extend(calls);
   for (shipped, mnemonic, wanted) in REFRESH_CONSTANTS {
      let loads = insns
         .iter()
         .filter(|(insn, _)| {
            insn.is_ip_rel_memory_operand()
               && addr(insn.ip_rel_memory_address())
                  .is_ok_and(|at| read_f64(ix, at) == Some(shipped))
         })
         .collect::<Vec<_>>();
      let [(insn, disp)] = loads[..] else {
         return Err(format!(
            "relative time refresh {refresh:?} loads {shipped} {} times",
            loads.len()
         ));
      };
      if insn.mnemonic() != mnemonic {
         return Err(format!(
            "relative time refresh loads {shipped} with {:?}, not {mnemonic:?}",
            insn.mnemonic()
         ));
      }
      let field = addr(insn.ip())? + disp;
      let next = addr(insn.next_ip())?;
      let patch = constants(ix, wanted)
         .into_iter()
         .find_map(|to| retarget(ix, field, next, to).ok())
         .ok_or_else(|| {
            format!(
               "no read-only {wanted} the load at {:#x} can reach",
               insn.ip()
            )
         })?;
      patches.push(patch);
   }
   patches
      .try_into()
      .map_err(|patches: Vec<CodePatch>| format!("{} relative time patches", patches.len()))
}

/// The CPU-dispatched `floor`: `cmp dword [rip + level], N; jge fast; jmp
/// slow`, whose fast path is [`ROUNDSD_FLOOR`].
fn floor_fn(ix: &Index<'_>) -> Found<usize> {
   let rel = |at: usize| {
      ix.image
         .read(at, 4)
         .and_then(|bytes| bytes.try_into().ok())
         .map(i32::from_le_bytes)
   };
   let mut found = ix
      .image
      .scan(Pattern::new("83 3D ?? ?? ?? ?? ?? 0F 8D ?? ?? ?? ?? E9"))
      .into_iter()
      .filter(|&at| {
         rel(at + 9).is_some_and(|rel| {
            let fast = (at + 13).wrapping_add_signed(rel as isize);
            ix.image.read(fast, ROUNDSD_FLOOR.len()) == Some(&ROUNDSD_FLOOR[..])
         })
      })
      .collect::<Vec<usize>>();
   found.dedup();
   match found[..] {
      [floor] => Ok(floor),
      _ => Err(format!("{} dispatched floors", found.len())),
   }
}

/// Every instruction in `func` with the offset of its displacement, 0 when it
/// has none.
fn decode(ix: &Index<'_>, func: &Func<'_>) -> Found<Vec<(iced_x86::Instruction, usize)>> {
   let bytes = ix
      .image
      .read(func.start, func.size())
      .ok_or_else(|| format!("{func:?} is unmapped"))?;
   let mut decoder = Decoder::with_ip(64, bytes, func.start as u64, DecoderOptions::NONE);
   let mut insns = Vec::new();
   while decoder.can_decode() {
      let insn = decoder.decode();
      let offsets = decoder.get_constant_offsets(&insn);
      let disp = if offsets.has_displacement() && offsets.displacement_size() == 4 {
         offsets.displacement_offset()
      } else {
         0
      };
      insns.push((insn, disp));
   }
   Ok(insns)
}

fn addr(value: u64) -> Found<usize> {
   usize::try_from(value).map_err(|_| format!("{value:#x} is no address"))
}

fn read_f64(ix: &Index<'_>, addr: usize) -> Option<f64> {
   Some(f64::from_le_bytes(ix.image.read(addr, 8)?.try_into().ok()?))
}

fn loads_f64(ix: &Index<'_>, func: &Func<'_>, value: f64) -> bool {
   func
      .loads()
      .into_iter()
      .any(|addr| read_f64(ix, addr) == Some(value))
}

/// Aligned copies of `value` in read-only data, nearest the image start first.
fn constants(ix: &Index<'_>, value: f64) -> Vec<usize> {
   const LIMIT: usize = 64;
   let needle = value.to_le_bytes();
   let mut found = Vec::new();
   for segment in ix
      .image
      .segments
      .iter()
      .filter(|segment| !segment.executable && !segment.writable)
   {
      let skip = segment.addr.next_multiple_of(8) - segment.addr;
      let Some(bytes) = segment.bytes.get(skip..) else {
         continue;
      };
      for (index, chunk) in bytes.as_chunks::<8>().0.iter().enumerate() {
         if *chunk == needle {
            found.push(segment.addr + skip + index * 8);
            if found.len() == LIMIT {
               return found;
            }
         }
      }
   }
   found
}

/// The first slot of `int3` padding within a byte's reach of `round` that
/// every `call round` at `sites` can be pointed at by rewriting bytes inside
/// one aligned word, and those rewrites.
fn thunk_near(ix: &Index<'_>, round: usize, sites: &[usize]) -> Found<(usize, Vec<CodePatch>)> {
   const REACH: usize = 0x80;
   const JMP_LEN: usize = 5;
   if let Some(&site) = sites
      .iter()
      .find(|&&site| ix.image.read(site, 1) != Some(&[0xE8][..]))
   {
      return Err(format!("{site:#x} is not a call rel32"));
   }
   let from = round.saturating_sub(REACH);
   let window = ix
      .image
      .read(from, 2 * REACH)
      .ok_or_else(|| format!("round {round:#x} has no code around it"))?;
   for (offset, slot) in window.windows(JMP_LEN).enumerate() {
      let thunk = from + offset;
      if slot.iter().any(|&byte| byte != 0xCC)
         || !ix.image.is_code(thunk)
         || (thunk..thunk + JMP_LEN).any(|at| ix.function(at).is_some())
      {
         continue;
      }
      if let Ok(calls) = sites
         .iter()
         .map(|&site| retarget(ix, site + 1, site + JMP_LEN, thunk))
         .collect::<Found<Vec<CodePatch>>>()
      {
         return Ok((thunk, calls));
      }
   }
   Err(format!(
      "no int3 padding near round {round:#x} the {} calls can reach",
      sites.len()
   ))
}

/// `jmp to` written into the padding at `thunk`, as an opcode-and-three-bytes
/// patch and a last-byte patch. Nothing runs the padding until a call is sent
/// there, so the two need not land together.
fn write_jump(ix: &Index<'_>, thunk: usize, to: usize) -> Found<[CodePatch; 2]> {
   let delta = i64::try_from(to).map_err(|err| err.to_string())?
      - i64::try_from(thunk + 5).map_err(|err| err.to_string())?;
   let rel = i32::try_from(delta)
      .map_err(|_| format!("floor {to:#x} is out of reach of {thunk:#x}"))?
      .to_le_bytes();
   Ok([
      CodePatch::at(ix, thunk, &[0xE9, rel[0], rel[1], rel[2]])?,
      CodePatch::at(ix, thunk + 4, &rel[3..])?,
   ])
}

/// Rewrites the 32-bit field at `field`, relative to `next`, to reach `to`,
/// patching only the bytes that change. They must share an aligned word for
/// the write to be atomic.
fn retarget(ix: &Index<'_>, field: usize, next: usize, to: usize) -> Found<CodePatch> {
   let shipped = ix
      .image
      .read(field, 4)
      .ok_or_else(|| format!("{field:#x} is unmapped"))?;
   let delta = i64::try_from(to).map_err(|err| err.to_string())?
      - i64::try_from(next).map_err(|err| err.to_string())?;
   let rel = i32::try_from(delta).map_err(|_| format!("{to:#x} is out of reach of {field:#x}"))?;
   let patched = rel.to_le_bytes();
   let differs = |at: &usize| shipped[*at] != patched[*at];
   let first = (0..4)
      .find(differs)
      .ok_or_else(|| format!("{field:#x} already reaches {to:#x}"))?;
   let last = (0..4).rfind(differs).unwrap_or(first);
   let (start, end) = (field + first, field + last);
   if start / 8 != end / 8 {
      return Err(format!("patch {start:#x}..={end:#x} straddles a word"));
   }
   CodePatch::at(ix, start, &patched[first..=last])
}
