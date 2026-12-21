//! The profile badge list's cap of six badges, which the `show-all-badges`
//! tweak turns off.
//!
//! The badge list builder (`ops/badges.rs`, the code that loads
//! `"UserProfileBadgeList"`) lays its badges out through a small helper:
//! `(out, badges, collapse) -> out`. When `collapse` is set the helper
//! truncates the badge vector to six and stores `len.saturating_sub(6)` as
//! the overflow count, which the profile badge row and the account popout
//! show as a `+N` chip. Otherwise it keeps every badge and stores 0. The
//! patch makes the helper's `test collapse; je` jump whatever the flag, so
//! every badge is kept and the `+N` chip never shows, the same as the web
//! plugin dropping the overflow and the cap.

use iced_x86::{
   ConditionCode,
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   OpKind,
   Register,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Step,
   },
   locate::CodePatch,
};

/// The string the badge list builder loads.
const BADGE_LIST: &[u8] = b"UserProfileBadgeList";

/// How many badges the collapsed list keeps.
const CAP: u64 = 6;

/// The collapse branch of the layout helper: the `je` step and its decoding.
struct Collapse {
   branch: Step,
   insn:   Instruction,
}

/// The badge layout helper's collapse branch: the `je` after its
/// `test r8b, r8b`, whose fall-through truncates the badges to six and
/// whose target zeroes the overflow count.
fn collapse_branch(ix: &Index<'_>) -> Found<Collapse> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("show all badges has an x86-64 locator only".to_owned());
   }
   let loaders = ix.literal(BADGE_LIST).into_iter().collect::<Vec<_>>();
   if loaders.is_empty() {
      return Err("nothing loads \"UserProfileBadgeList\"".to_owned());
   }
   // The builder calls the layout, which calls the helper.
   let mut starts = Vec::new();
   for loader in &loaders {
      for layout in loader.calls() {
         starts.push(layout);
         if let Some(func) = ix.function(layout) {
            starts.extend(func.calls());
         }
      }
   }
   starts.sort_unstable();
   starts.dedup();
   let mut found = starts
      .into_iter()
      .filter_map(|start| ix.function(start))
      .filter_map(|func| collapse_in(ix, &func))
      .collect::<Vec<_>>();
   let sites = found.iter().map(|hit| hit.branch.at).collect::<Vec<_>>();
   crate::one("badge collapse branch", &sites)?;
   Ok(found.remove(0))
}

