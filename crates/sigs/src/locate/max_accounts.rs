//! The places that hold saved accounts to 5, for the `max-accounts-N` tweak.
//!
//! - Manage Accounts asks a small check before it opens the login page for one
//!   more. At 5 accounts it leaves the "You can add at most" note on the page
//!   and answers false.
//! - Removing an account takes that mark off again once at most 4 are left.
//! - Signing in writes the account into the saved list, then splits off
//!   everything past the 5th. The caller deletes the token of each account
//!   split off, so what this drops is gone for good.
//! - The note names the limit, as an `f64` its message formats.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Step,
      Value,
   },
};

/// How many accounts Discord saves.
pub const SHIPPED: u8 = 5;
const LIMIT: u64 = SHIPPED as u64;
/// Where the page keeps the mark that the note shows.
const MARK: isize = 24;
/// 5.0, as the note's message takes it.
const NOTED: u64 = 5.0_f64.to_bits();
/// The steps the check and the split compare in.
const HEAD: usize = 14;
/// The most steps the check has.
const SMALL: usize = 48;
/// The most steps the split has.
const SPLIT: usize = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MaxAccounts {
   /// The check's two compares with the limit.
   pub check: [usize; 2],
   /// The compare with one less that takes the note's mark off.
   pub clear: usize,
   /// The split's compare, below or at which it keeps the whole list.
   pub split: usize,
   /// The four bytes [`noted`] reads the note's limit from.
   pub note:  Option<usize>,
}

