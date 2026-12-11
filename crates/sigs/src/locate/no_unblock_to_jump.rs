//! The jump-to-message check the `no-unblock-to-jump` tweak lets through.
//!
//! Before a jump to a message, the client asks a gate whether it may go. The
//! gate reads a rejection the caller worked out from the author: allowed,
//! blocked, ignored, or a likely spammer (with whether the user moderates the
//! channel). Anything but allowed defers a dialog ("Soo... you blocked this
//! person", "You cannot jump to {name}'s message.", or the moderator's "Are you
//! sure?") and answers `false`, and the caller skips the jump.
//!
//! The dialog's builder loads the `UNBLOCK_TO_JUMP_BODY` key and dispatches on
//! the rejection through a jump table whose allowed case writes `None`. The
//! gate is generic, and Windows 2.0.100825 keeps five copies, one per kind of
//! view a jump starts from, each called once and tested with `test al, al;
//! je skip`.

use std::collections::{
   HashSet,
   VecDeque,
};

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
      Reg,
      Step,
      Value,
   },
   locate::CodePatch,
};

/// The steps a gate's head is decoded to, past a Win64 prologue.
const HEAD: usize = 16;
/// The most calls a function on the way from a gate to the dialog has. The
/// shared dialog wrapper has six, allocators and drops thousands.
const FAN_IN: usize = 16;
/// The most functions and hops walked from a gate to the dialog builder. The
/// path is eight hops on Windows: the deferral, its boxing, the deferred
/// call, the window update, its closure, the dialog wrapper and the builder.
const WALK: usize = 4096;
const HOPS: usize = 10;
/// The pointer slots read around each address a function loads: a closure
/// table is loaded at its start or a field in, with its call slots on either
/// side.
const SLOTS: std::ops::RangeInclusive<isize> = -4..=5;

/// The patches that let every jump through without a dialog, the builder's
/// first.
///
/// - The builder's `jmp reg` into its jump table becomes `jmp short` to the
///   allowed case, so no rejection builds a dialog.
/// - Each gate caller's `je skip` after `test al, al` becomes `jo`, which
///   `test` leaves never taken, so the jump goes ahead whatever the gate
///   answers. A short `je` (`74`) becomes `jo` (`70`), a near one (`0F 84`) `0F
///   80`, one byte each.
///
/// With the builder patched alone a rejected jump stays put with no dialog,
/// and with a caller patched alone the jump goes ahead under the dialog, so
/// [`crate::locate::apply_all`] can run in either order safely.
pub fn jump_gates(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the jump gates are only located on x86-64".into());
   }
   let builder = ix
      .literal(b"UNBLOCK_TO_JUMP_BODY")
      .one("unblock to jump dialog")?;
   let mut patches = vec![allowed_dispatch(ix, &builder.steps())?];
   let rejection = ix.isa.arg(1).ok_or("no second argument register")?;
   let gates = ix
      .heads(HEAD, |head| gate_head(ix, head, rejection).is_some())
      .into_iter()
      .filter(|gate| reaches(ix, gate.start, builder.start))
      .collect::<Vec<_>>();
   if gates.is_empty() {
      return Err(format!(
         "no jump gate reaches the dialog builder {builder:?}"
      ));
   }
   for gate in gates {
      let sites = ix.call_sites(gate.start);
      if sites.is_empty() {
         return Err(format!("jump gate {gate:?} has no caller"));
      }
      for site in sites {
         patches.push(caller_skip(ix, site)?);
      }
   }
   Ok(patches)
}

/// `Some` when `head` opens a gate: `mov r, [rejection]; mov rax, r; neg rax;
/// jo allowed`, where `allowed` is `neg r; seto al`, answering whether the
/// rejection's first word is the allowed niche, `i64::MIN`.
fn gate_head(ix: &Index<'_>, head: &[Step], rejection: Reg) -> Option<usize> {
   head.windows(4).find_map(|window| {
      let [load, copy, neg, jo] = window else {
         return None;
      };
      let Op::Load {
         reg,
         base,
         offset: 0,
         size: 8,
      } = load.op
      else {
         return None;
      };
      let Op::Branch(allowed) = jo.op else {
         return None;
      };
      let shaped = base == rejection
         && matches!(copy.op, Op::Move { dst: 0, src } if src == reg)
         && matches!(neg.native, Native::X86(Mnemonic::Neg))
         && neg.writes & 1 != 0
         && matches!(jo.native, Native::X86(Mnemonic::Jo));
      let rex = 0x48 | reg >> 3;
      let answer = [rex, 0xF7, 0xD8 | (reg & 7), 0x0F, 0x90, 0xC0];
      (shaped && ix.image.read(allowed, answer.len()) == Some(&answer[..])).then_some(allowed)
   })
}

