//! The shape of a status on an avatar, for the `plain-status-icons` tweak,
//! which draws every status as the filled circle of the online one, as
//! Equicord's `ColorSighted` does.
//!
//! A status is 0 online, 1 idle, 2 do not disturb, 3 streaming and 4 offline,
//! and two functions work out what it looks like, the caller picking the color.
//!
//! At rest, an avatar and the group and voice pictures of `blob_mask.rs` fill
//! a mask with the color. [`status_mask`] finds what makes it, `(out, status,
//! width: f32, is_mobile)`, for the runtime to ask for the online one.
//!
//! While a status turns into another, an avatar draws the way between their
//! two shapes, from the function (`mana-gpui/src/components/avatar_status.rs`)
//! [`online_shape`] patches, `(out, &size, status, is_mobile, is_typing)`. It
//! answers for the typing dots and for
//! the phone, which only an online status gets, before it picks the shape by
//! the status alone:
//!
//! - x86-64 jumps through a table of five `i32` offsets. Every entry gets the
//!   online one's, a data word at a time.
//! - arm64 compares a copy of the status it made on entry. The copy is made of
//!   the zero register instead, and what tells an online status for the phone
//!   reads the argument itself.

use std::collections::BTreeSet;

use iced_x86::{
   Decoder,
   DecoderOptions,
   Mnemonic,
   OpKind,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
      Step,
      flow,
   },
   locate::{
      CodePatch,
      abi::{
         Abi,
         Arg,
      },
   },
};

const SOURCE: &str = "components/avatar_status.rs";
/// What else draws a status with [`status_mask`].
const BLOB: &str = "components/blob_mask.rs";
/// The outline of the headset an online status in VR gets, loaded by what
/// picks a status' mask by where its user is.
const HEADSET: &[u8] = b"M8.46 8.64a1 1 0 0 1 1 1c0";
/// The statuses with a shape, online first.
const STATUSES: usize = 5;
/// Which argument the status is.
const STATUS: usize = 2;
/// The most steps from widening the status to the table's load.
const TO_TABLE: usize = 4;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let mask = status_mask(ix)?;
   online_shape(ix).map(|patches| format!("mask {mask:#x}, {patches:x?}"))
}

/// The function that makes the mask of a status, `fn(out, status, width: f32,
/// is_mobile)`.
///
/// What picks between it, the headset and the typing dots calls it along with
/// the few that add a shape to a mask, and those it calls itself.
pub fn status_mask(ix: &Index<'_>) -> Found<usize> {
   let pick = ix.literal(HEADSET).one("mask of a status in VR")?;
   let callees = pick.calls().into_iter().collect::<BTreeSet<_>>();
   let blob = ix.source(BLOB);
   let found = callees
      .iter()
      .filter_map(|&callee| ix.func(callee).ok())
      .filter(|func| {
         func
            .calls()
            .iter()
            .any(|callee| *callee != func.start && callees.contains(callee))
            && blob.iter().any(|blob| blob.calls().contains(&func.start))
            && picks_by_status(ix, func)
      })
      .map(|func| func.start)
      .collect::<Vec<_>>();
   let mask = crate::only(found, "mask of a status")?;
   Abi::sret(&[Arg::Scalar, Arg::Scalar]).check(ix, "mask of a status", mask)?;
   Ok(mask)
}

/// Whether `func` branches by the status that is its first argument after the
/// return slot: through a table of cases, or on arm64 also by comparing it with
/// one after the other.
fn picks_by_status(ix: &Index<'_>, func: &Func<'_>) -> bool {
   let slot = usize::from(ix.isa.arg(0) == Some(ix.isa.sret()));
   let Some(status) = ix.isa.arg(slot) else {
      return false;
   };
   if ix.isa != Isa::Aarch64 {
      return !status_tables(ix, func, status).is_empty();
   }
   let steps = func.steps();
   let mut masked = None;
   let mut compared = BTreeSet::new();
   let mut table = false;
   flow::follow(ix.isa, &steps, status, |step, holds| {
      let word = ix.image.read_u32(step.at).unwrap_or_default();
      if let Some(from) = low_byte(word)
         && Reg::try_from(from).is_ok_and(holds)
      {
         masked = Reg::try_from(word & 31).ok();
         return;
      }
      let is_status = |reg: Reg| holds(reg) || masked == Some(reg);
      match step.op {
         Op::Cmp { reg, value } if is_status(reg) => {
            compared.insert(value);
         },
         Op::LoadIndexed { index, .. } if is_status(index) => table = true,
         _ => {},
      }
      let lost = if flow::calls(step) {
         step.writes | ix.isa.caller_saved()
      } else {
         step.writes
      };
      if masked.is_some_and(|reg| lost & (1 << reg) != 0) {
         masked = None;
      }
   });
   // A switch over five cases compares with at least two in its middle.
   table || (1..STATUSES as u64).filter(|status| compared.contains(status)).count() >= 2
}