/// The collapse branch in `func`, when `func` is the layout helper.
///
/// The helper tests the flag in `r8b` once and branches on it with `je`,
/// at most a `mov` between them. The fall-through passes 6 in `rdx` to a
/// vector truncate (`mov rax, [rcx+10h]; sub rax, rdx; jbe`), or from
/// 2.0.101652 on truncates inline by storing 6 as the length at `+10h`, and
/// computes the overflow with `sub reg, 6; cmovae overflow, reg`. The branch
/// target zeroes that overflow register.
fn collapse_in(ix: &Index<'_>, func: &Func<'_>) -> Option<Collapse> {
   let steps = func.steps();
   let insns = steps
      .iter()
      .map(|step| decode(ix, step.at, usize::from(step.len)))
      .collect::<Option<Vec<_>>>()?;
   let tests = insns
      .iter()
      .enumerate()
      .filter(|(_, insn)| {
         insn.mnemonic() == Mnemonic::Test
            && insn.op0_register() == Register::R8L
            && insn.op1_register() == Register::R8L
      })
      .map(|(at, _)| at)
      .collect::<Vec<_>>();
   let [test] = tests[..] else {
      return None;
   };
   let gap = usize::from(insns.get(test + 1)?.mnemonic() == Mnemonic::Mov);
   let branch_at = test + 1 + gap;
   let branch = insns.get(branch_at)?;
   if branch.mnemonic() != Mnemonic::Je || branch.condition_code() != ConditionCode::e {
      return None;
   }
   let Op::Branch(target) = steps[branch_at].op else {
      return None;
   };
   let land = steps.iter().position(|step| step.at == target)?;
   if land <= branch_at {
      return None;
   }
   let zeroes = &insns[land];
   if zeroes.mnemonic() != Mnemonic::Xor
      || zeroes.op0_kind() != OpKind::Register
      || zeroes.op0_register() != zeroes.op1_register()
   {
      return None;
   }
   let fall = &insns[branch_at + 1..land];
   let fall_steps = &steps[branch_at + 1..land];
   let overflow = fall.windows(2).any(|pair| {
      pair[0].mnemonic() == Mnemonic::Sub
         && pair[0].op0_kind() == OpKind::Register
         && is_imm(&pair[0], 1, CAP)
         && pair[1].mnemonic() == Mnemonic::Cmovae
         && pair[1].op0_register().full_register() == zeroes.op0_register().full_register()
         && pair[1].op1_register() == pair[0].op0_register()
   });
   if !overflow {
      return None;
   }
   let inline_truncate = fall.iter().any(|insn| {
      insn.mnemonic() == Mnemonic::Mov
         && insn.op0_kind() == OpKind::Memory
         && insn.memory_index() == Register::None
         && insn.memory_displacement64() == 0x10
         && insn.memory_size().size() == 8
         && is_imm(insn, 1, CAP)
   });
   if inline_truncate {
      return Some(Collapse {
         branch: steps[branch_at],
         insn:   *branch,
      });
   }
   // 6 into rdx, by `push 6; pop rdx` or `mov edx, 6`.
   let six_in_rdx = fall.windows(2).any(|pair| {
      pair[0].mnemonic() == Mnemonic::Push
         && is_imm(&pair[0], 0, CAP)
         && pair[1].mnemonic() == Mnemonic::Pop
         && pair[1].op0_register() == Register::RDX
   }) || fall.iter().any(|insn| {
      insn.mnemonic() == Mnemonic::Mov
         && matches!(insn.op0_register(), Register::EDX | Register::RDX)
         && is_imm(insn, 1, CAP)
   });
   if !six_in_rdx {
      return None;
   }
   let calls = fall_steps
      .iter()
      .filter_map(|step| {
         match step.op {
            Op::Call(callee) => Some(callee),
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   let [callee] = calls[..] else {
      return None;
   };
   if !truncates(ix, callee) {
      return None;
   }
   Some(Collapse {
      branch: steps[branch_at],
      insn:   *branch,
   })
}

/// Whether the code at `at` starts like `Vec::truncate(rcx, rdx)`:
/// `mov rax, [rcx+10h]; sub rax, rdx; jbe`.
fn truncates(ix: &Index<'_>, at: usize) -> bool {
   let Some(code) = ix.image.read(at, 16) else {
      return false;
   };
   let mut decoder = Decoder::with_ip(64, code, at as u64, DecoderOptions::NONE);
   let load = decoder.decode();
   let sub = decoder.decode();
   let jbe = decoder.decode();
   load.mnemonic() == Mnemonic::Mov
      && load.op0_register() == Register::RAX
      && load.op1_kind() == OpKind::Memory
      && load.memory_base() == Register::RCX
      && load.memory_index() == Register::None
      && load.memory_displacement64() == 0x10
      && sub.mnemonic() == Mnemonic::Sub
      && sub.op0_register() == Register::RAX
      && sub.op1_register() == Register::RDX
      && jbe.mnemonic() == Mnemonic::Jbe
}

/// Whether operand `op` of `insn` is the immediate `value`.
fn is_imm(insn: &Instruction, op: u32, value: u64) -> bool {
   matches!(
      insn.op_kind(op),
      OpKind::Immediate8
         | OpKind::Immediate8to16
         | OpKind::Immediate8to32
         | OpKind::Immediate8to64
         | OpKind::Immediate16
         | OpKind::Immediate32
         | OpKind::Immediate32to64
   ) && insn.immediate(op) == value
}

/// The patch that keeps every badge: the collapse `je` becomes `jmp`, to the
/// uncollapsed path that stores a zero overflow.
pub fn show_all(ix: &Index<'_>) -> Found<CodePatch> {
   let Collapse { branch, insn } = collapse_branch(ix)?;
   // A short `je` becomes `jmp rel8`; a near `0F 84 rel32` becomes
   // `nop; jmp rel32`, whose displacement still ends where the `je`'s did.
   let patched: &[u8] = match (insn.mnemonic(), branch.len) {
      (Mnemonic::Je, 2) => &[0xEB],
      // Both bytes in one aligned word, so a thread runs the old or the new
      // jump whole.
      (Mnemonic::Je, 6) => &[0x90, 0xE9],
      (mnemonic, len) => {
         return Err(format!(
            "the badge collapse branch at {:#x} is a {len}-byte {mnemonic:?}",
            branch.at
         ));
      },
   };
   CodePatch::whole(ix, branch.at, patched)
}

/// The patch site, for `sigscan`.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   show_all(ix).map(|patch| format!("{patch:x?}"))
}

fn decode(ix: &Index<'_>, at: usize, len: usize) -> Option<Instruction> {
   let code = ix.image.read(at, len)?;
   Some(Decoder::with_ip(64, code, at as u64, DecoderOptions::NONE).decode())
}