/// Whether `goal` is reached from `from` through calls and the closure
/// tables loaded on the way, keeping to functions with few callers.
fn reaches(ix: &Index<'_>, from: usize, goal: usize) -> bool {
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

/// Turns the builder's `jmp reg` into its jump table into a short jump to
/// the case that writes `None`, `mov qword [out], -1`.
fn allowed_dispatch(ix: &Index<'_>, steps: &[Step]) -> Found<CodePatch> {
   let out = ix.isa.arg(0).ok_or("no first argument register")?;
   let at = steps
      .iter()
      .position(|step| {
         matches!(step.native, Native::X86(Mnemonic::Jmp))
            && matches!(step.op, Op::Other)
            && step.len == 2
      })
      .ok_or("no jump table dispatch in the unblock to jump dialog")?;
   let dispatch = &steps[at];
   let table = steps[..at]
      .iter()
      .rev()
      .find_map(|step| {
         match step.op {
            Op::Addr { target, .. } => Some(target),
            _ => None,
         }
      })
      .ok_or_else(|| format!("no jump table before the dispatch at {:#x}", dispatch.at))?;
   let first = ix
      .image
      .read(table, 4)
      .and_then(|bytes| bytes.try_into().ok())
      .map(i32::from_le_bytes)
      .ok_or_else(|| format!("jump table {table:#x} is unmapped"))?;
   let allowed = table
      .checked_add_signed(first as isize)
      .ok_or("jump table case out of range")?;
   // The builder moves its out pointer off the argument register first.
   let out = steps[..at]
      .iter()
      .find_map(|step| {
         match step.op {
            Op::Move { dst, src } if src == out => Some(dst),
            _ => None,
         }
      })
      .unwrap_or(out);
   let writes_none = steps.iter().any(|step| {
      step.at == allowed
         && matches!(step.op, Op::Store {
            value: Value::Imm(u64::MAX),
            base,
            offset: 0,
            size: 8,
         } if base == out)
   });
   if !writes_none {
      return Err(format!("jump table case {allowed:#x} writes no None"));
   }
   let rel = allowed
      .checked_sub(dispatch.at + 2)
      .and_then(|rel| i8::try_from(rel).ok())
      .ok_or_else(|| format!("the allowed case {allowed:#x} is out of a short jump's reach"))?;
   // Both bytes in one aligned word, so a thread runs the old or the new
   // jump whole.
   if dispatch.at % 8 == 7 {
      return Err(format!(
         "the dispatch at {:#x} straddles a word",
         dispatch.at
      ));
   }
   CodePatch::at(ix, dispatch.at, &[0xEB, rel.to_le_bytes()[0]])
}

/// Turns the `je skip` after `test al, al` behind the gate call at `site`
/// into a `jo` that `test` leaves untaken.
fn caller_skip(ix: &Index<'_>, site: usize) -> Found<CodePatch> {
   let caller = ix
      .function(site)
      .ok_or_else(|| format!("jump gate call {site:#x} is in no function"))?;
   let steps = caller.steps();
   let at = steps
      .iter()
      .position(|step| step.at == site)
      .ok_or_else(|| format!("jump gate call {site:#x} does not decode"))?;
   let [test, skip] = steps
      .get(at + 1..at + 3)
      .and_then(|pair| <&[Step; 2]>::try_from(pair).ok())
      .ok_or_else(|| format!("nothing follows the jump gate call {site:#x}"))?;
   if ix.image.read(test.at, 2) != Some(&[0x84, 0xC0][..]) || !matches!(skip.op, Op::Branch(_)) {
      return Err(format!(
         "the jump gate call {site:#x} is not tested with test al, al; je"
      ));
   }
   match ix.image.read(skip.at, 2) {
      Some([0x74, _]) => CodePatch::at(ix, skip.at, &[0x70]),
      Some([0x0F, 0x84]) => CodePatch::at(ix, skip.at + 1, &[0x80]),
      _ => Err(format!("the jump gate test at {:#x} is no je", skip.at)),
   }
}