/// The register `and wD, wS, #0xff` or `and xD, xS, #0xff` reads.
fn low_byte(word: u32) -> Option<u32> {
   [0x1200_1C00, 0x9240_1C00]
      .contains(&(word & !0x3FF))
      .then_some((word >> 5) & 31)
}

/// The patches that give every status the online one's shape while it changes.
pub fn online_shape(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   let status = ix
      .isa
      .arg(STATUS)
      .ok_or("the status is not passed in a register")?;
   let funcs = ix.source(SOURCE);
   if ix.isa == Isa::Aarch64 {
      let found = funcs
         .iter()
         .filter_map(|func| status_copy(ix, &func.steps(), status))
         .collect::<Vec<_>>();
      let (site, reg) = crate::one("copy of an avatar's status", &found)?;
      return Ok(vec![CodePatch::whole(ix, site, &zero(reg).to_le_bytes())?]);
   }
   let found = funcs
      .iter()
      .flat_map(|func| status_tables(ix, func, status))
      .collect::<Vec<_>>();
   let table = crate::only(found, "shape table of an avatar's status")?;
   if ix.loads_of(table..table + 4 * STATUSES).len() != 1 {
      return Err(format!("{table:#x} is read by more than one switch"));
   }
   let online = ix
      .image
      .read(table, 4)
      .ok_or("the shape table is unmapped")?
      .to_vec();
   (1..STATUSES)
      .map(|status| CodePatch::whole(ix, table + 4 * status, &online))
      .collect()
}

/// What keeps the phone shape to online people, on x86-64.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PhoneStatus {
   /// Counts a phone that is idle or on do not disturb too, and lets an
   /// avatar keep the phone it was given.
   pub patches: Vec<CodePatch>,
   /// The function [`online_shape`] patches, `(out, &size, status, is_mobile,
   /// is_typing)`.
   pub change:  usize,
}

/// How far apart the steps of an avatar's shape choice are.
const CHOICE: usize = 12;

/// The one check of who is on a phone, and the avatar's own check that they
/// are online.
///
/// The first looks a person's devices up, each a status byte, and answers
/// whether the phone is online (0) while the desktop and the browser are not,
/// so the 0 is the one compare that has to hold. It becomes anything under
/// streaming (3).
///
/// The avatar picks the dots (3), the headset (2) or the phone (1), and none of
/// them by a `cmovne` when the status is not online, which never moves once it
/// reads `cmovo`. The headset stays with online people, since what sets it
/// checks that too.
pub fn phone_status(ix: &Index<'_>) -> Found<PhoneStatus> {
   let status = ix
      .isa
      .arg(STATUS)
      .ok_or("the status is not passed in a register")?;
   let change = ix
      .source(SOURCE)
      .filter(|func| !status_tables(ix, func, status).is_empty())
      .one("shape of a changing status")?;
   Abi::sret(&[Arg::Ptr, Arg::Scalar, Arg::Scalar, Arg::Scalar]).check(
      ix,
      "shape of a changing status",
      change.start,
   )?;
   let choices = change
      .callers()
      .iter()
      .flat_map(|avatar| shape_choices(ix, &avatar.steps()))
      .collect::<Vec<_>>();
   let choice = crate::only(choices, "shape choice of an avatar")?;
   let mut patches = on_phone(ix)?;
   patches.push(CodePatch::at(ix, choice, &[0x40])?);
   Ok(PhoneStatus {
      patches,
      change: change.start,
   })
}

/// The opcode byte of each `cmovne` that drops a shape set to 2 a few steps
/// before, after a byte is compared with 0.
fn shape_choices(ix: &Index<'_>, steps: &[Step]) -> Vec<usize> {
   steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         let bytes = ix.image.read(step.at, usize::from(step.len))?;
         let insn = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
         if insn.mnemonic() != Mnemonic::Cmovne || insn.op1_kind() != OpKind::Register {
            return None;
         }
         let shape = (0..16).find(|reg| step.writes & (1 << reg) != 0)?;
         let near = &steps[at.saturating_sub(CHOICE)..at];
         let headset = near
            .iter()
            .any(|step| matches!(step.op, Op::Imm { reg, value: 2 } if reg == shape));
         let compared = near
            .iter()
            .rev()
            .find_map(|step| byte_compare(ix, step))
            .is_some_and(|(_, value)| value == 0);
         (headset && compared).then_some(step.at + usize::from(step.len) - 2)
      })
      .collect()
}

