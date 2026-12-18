//! The site the `no-permission-lockout` tweak patches. Role and permission
//! edits skip the lockout prevention check ("Pretty sure you don't want to do
//! this").
//!
//! Before a permission overwrite is saved, the channel permission view works
//! out the user's own permissions after the edit and tests the ones the edit
//! takes away from them, `not rax; test rax, rbx; jne lockout`. The lockout
//! path defers the `SELF_DENY_PERMISSION_BODY` dialog through the workspace's
//! update closures, and the fall-through saves the edit. Windows 2.0.100825
//! has the test once among the functions that reach the dialog's builder.
//!
//! Windows 2.0.101321 works the answer out ahead, while the roles page lists
//! a role's permissions, in a helper whose answer the page keeps per
//! permission: 0 when the user lacks the permission (`not rax; test rax,
//! perm; jne`, to `xor eax, eax`), else 1 when the role losing it takes it
//! from the user too and 2 when it doesn't, branch-free as `mov r, rax; not
//! r; and r, perm; ..; xor eax, eax; cmp r, 1; adc al, 1`. A 1 opens the
//! self-deny dialog when the permission is turned off.

use std::collections::{
   HashSet,
   VecDeque,
};

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   OpKind,
   Register,
};
use phoenix_hook::pattern::Pattern;

use crate::{
   Found,
   index::{
      Index,
      Isa,
   },
   locate::CodePatch,
};

/// The most calls a function on the way from a check to its dialog has.
const FAN_IN: usize = 16;
/// The most functions and hops walked from a check to its dialog builder. The
/// path is eight hops on Windows: the workspace update, its closure, the
/// deferral, its boxing, the deferred call, the modal closure and the builder.
const WALK: usize = 4096;
const HOPS: usize = 10;
/// The pointer slots read around each address a function loads, where a
/// closure table keeps its call slots.
const SLOTS: std::ops::RangeInclusive<isize> = -4..=5;

/// `not rax; test rax, reg; jne rel32`.
const TEST: Pattern = Pattern::new("48 F7 D0 48 85 ?? 0F 85");
/// Where the `jne` sits in [`TEST`].
const BRANCH: usize = 6;
/// 101321's `xor eax, eax; cmp r64, 1; adc al, 1`, the 1-or-2 answer.
const ANSWER: Pattern = Pattern::new("31 C0 48 83 ?? 01 14 01");
/// Where the `adc al, 1` sits in [`ANSWER`].
const ADC: usize = 6;
/// `mov al, 2`: every permission the user has answers "safe to remove".
const SAFE: [u8; 2] = [0xB0, 0x02];

/// The `jne` to the lockout dialog, turned into `jo` (`0F 85` to `0F 80`),
/// which `test` leaves never taken, so the edit is saved whatever it takes
/// away from the user.
///
/// On 101321, the roles page answer's `adc al, 1` made `mov al, 2`, so no
/// permission the user has is kept from being removed.
pub fn lockout_check(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("permission lockout check: x86-64 only".to_owned());
   }
   let builder = ix
      .literal(b"SELF_DENY_PERMISSION_BODY")
      .one("self-deny dialog builder")?;
   let sites: Vec<usize> = ix
      .image
      .scan(TEST)
      .into_iter()
      .filter(|&hit| {
         ix.function(hit)
            .is_some_and(|func| reaches(ix, func.start, builder.start))
      })
      .map(|hit| hit + BRANCH)
      .collect();
   match sites[..] {
      [site] => Ok(vec![CodePatch::at(ix, site, &[0x0F, 0x80])?]),
      [] => {
         let answers = ix
            .image
            .scan(ANSWER)
            .into_iter()
            .filter(|&hit| lockout_answer(ix, hit))
            .collect::<Vec<_>>();
         let [answer] = answers[..] else {
            return Err(format!(
               "permission lockout check: 0 tests reach the self-deny dialog, expected 1, \
                and {} roles page answers compare the permissions a role takes away, \
                expected 1",
               answers.len()
            ));
         };
         Ok(vec![CodePatch::whole(ix, answer + ADC, &SAFE)?])
      },
      _ => {
         Err(format!(
            "permission lockout check: {} tests reach the self-deny dialog, expected 1",
            sites.len()
         ))
      },
   }
}