pub fn max_accounts(ix: &Index<'_>) -> Found<MaxAccounts> {
   let check = check(ix)?;
   Ok(MaxAccounts {
      check,
      clear: clear(ix)?,
      split: split(ix)?,
      note: note(ix),
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   max_accounts(ix).map(|found| format!("{found:x?}"))
}

/// Where the number `step` compares with is: the last byte of an x86 compare,
/// an arm64 one's whole word. `None` for a compare in another form.
fn number(ix: &Index<'_>, step: &Step, value: u64) -> Option<usize> {
   let at = match ix.isa {
      Isa::X86_64 { .. } => step.at + usize::from(step.len) - 1,
      _ => step.at,
   };
   (compared(ix.isa, ix.image.read(at, 4)?.try_into().ok()?) == Some(value)).then_some(at)
}

/// The number in the compare whose bytes from [`MaxAccounts`]'s address are
/// `code`.
#[must_use]
pub fn compared(isa: Isa, code: [u8; 4]) -> Option<u64> {
   match isa {
      Isa::X86_64 { .. } => Some(u64::from(code[0])),
      Isa::Aarch64 => {
         // `cmp x, #imm12` or `subs x, x, #imm12`, unshifted.
         let word = u32::from_le_bytes(code);
         (word & 0xFFC0_0000 == 0xF100_0000).then_some(u64::from(word >> 10 & 0xFFF))
      },
      Isa::Thumb2 => None,
   }
}

/// `code` comparing with `value` instead, or with the most it can hold for
/// `None`: x86 extends the byte's sign, which makes `FF` the largest number
/// there is, and an arm64 compare ends at 4095.
#[must_use]
pub fn with_compared(isa: Isa, code: [u8; 4], value: Option<u8>) -> [u8; 4] {
   if matches!(isa, Isa::X86_64 { .. }) {
      return [
         value.map_or(0xFF, |value| value.min(0x7F)),
         code[1],
         code[2],
         code[3],
      ];
   }
   let word = u32::from_le_bytes(code) & !(0xFFF << 10);
   (word | value.map_or(0xFFF, u32::from) << 10).to_le_bytes()
}

const fn is_cmp(step: &Step, with: u64) -> bool {
   matches!(step.op, Op::Cmp { value, .. } if value == with)
}

/// Whether `steps[at]` stores `value` in `size` bytes, from a register it was
/// put in just before where the instruction takes no number itself.
fn stores(ix: &Index<'_>, steps: &[Step], at: usize, value: u64, size: u8) -> bool {
   let Op::Store {
      value: stored,
      size: wide,
      ..
   } = steps[at].op
   else {
      return false;
   };
   let same = match stored {
      Value::Imm(stored) => stored == value,
      // `xzr`.
      Value::Reg(31) if matches!(ix.isa, Isa::Aarch64) => value == 0,
      Value::Reg(reg) => {
         matches!(
            last_write(&steps[..at], reg),
            Some(Op::Imm { value: put, .. }) if put == value
         )
      },
   };
   same && wide == size
}

/// The last of `steps` that writes `reg`.
fn last_write(steps: &[Step], reg: u8) -> Option<Op> {
   steps
      .iter()
      .rev()
      .find(|step| step.writes & 1 << reg != 0)
      .map(|step| step.op)
}

/// The check: it compares the count, marks the page (`[page + 24] = 1`) and
/// sets the note (`-1` over the error it had), then answers the same compare.
fn check(ix: &Index<'_>) -> Found<[usize; 2]> {
   let this = ix.isa.arg(0).ok_or("no first argument")?;
   let marks = |step: &Step| {
      matches!(
         step.op,
         Op::Store { base, offset: MARK, size: 1, .. } if base == this
      )
   };
   let found = ix
      .heads(HEAD, |head| {
         head.iter().any(|step| is_cmp(step, LIMIT)) && head.iter().any(marks)
      })
      .iter()
      .filter_map(|func| {
         let steps = func.steps();
         if steps.len() > SMALL {
            return None;
         }
         let notes = (0..steps.len()).any(|at| {
            matches!(steps[at].op, Op::Store { offset: 0, .. })
               && stores(ix, &steps, at, u64::MAX, 8)
         });
         let compares = steps
            .iter()
            .filter(|step| is_cmp(step, LIMIT))
            .map(|step| number(ix, step, LIMIT))
            .collect::<Option<Vec<_>>>()?;
         <[usize; 2]>::try_from(compares).ok().filter(|_| notes)
      })
      .collect::<Vec<_>>();
   crate::one("add account check", &found)
}

/// Removing an account, which focuses the add button after and so names it,
/// or the small method of the check's page it calls for the mark where that
/// was not inlined.
fn clear(ix: &Index<'_>) -> Found<usize> {
   let page = ix.literal(b"accounts-add");
   let mut funcs = page.iter().flat_map(Func::calls).collect::<Vec<_>>();
   funcs.extend(page.iter().map(|func| func.start));
   funcs.sort_unstable();
   funcs.dedup();
   let found = funcs
      .into_iter()
      .filter_map(|func| ix.func(func).ok())
      .flat_map(|func| {
         let steps = func.steps();
         (0..steps.len())
            .filter(|&at| unmarks(ix, &steps, at))
            .filter_map(|at| number(ix, &steps[at], LIMIT - 1))
            .collect::<Vec<_>>()
      })
      .collect::<Vec<_>>();
   crate::one("account limit mark", &found)
}

/// Whether `steps[at]` compares the accounts left with 4 for the two steps
/// after it to take the mark off.
fn unmarks(ix: &Index<'_>, steps: &[Step], at: usize) -> bool {
   let (
      Some(branch),
      Some(&Step {
         op: Op::Store { base, offset, .. },
         ..
      }),
   ) = (steps.get(at + 1), steps.get(at + 2))
   else {
      return false;
   };
   let counts = match steps[at].op {
      Op::CmpMem { value, size: 8, .. } => value == LIMIT - 1,
      Op::Cmp { reg, value } if value == LIMIT - 1 => {
         // The method takes the page and the count, and inlined code loads
         // the list's length.
         let method = ix.isa.arg(0) == Some(base) && ix.isa.arg(1) == Some(reg) && offset == MARK;
         method
            || matches!(ix.isa, Isa::Aarch64)
               && matches!(
                  last_write(&steps[..at], reg),
                  Some(Op::Load { size: 8, .. })
               )
      },
      _ => false,
   };
   counts && matches!(branch.op, Op::Branch(_)) && stores(ix, steps, at + 2, 0, 1)
}

/// The number alone that [`MaxAccounts::split`] also holds, so that a build
/// whose other places moved still keeps every login.
///
/// The split: `Vec::split_off(5)`, called by the function that remembers the
/// account signed in, which logs when the list cannot be read.
pub fn split(ix: &Index<'_>) -> Found<usize> {
   // On arm64 the text shares its page address with others, which more
   // functions load.
   let remember = ix.literal(b"saved accounts unreadable, not remembering this one now");
   let mut callees = remember.iter().flat_map(Func::calls).collect::<Vec<_>>();
   callees.sort_unstable();
   callees.dedup();
   let found = callees
      .into_iter()
      .filter_map(|callee| ix.func(callee).ok())
      .filter_map(|func| split_compare(ix, &func))
      .collect::<Vec<_>>();
   crate::one("saved account split", &found)
}

/// `func`'s compare of a list's length with the limit, when it then sets that
/// length to the limit.
fn split_compare(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
   let steps = func.steps();
   if steps.len() > SPLIT {
      return None;
   }
   // arm64 subtracts and compares in one instruction, which has no op of its
   // own.
   let compares = |step: &Step| {
      is_cmp(step, LIMIT)
         || matches!(ix.isa, Isa::Aarch64)
            && matches!(step.op, Op::Other)
            && number(ix, step, LIMIT).is_some()
   };
   let mut found = (0..steps.len()).filter(|&at| compares(&steps[at]));
   let at = found.next()?;
   let cuts = (at + 1..steps.len()).any(|at| {
      matches!(steps[at].op, Op::Store { offset: 16, .. }) && stores(ix, &steps, at, LIMIT, 8)
   });
   if at >= HEAD || found.next().is_some() || !cuts {
      return None;
   }
   matches!(steps.get(at + 1)?.op, Op::Branch(_)).then(|| number(ix, &steps[at], LIMIT))?
}

/// The note's limit. A build where it has another form keeps saying 5.
fn note(ix: &Index<'_>) -> Option<usize> {
   let page = ix.literal(b"MULTI_ACCOUNT_MAX_ACCOUNTS_ERROR");
   let found = page
      .iter()
      .flat_map(Func::steps)
      .filter(|step| matches!(step.op, Op::Imm { value: NOTED, .. }))
      .filter_map(|step| {
         let at = match ix.isa {
            // The high half of a `mov r64, imm64`.
            Isa::X86_64 { .. } => step.at + usize::from(step.len).checked_sub(4)?,
            _ => step.at,
         };
         let code = ix.image.read(at, 4)?.try_into().ok()?;
         (noted(ix.isa, code) == Some(NOTED)).then_some(at)
      })
      .collect::<Vec<_>>();
   crate::one("account limit note", &found).ok()
}

/// The bits of the `f64` in the note's four bytes `code`: its high half on
/// x86, and on arm64 a `movz` of its highest quarter.
#[must_use]
pub fn noted(isa: Isa, code: [u8; 4]) -> Option<u64> {
   let word = u32::from_le_bytes(code);
   match isa {
      Isa::X86_64 { .. } => Some(u64::from(word) << 32),
      Isa::Aarch64 => {
         // `movz x, #imm16, lsl #48`.
         (word & 0xFFE0_0000 == 0xD2E0_0000).then_some(u64::from(word >> 5 & 0xFFFF) << 48)
      },
      Isa::Thumb2 => None,
   }
}

/// `code` naming `count` instead. The arm64 form has room for four bits after
/// the first, so past 31 it names the next lower number that fits.
#[must_use]
pub fn with_noted(isa: Isa, code: [u8; 4], count: u8) -> [u8; 4] {
   let [.., a, b, c, d] = f64::from(count).to_le_bytes();
   if matches!(isa, Isa::X86_64 { .. }) {
      return [a, b, c, d];
   }
   let word = u32::from_le_bytes(code) & !(0xFFFF << 5);
   (word | u32::from(u16::from_le_bytes([c, d])) << 5).to_le_bytes()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn an_x86_compare_takes_a_limit_or_none() {
      let isa = Isa::X86_64 { win64: true };
      let code = [5, 0x72, 0x2D, 0xC6];
      assert_eq!(compared(isa, code), Some(5));
      assert_eq!(with_compared(isa, code, Some(12)), [12, 0x72, 0x2D, 0xC6]);
      assert_eq!(with_compared(isa, code, Some(200)), [
         0x7F, 0x72, 0x2D, 0xC6
      ]);
      assert_eq!(with_compared(isa, code, None), [0xFF, 0x72, 0x2D, 0xC6]);
   }

   #[test]
   fn an_arm64_compare_takes_a_limit_or_the_most_it_holds() {
      // `cmp x1, #5`.
      let code = 0xF100_143F_u32.to_le_bytes();
      assert_eq!(compared(Isa::Aarch64, code), Some(5));
      let twelve = with_compared(Isa::Aarch64, code, Some(12));
      assert_eq!(twelve, 0xF100_303F_u32.to_le_bytes());
      let most = with_compared(Isa::Aarch64, code, None);
      assert_eq!(compared(Isa::Aarch64, most), Some(4095));
      // `subs x20, x9, #5`, which keeps its registers.
      let split = 0xF100_1534_u32.to_le_bytes();
      assert_eq!(compared(Isa::Aarch64, split), Some(5));
      let kept = with_compared(Isa::Aarch64, split, None);
      assert_eq!(kept, 0xF13F_FD34_u32.to_le_bytes());
      // `cmp w1, #5` and `cmp x1, #5, lsl #12`.
      assert_eq!(compared(Isa::Aarch64, 0x7100_143F_u32.to_le_bytes()), None);
      assert_eq!(compared(Isa::Aarch64, 0xF140_143F_u32.to_le_bytes()), None);
   }

   #[test]
   fn the_note_names_a_count() {
      let isa = Isa::X86_64 { win64: false };
      for count in 1..=127 {
         let code = with_noted(isa, [0; 4], count);
         assert_eq!(noted(isa, code), Some(f64::from(count).to_bits()));
      }
      // `mov x9, #0x4014000000000000`.
      let code = 0xD2E8_0289_u32.to_le_bytes();
      assert_eq!(noted(Isa::Aarch64, code), Some(NOTED));
      assert_eq!(with_noted(Isa::Aarch64, code, 5), code);
      for (count, named) in [(1, 1.0), (31, 31.0), (32, 32.0), (33, 32.0)] {
         let code = with_noted(Isa::Aarch64, code, count);
         assert_eq!(noted(Isa::Aarch64, code), Some(f64::to_bits(named)));
      }
      // `movz x9, #0x4014`.
      assert_eq!(noted(Isa::Aarch64, 0xD280_0289_u32.to_le_bytes()), None);
   }
}