/// The memory operand's base and displacement and the immediate of a `cmp byte
/// [..], imm8`.
fn byte_compare(ix: &Index<'_>, step: &Step) -> Option<((iced_x86::Register, i64), u8)> {
   let bytes = ix.image.read(step.at, usize::from(step.len))?;
   let insn = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
   (insn.mnemonic() == Mnemonic::Cmp
      && insn.op0_kind() == OpKind::Memory
      && insn.op1_kind() == OpKind::Immediate8
      && insn.memory_index() == iced_x86::Register::None)
      .then(|| {
         let place = (insn.memory_base(), insn.memory_displacement64().cast_signed());
         (place, insn.immediate8())
      })
}

/// The largest that function may be.
const PHONE_CHECK: usize = 0x400;

/// The patches of the check of who is on a phone.
fn on_phone(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   // `cmp byte [..], 0` and `setne al`, its last compare.
   let mut starts = ix
      .image
      .find_bytes(&[0x00, 0x0F, 0x95, 0xC0])
      .into_iter()
      .filter_map(|at| ix.function(at))
      .filter(|func| func.size() <= PHONE_CHECK)
      .map(|func| func.start)
      .collect::<Vec<_>>();
   starts.sort_unstable();
   starts.dedup();
   let found = starts
      .into_iter()
      .filter_map(|start| ix.function(start))
      .filter_map(|func| phone_compare(ix, &func.steps()))
      .collect::<Vec<_>>();
   let (value, branch, jump) = crate::only(found, "check of who is on a phone")?;
   Ok(vec![
      CodePatch::at(ix, value, &[3])?,
      CodePatch::at(ix, branch, &[jump])?,
   ])
}

/// Where the phone's status is compared: the 0's address, the address of the
/// condition byte after it, and that byte for an unsigned compare.
///
/// Three bytes before the end of one entry are compared with 0 in a row, the
/// last one to answer with, and only the phone's has to be 0 to go on.
fn phone_compare(ix: &Index<'_>, steps: &[Step]) -> Option<(usize, usize, u8)> {
   let last = steps.iter().position(|step| {
      let next = step.at + usize::from(step.len);
      ix.image.read(next, 3) == Some(&[0x0F, 0x95, 0xC0][..]) && byte_compare(ix, step).is_some()
   })?;
   let ((base, disp), 0) = byte_compare(ix, &steps[last])? else {
      return None;
   };
   let earlier = steps[..last]
      .iter()
      .enumerate()
      .filter(|(_, step)| {
         matches!(byte_compare(ix, step), Some(((other, at), 0))
            if other == base && at != disp && (-16..0).contains(&at))
      })
      .map(|(at, _)| at)
      .collect::<Vec<_>>();
   if disp >= 0 || earlier.len() != 2 {
      return None;
   }
   let compares = [earlier[0], earlier[1], last];
   let mut zero = Vec::new();
   for pair in compares.windows(2) {
      let (at, next) = (pair[0], steps[pair[1]].at);
      let jump = steps.get(at + 1)?;
      let Op::Branch(target) = jump.op else {
         return None;
      };
      let bytes = ix.image.read(jump.at, usize::from(jump.len))?;
      let (code, place) = match bytes {
         [code, _] => (code & 0x0F, jump.at),
         [0x0F, code, ..] => (code & 0x0F, jump.at + 1),
         _ => return None,
      };
      // `je` to the next compare, or `jne` past it, goes on with a 0.
      let goes_on = match code {
         4 => target == next,
         5 => target != next,
         _ => return None,
      };
      if goes_on {
         let now = *ix.image.read(place, 1)?.first()?;
         // `je` to `jb`, `jne` to `jae`.
         let value = steps[at].at + usize::from(steps[at].len) - 1;
         zero.push((value, place, now - 2));
      }
   }
   match zero[..] {
      [one] => Some(one),
      _ => None,
   }
}

/// The jump tables `func` picks from by its argument in `status`, with a case
/// in the function for each status.
fn status_tables(ix: &Index<'_>, func: &Func<'_>, status: Reg) -> Vec<usize> {
   let steps = func.steps();
   let mut widened = Vec::new();
   flow::follow(ix.isa, &steps, status, |step, holds| {
      if let Some((to, from)) = widens(ix, step)
         && holds(from)
      {
         widened.push((step.at, to));
      }
   });
   steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         let Op::LoadIndexed {
            base,
            index,
            scale: 4,
            size: 4,
            offset: 0,
            ..
         } = step.op
         else {
            return None;
         };
         let near = &steps[at.saturating_sub(TO_TABLE)..at];
         let last = |reg: Reg| near.iter().rev().find(|step| step.writes & (1 << reg) != 0);
         if !widened.contains(&(last(index)?.at, index)) {
            return None;
         }
         let Op::Addr { target: table, .. } = last(base)?.op else {
            return None;
         };
         has_cases(ix, func, table).then_some(table)
      })
      .collect()
}