/// Whether the [`ANSWER`] at `hit` is the roles page's lockout answer: its
/// function opens with the [`TEST`] for a permission the user lacks, whose
/// `jne` answers 0, then masks the permission out of the user's permissions
/// after the edit into the register the answer compares.
fn lockout_answer(ix: &Index<'_>, hit: usize) -> bool {
   let Some(func) = ix.function(hit) else {
      return false;
   };
   let code: Vec<Instruction> = func
      .steps()
      .iter()
      .filter_map(|step| decode(ix, step.at, usize::from(step.len)))
      .collect();
   let Some(answer) = code.iter().position(|insn| insn.ip() == (hit + 2) as u64) else {
      return false;
   };
   let compared = code[answer].op0_register();
   if code[answer].mnemonic() != Mnemonic::Cmp || compared.size() != 8 {
      return false;
   }
   // `not rax; test rax, perm; jne zero`, with `xor eax, eax` at `zero`.
   let lacks = (0..answer.saturating_sub(2)).find_map(|at| {
      let [not, test, jne] = &code[at..at + 3] else {
         return None;
      };
      let tested = test.op1_register();
      let zero = code
         .iter()
         .find(|insn| insn.ip() == jne.near_branch_target())?;
      (not.mnemonic() == Mnemonic::Not
         && not.op0_register() == Register::RAX
         && test.mnemonic() == Mnemonic::Test
         && test.op0_register() == Register::RAX
         && test.op1_kind() == OpKind::Register
         && jne.mnemonic() == Mnemonic::Jne
         && zeroes_eax(zero))
      .then_some((at, tested))
   });
   let Some((test, perm)) = lacks else {
      return false;
   };
   // `not r; and r, perm` on the answer's register, after the test.
   (test + 3..answer).any(|at| {
      let [not, and] = &code[at..at + 2] else {
         return false;
      };
      not.mnemonic() == Mnemonic::Not
         && not.op0_register() == compared
         && and.mnemonic() == Mnemonic::And
         && and.op0_register() == compared
         && and.op1_kind() == OpKind::Register
         && and.op1_register() == perm
   })
}

/// Whether `insn` is `xor eax, eax`.
fn zeroes_eax(insn: &Instruction) -> bool {
   insn.mnemonic() == Mnemonic::Xor
      && insn.op0_register() == Register::EAX
      && insn.op1_register() == Register::EAX
}

fn decode(ix: &Index<'_>, at: usize, len: usize) -> Option<Instruction> {
   let code = ix.image.read(at, len)?;
   Some(Decoder::with_ip(64, code, at as u64, DecoderOptions::NONE).decode())
}

/// Whether `goal` is reached from `from` through calls and the closure
/// tables loaded on the way, keeping to functions with few callers.
pub(crate) fn reaches(ix: &Index<'_>, from: usize, goal: usize) -> bool {
   let mut seen = HashSet::from([from]);
   let mut queue = VecDeque::from([(from, 0)]);
   while let Some((start, hops)) = queue.pop_front() {
      if hops == HOPS {
         continue;
      }
      let Ok(func) = ix.func(start) else {
         continue;
      };
      let tables = func.loads().into_iter().flat_map(|target| {
         SLOTS.filter_map(move |slot| {
            let at = target.checked_add_signed(slot * 8)?;
            ix.image
               .read_usize(at)
               .filter(|&code| ix.image.is_function(code))
         })
      });
      for next in func.calls().into_iter().chain(tables) {
         if next == goal {
            return true;
         }
         if seen.len() < WALK && ix.call_sites(next).len() <= FAN_IN && seen.insert(next) {
            queue.push_back((next, hops + 1));
         }
      }
   }
   false
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   lockout_check(ix).map(|patches| format!("{patches:x?}"))
}