/// Whether the table at `table` has a case in `func` for each status, and more
/// than one among them.
fn has_cases(ix: &Index<'_>, func: &Func<'_>, table: usize) -> bool {
   let Some(bytes) = ix.image.read(table, 4 * STATUSES) else {
      return false;
   };
   let (cases, _) = bytes.as_chunks::<4>();
   cases.iter().all(|case| {
      isize::try_from(i32::from_le_bytes(*case))
         .ok()
         .and_then(|case| table.checked_add_signed(case))
         .is_some_and(|case| (func.start..func.end).contains(&case))
   }) && cases.iter().any(|case| case != &cases[0])
}

/// The registers of a `movzx r32, r8`, `(to, from)`.
fn widens(ix: &Index<'_>, step: &Step) -> Option<(Reg, Reg)> {
   let bytes = ix.image.read(step.at, usize::from(step.len))?;
   let insn = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
   if insn.mnemonic() != Mnemonic::Movzx
      || insn.op1_kind() != OpKind::Register
      || !insn.op1_register().is_gpr8()
   {
      return None;
   }
   let number = |reg: iced_x86::Register| Reg::try_from(reg.full_register().number()).ok();
   Some((number(insn.op0_register())?, number(insn.op1_register())?))
}

/// The one copy `steps` make of the argument `status`, and its
/// register: made after the argument itself is tested for online, and then
/// compared with the statuses.
fn status_copy(ix: &Index<'_>, steps: &[Step], status: Reg) -> Option<(usize, Reg)> {
   let word = |step: &Step| ix.image.read_u32(step.at);
   let source = u32::from(status);
   // mov wD, wS or mov xD, xS
   let mut copies = steps.iter().enumerate().filter_map(|(at, step)| {
      let copy = word(step)?;
      (copy & !WIDE & !31 == 0x2A00_03E0 | (source << 16)).then_some((at, step.at, copy & 31))
   });
   let (at, site, reg) = copies.next().filter(|_| copies.next().is_none())?;
   // tst wS, #0xff
   let tested = steps[..at]
      .iter()
      .any(|step| word(step) == Some(0x7200_1C1F | (source << 5)));
   // and wD, wS, #0xff or and xD, xS, #0xff
   let mut masks = steps.iter().enumerate().skip(at + 1).filter_map(|(at, step)| {
      let mask = word(step)?;
      ([0x1200_1C00, 0x9240_1C00].map(|and| and | (reg << 5)).contains(&(mask & !31))).then_some((at, mask & 31))
   });
   let (mask, compared) = masks.next().filter(|_| masks.next().is_none())?;
   let kept = steps[at + 1..mask].iter().all(|step| step.writes & (1 << reg) == 0);
   let all_compared = (1..4).all(|status| {
      steps[mask + 1..].iter().take(TO_COMPARES).any(|step| {
         matches!(step.op, Op::Cmp { reg, value } if u32::from(reg) == compared && value == status)
      })
   });
   (tested && kept && all_compared).then_some((site, Reg::try_from(reg).ok()?))
}

/// The bit that makes an arm64 instruction work on 64 bits.
const WIDE: u32 = 1 << 31;

/// The most steps from the masked status to its last compare.
const TO_COMPARES: usize = 8;

/// `mov wD, wzr`.
fn zero(reg: Reg) -> u32 {
   0x2A1F_03E0 | u32::from(reg)
}

#[cfg(test)]
mod tests {
   use super::picks_by_status;
   use crate::index::test_image::{
      BASE,
      arm64,
   };

   const RET: u32 = 0xD65F_03C0;

   #[test]
   fn the_mask_of_a_status_picks_by_its_first_argument() {
      let picks = |words: &[u32]| arm64(words, |ix| picks_by_status(ix, &ix.func(BASE).unwrap()));
      // and w8, w0, #0xff and the same of w1, then cmp w8, #1 and #2.
      assert!(picks(&[0x1200_1C08, 0x7100_051F, 0x7100_091F, RET]));
      assert!(!picks(&[0x1200_1C28, 0x7100_051F, 0x7100_091F, RET]));
      assert!(!picks(&[0x1200_1C08, 0x7100_051F, RET]));
      // mov w8, w1 in between.
      assert!(!picks(&[0x1200_1C08, 0x2A01_03E8, 0x7100_051F, 0x7100_091F, RET]));
   }
}
