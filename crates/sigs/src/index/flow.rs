//! Register values through a function's steps, walked forward once.
//!
//! - A call clobbers the ISA's caller-saved registers, through a register or a
//!   slot too.
//! - A register an instruction writes without its [`Op`] saying how becomes
//!   [`Val::Unknown`].
//! - A branch target starts from what every earlier branch to it agrees on, met
//!   with the fall-through unless a jump or return ends it. Back edges and jump
//!   tables end the fall-through but are not followed.

use std::{
   borrow::Cow,
   collections::HashMap,
};

use crate::index::{
   Isa,
   Native,
   Op,
   Reg,
   Step,
   Value,
};

/// What a register holds before a step, as far as the walk can tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Val {
   #[default]
   Unknown,
   /// The stack pointer at entry plus this.
   Stack(isize),
   /// The word loaded from the stack slot at entry `sp` plus `slot`, plus
   /// `bias`.
   Spilled {
      slot: isize,
      bias: isize,
   },
   Addr(usize),
   Imm(u64),
   /// What the first call returned plus this, in [`walk_returned`].
   Returned(isize),
}

impl Val {
   const fn offset(self, by: isize) -> Self {
      match self {
         Self::Stack(at) => Self::Stack(at + by),
         Self::Spilled { slot, bias } => {
            Self::Spilled {
               slot,
               bias: bias + by,
            }
         },
         Self::Addr(at) => Self::Addr(at.wrapping_add_signed(by)),
         Self::Returned(at) => {
            match at.checked_add(by) {
               Some(at) => Self::Returned(at),
               None => Self::Unknown,
            }
         },
         Self::Unknown | Self::Imm(_) => Self::Unknown,
      }
   }

   const fn loaded(self, offset: isize) -> Self {
      match self {
         Self::Stack(at) => {
            Self::Spilled {
               slot: at + offset,
               bias: 0,
            }
         },
         _ => Self::Unknown,
      }
   }
}

/// Each register's value, indexed by [`Reg`].
pub type Regs = [Val; 32];

/// The immediate a store of `value` writes, as far as `regs` tell.
#[cfg(desktop_locators)]
pub(crate) fn imm_of(value: Value, regs: &Regs) -> Option<u64> {
   match value {
      Value::Imm(imm) => Some(imm),
      Value::Reg(reg) => {
         match regs[usize::from(reg)] {
            Val::Imm(imm) => Some(imm),
            _ => None,
         }
      },
   }
}

/// A direct call, or one [`Op`] leaves as [`Op::Other`] since its target
/// is only in a register or memory.
#[must_use]
pub const fn calls(step: &Step) -> bool {
   match step.native {
      _ if matches!(step.op, Op::Call(_)) => true,
      #[cfg(desktop_locators)]
      Native::X86(iced_x86::Mnemonic::Call) => true,
      Native::Arm64(phoenix_hook::arm64::Insn::Blr { .. }) => true,
      // `blx rm`.
      Native::Thumb(word) => word >> 16 == 0 && word & 0xFF87 == 0x4780,
      _ => false,
   }
}

/// An indirect jump, a jump table or a tail call through a register, which
/// [`Op`] leaves as [`Op::Other`].
pub(crate) const fn jumps_away(step: &Step) -> bool {
   match step.native {
      #[cfg(desktop_locators)]
      Native::X86(iced_x86::Mnemonic::Jmp) => matches!(step.op, Op::Other),
      Native::Arm64(phoenix_hook::arm64::Insn::Br { .. }) => true,
      // `bx rm`.
      Native::Thumb(word) => word >> 16 == 0 && word & 0xFF87 == 0x4700,
      _ => false,
   }
}

fn meet(into: &mut Regs, other: &Regs) {
   for (mine, theirs) in into.iter_mut().zip(other) {
      if mine != theirs {
         *mine = Val::Unknown;
      }
   }
}

/// Calls `visit(index, step, regs)` for each step with the registers before
/// it, `sp` starting at `Val::Stack(0)`.
pub fn walk(isa: Isa, steps: &[Step], visit: impl FnMut(usize, &Step, &Regs)) {
   walk_from(isa, steps, false, visit);
}

/// [`walk`], with the first call's return register as `Val::Returned(0)`.
pub fn walk_returned(isa: Isa, steps: &[Step], visit: impl FnMut(usize, &Step, &Regs)) {
   walk_from(isa, steps, true, visit);
}

fn walk_from(
   isa: Isa,
   steps: &[Step],
   mut returned: bool,
   mut visit: impl FnMut(usize, &Step, &Regs),
) {
   let sp = usize::from(isa.sp());
   let mut regs = [Val::Unknown; 32];
   regs[sp] = Val::Stack(0);
   let mut incoming = HashMap::<usize, Regs>::new();
   let mut ended = false;
   for (index, step) in steps.iter().enumerate() {
      if let Some(joined) = incoming.remove(&step.at) {
         if ended {
            regs = joined;
         } else {
            meet(&mut regs, &joined);
         }
      }
      ended = false;
      visit(index, step, &regs);

      let before = regs;
      for (reg, val) in regs.iter_mut().enumerate() {
         if step.writes & 1 << reg != 0 {
            *val = Val::Unknown;
         }
      }
      let mut set = |reg: Reg, val: Val| regs[usize::from(reg)] = val;
      let of = |reg: Reg| before[usize::from(reg)];
      match step.op {
         Op::Addr { reg, target } => set(reg, Val::Addr(target)),
         Op::Imm { reg, value } => set(reg, Val::Imm(value)),
         Op::Move { dst, src } => set(dst, of(src)),
         Op::Offset { reg, base, offset } => set(reg, of(base).offset(offset)),
         Op::Load {
            reg, base, offset, ..
         } => set(reg, of(base).loaded(offset)),
         Op::LoadIndexed { reg, .. } => set(reg, Val::Unknown),
         Op::LoadPair {
            regs: [first, second],
            base,
            offset,
            size,
         } => {
            set(first, of(base).loaded(offset));
            set(second, of(base).loaded(offset + isize::from(size)));
         },
         Op::Branch(target) => {
            incoming
               .entry(target)
               .and_modify(|joined| meet(joined, &regs))
               .or_insert(regs);
         },
         Op::Jump(target) => {
            incoming
               .entry(target)
               .and_modify(|joined| meet(joined, &regs))
               .or_insert(regs);
            ended = true;
         },
         Op::Ret => ended = true,
         _ => ended = jumps_away(step),
      }
      if calls(step) && !probes_stack(isa, steps, index) {
         for (reg, val) in regs.iter_mut().enumerate() {
            if isa.caller_saved() & 1 << reg != 0 {
               *val = Val::Unknown;
            }
         }
         if returned {
            returned = false;
            regs[usize::from(isa.ret())] = Val::Returned(0);
         }
      }
      if let Some((reg, by)) = step.writeback {
         regs[usize::from(reg)] = before[usize::from(reg)].offset(by);
      }
   }
}

/// Calls `visit(step, holds)` for each step with what carries `entry`'s value.
///
/// `holds(reg)` tells whether `reg` carries the value `entry` held on entry: a
/// copy of it, or a reload of a slot it was spilled to through a base register
/// left alone since (pairs included). A call clobbers the caller-saved copies.
pub fn follow(
   isa: Isa,
   steps: &[Step],
   entry: Reg,
   mut visit: impl FnMut(&Step, &dyn Fn(Reg) -> bool),
) {
   follow_once(isa, steps, &[vec![(entry, 0)]], None, |step, held| {
      visit(step, &|reg| held.iter().any(|held| held.0 == reg));
   });
}

/// [`follow`] on every path, addresses offset from `entry` included.
///
/// A branch target also gets every copy and spill a branch to it carries, and
/// nothing is carried past a return or a jump, so `held(reg)` gives each
/// offset from `entry` that `reg` may hold on some path, rather than only on
/// the one laid out before.
///
/// Returns whether that is every offset. When it is not, because a loop moves
/// the address on or a step copies it where [`Op`] doesn't tell, a register
/// may hold one more, so callers have to refuse the function.
///
/// A load through an index into the frame, `lea r12, [rsp + rcx * 8]; mov rax,
/// [r12]`, is taken for one from a local array, not from a slot a register was
/// saved in: the compiler only reaches those at their own offset, and builds
/// walk arrays next to them.
#[cfg(desktop_locators)]
#[must_use]
pub fn follow_any(
   isa: Isa,
   steps: &[Step],
   entry: Reg,
   mut visit: impl FnMut(&Step, &dyn Fn(Reg) -> Vec<isize>),
) -> bool {
   follow_seeds(isa, steps, &[vec![(entry, 0)]], |step, held| {
      visit(step, &|reg| held.iter().filter(|held| held.0 == reg).map(|held| held.1).collect());
   })
}

/// [`follow_any`] of what `seeds` says the registers hold before each step,
/// none past its end.
#[cfg(desktop_locators)]
#[must_use]
pub fn follow_seeds(
   isa: Isa,
   steps: &[Step],
   seeds: &[Vec<Held>],
   mut visit: impl FnMut(&Step, &[Held]),
) -> bool {
   let mut incoming = Incoming::default();
   for _ in 0..PASSES {
      if !follow_once(isa, steps, seeds, Some(&mut incoming), |_, _| ()) {
         break;
      }
   }
   let learned = follow_once(isa, steps, seeds, Some(&mut incoming), &mut visit);
   !learned && !incoming.lost
}

/// A register and an offset from what is followed that it may hold.
pub type Held = (Reg, isize);

/// A slot at a base register's offset, and the offset from `entry` saved in
/// it.
type Saved = (Reg, isize, isize);

/// What is held and spilled at a place.
#[derive(Default)]
struct Facts {
   held:   Vec<Held>,
   spills: Vec<Saved>,
   /// The registers that may hold an address in the frame, and its offset
   /// from the stack pointer: a slot is the same one through each of them.
   frames: Vec<Held>,
   /// The registers outside the frame a slot was saved through, a bit each,
   /// and [`GONE`] once one of them holds something else: any other register
   /// may point at the same slot.
   outside: u64,
   /// The registers that may hold something [`Facts::frames`] doesn't tell of,
   /// a bit each. None where no path is known to come from.
   elsewhere: u64,
}

/// [`Facts::outside`]'s bit for a slot no register is known to reach.
const GONE: u64 = 1 << 32;

impl Facts {
   /// Drops the spills a write of `bytes` at `base + offset` lands on. A pair
   /// of W registers writes eight bytes total. A spill immediately past them
   /// survives, but a write to either half of the spill kills it.
   fn overwrite(&mut self, sp: u8, (base, offset, bytes): (u8, isize, isize)) {
      let apart = |slot: isize, offset: isize| slot + 8 <= offset || offset + bytes <= slot;
      let mut spills = std::mem::take(&mut self.spills);
      let in_frame = self.frame_slot(sp, base, offset);
      spills.retain(|&(reg, slot, _)| {
         (reg != base || apart(slot, offset))
            && in_frame
               .zip(self.frame_slot(sp, reg, slot))
               .is_none_or(|(offset, slot)| apart(slot, offset))
      });
      self.spills = spills;
   }

   /// Adds `other`'s facts, and tells whether any was new.
   fn merge(&mut self, other: &Self) -> bool {
      let counts = |facts: &Self| {
         (
            facts.held.len(),
            facts.spills.len(),
            facts.frames.len(),
            facts.outside,
            facts.elsewhere,
         )
      };
      let before = counts(self);
      self.outside |= other.outside;
      self.elsewhere |= other.elsewhere;
      self.held.extend(&other.held);
      self.spills.extend(&other.spills);
      self.frames.extend(&other.frames);
      self.dedup();
      before != counts(self)
   }

   /// Leaves each fact once.
   fn dedup(&mut self) {
      for facts in [&mut self.held, &mut self.frames] {
         facts.sort_unstable();
         facts.dedup();
      }
      self.spills.sort_unstable();
      self.spills.dedup();
   }

   /// Whether `base` is no known address in the frame.
   fn is_outside(&self, sp: Reg, base: Reg) -> bool {
      base != sp && !self.frames.iter().any(|held| held.0 == base)
   }

   /// The offset from the stack pointer of what is at `base + offset`, when it
   /// is the same one on every path.
   fn frame_slot(&self, sp: Reg, base: Reg, offset: isize) -> Option<isize> {
      if base == sp {
         return Some(offset);
      }
      if self.elsewhere & 1 << base != 0 {
         return None;
      }
      let mut held = self.frames.iter().filter(|held| held.0 == base);
      match (held.next(), held.next()) {
         (Some(&(_, by)), None) => Some(offset.wrapping_add(by)),
         _ => None,
      }
   }

   /// Whether `step` may copy what is held somewhere not followed, with
   /// `spills` the [`Self::reachable_spills`].
   fn loses(&self, sp: Reg, step: &Step, spills: &[Saved]) -> bool {
      self.held.iter().any(|&(reg, _)| step.untraced & 1 << reg != 0)
         || step
            .untraced_load
            .is_some_and(|read| spills.iter().any(|&(base, slot, _)| read.reaches(base, slot)))
         || step.moves_sp && self.spills.iter().any(|&(base, ..)| base == sp)
         || self.loads_unknown_slot(sp, step)
         // A slot's base moved by an amount nobody knows may still reach it.
         || spills
            .iter()
            .any(|&(base, ..)| step.untraced & step.writes & 1 << base != 0)
   }

   /// Whether `step` loads a word that may be a slot saved through a register
   /// other than the one it loads through.
   fn loads_unknown_slot(&self, sp: Reg, step: &Step) -> bool {
      let base = match step.op {
         Op::Load { base, size: 8, .. } | Op::LoadPair { base, size: 8, .. } => Some(base),
         _ => step.untraced_load.map(|read| read.base),
      };
      base.is_some_and(|base| self.outside & !(1 << base) != 0 && self.is_outside(sp, base))
   }

   /// Notes the slots `step` just `saved` outside the frame, and the bases
   /// that no longer reach theirs.
   fn track_outside(&mut self, isa: Isa, step: &Step, saved: &[Saved], returns: bool) {
      for &(base, ..) in saved {
         if self.is_outside(isa.sp(), base) {
            self.outside |= 1 << base;
         }
      }
      let mut lost = u64::from(step.writes);
      if returns {
         lost |= u64::from(isa.caller_saved());
      }
      if let Some((reg, _)) = moved_base(step) {
         lost &= !(1 << reg);
      }
      if self.outside & lost != 0 {
         self.outside = self.outside & !lost | GONE;
      }
   }

   /// The spills, those in the frame once more from each register that may
   /// hold an address in it.
   fn reachable_spills(&self, sp: Reg) -> Cow<'_, [Saved]> {
      if self.frames.is_empty() || self.spills.is_empty() {
         return Cow::Borrowed(&self.spills);
      }
      let mut spills = self.spills.clone();
      for &(reg, by) in &self.frames {
         spills.extend(
            self
               .spills
               .iter()
               .filter(|&&(base, ..)| base == sp)
               .map(|&(_, slot, at)| (reg, slot.wrapping_sub(by), at)),
         );
      }
      Cow::Owned(spills)
   }

   /// Notes the frame addresses `step` leaves in registers.
   fn track_frames(&mut self, isa: Isa, step: &Step, returns: bool) {
      let of = |from: Reg| {
         let own = (from == isa.sp()).then_some(0);
         let held = self.frames.iter().filter(move |held| held.0 == from).map(|held| held.1);
         own.into_iter().chain(held)
      };
      let unsure = |from: Reg| from != isa.sp() && self.elsewhere & 1 << from != 0;
      let mut found: Vec<Held> = Vec::new();
      let mut sure = 0;
      match step.op {
         Op::Move { dst, src } => {
            found.extend(of(src).map(|at| (dst, at)));
            sure |= u64::from(!unsure(src)) << dst;
         },
         Op::Offset { reg, base, offset } => {
            found.extend(of(base).map(|at| (reg, at.wrapping_add(offset))));
            sure |= u64::from(!unsure(base)) << reg;
         },
         Op::Select {
            dst,
            if_true,
            if_false,
            increment,
            size: 8,
            ..
         } => {
            let by = isize::from(increment);
            found.extend(of(if_true).map(|at| (dst, at)));
            found.extend(of(if_false).map(|at| (dst, at.wrapping_add(by))));
            sure |= u64::from(!unsure(if_true) && !unsure(if_false)) << dst;
         },
         _ => {},
      }
      if let Some((reg, by)) = step.writeback {
         found.extend(of(reg).map(|at| (reg, at.wrapping_add(by))));
         sure |= u64::from(!unsure(reg)) << reg;
      }
      self.elsewhere |= u64::from(step.writes);
      if returns {
         self.elsewhere |= u64::from(isa.caller_saved());
      }
      self.elsewhere &= !sure;
      self.frames.retain(|&(reg, _)| {
         step.writes & 1 << reg == 0 && !(returns && isa.caller_saved() & 1 << reg != 0)
      });
      self.frames.extend(found.into_iter().filter(|&(reg, _)| reg != isa.sp()));
      // The same addresses, from where the stack pointer is now.
      if let Some((_, by)) = moved_base(step).filter(|&(reg, _)| reg == isa.sp()) {
         for (_, at) in &mut self.frames {
            *at = at.wrapping_sub(by);
         }
      } else if step.moves_sp || step.writes & 1 << isa.sp() != 0 {
         self.frames.clear();
         self.elsewhere = u64::MAX;
      }
   }
}

/// What the branches and jumps of a function carry to where they go.
#[derive(Default)]
struct Incoming {
   targets:  HashMap<usize, Facts>,
   /// What an indirect jump carries: a jump table's arms are not known, so it
   /// may reach any step past the block the function opens with.
   indirect: Facts,
   /// Whether a step may have copied what is held somewhere not followed.
   lost:     bool,
}

/// How often [`follow_any`] goes over a function to carry facts back along its
/// jumps, one more jump each time. A loop that moves an address on finds a new
/// offset every time, so this never settles there.
#[cfg(desktop_locators)]
const PASSES: usize = 16;

/// What `step` writes to memory, as the base, the offset and the bytes. A
/// vector store only counts with `any`.
fn written(step: &Step, any: bool) -> Option<(u8, isize, isize)> {
   match step.op {
      Op::Store {
         base, offset, size, ..
      } => Some((base, offset, isize::from(size))),
      Op::StorePair {
         base, offset, size, ..
      } => Some((base, offset, 2 * isize::from(size))),
      Op::VecStore {
         base, offset, size, ..
      } if any => Some((base, offset, isize::from(size))),
      Op::VecStorePair {
         base, offset, size, ..
      } if any => Some((base, offset, 2 * isize::from(size))),
      _ => None,
   }
}

/// Whether the epilogue that began when `popped` was set still runs after `step`.
const fn pops(sp: u8, step: &Step, popped: bool) -> bool {
   match step.op {
      Op::Offset {
         reg,
         base,
         offset: 1..,
      } if reg == sp && base == reg => true,
      Op::Ret | Op::Jump(_) => false,
      _ => popped && !jumps_away(step),
   }
}

/// Goes over `steps` once and tells whether `incoming` learned anything. With
/// no `incoming`, every step follows from the one laid out before it.
fn follow_once(
   isa: Isa,
   steps: &[Step],
   seeds: &[Vec<Held>],
   mut incoming: Option<&mut Incoming>,
   mut visit: impl FnMut(&Step, &[Held]),
) -> bool {
   let any = incoming.is_some();
   let mut learned = false;
   let mut branched = false;
   // Set from an arm64 epilogue's move of `sp` to its return, where a spill's
   // offset holds one of the caller's registers. With `incoming`, the spills
   // move with `sp` instead.
   let mut popped = false;
   let mut now = Facts {
      elsewhere: u64::MAX,
      ..Facts::default()
   };
   for (index, step) in steps.iter().enumerate() {
      if let Some(facts) = incoming.as_ref().and_then(|incoming| incoming.targets.get(&step.at)) {
         now.merge(facts);
      }
      if let Some(incoming) = incoming.as_ref().filter(|_| branched) {
         now.merge(&incoming.indirect);
      }
      if let Some(seeds) = seeds.get(index) {
         let new = seeds.iter().filter(|held| !now.held.contains(held)).copied().collect::<Vec<_>>();
         now.held.extend(new);
      }
      visit(step, &now.held);
      let mut spills = now.reachable_spills(isa.sp());
      if popped {
         spills.to_mut().retain(|&(base, ..)| base != isa.sp());
      }
      if let Some(incoming) = incoming.as_deref_mut() {
         incoming.lost |= now.loses(isa.sp(), step, &spills);
      }
      let (mut spilled, aliases) = carried(step, &now.held, &spills, any);
      drop(spills);
      let returns = calls(step) && !probes_stack(isa, steps, index);
      if any {
         now.track_outside(isa, step, &spilled, returns);
      }
      // A slot saved through another register is one of the frame's, too.
      let in_frame = spilled
         .iter()
         .flat_map(|&(base, slot, at)| {
            now.frames
               .iter()
               .filter(move |held| held.0 == base)
               .map(move |&(_, by)| (isa.sp(), slot.wrapping_add(by), at))
         })
         .collect::<Vec<_>>();
      // Known by its slots alone, so writes to those slots replace it on
      // every path a write reaches.
      spilled.retain(|&(base, ..)| {
         base == isa.sp()
            || now.elsewhere & 1 << base != 0
            || !now.frames.iter().any(|held| held.0 == base)
      });
      spilled.extend(in_frame);
      if let Some(written) = written(step, any) {
         now.overwrite(isa.sp(), written);
      }
      // A store through an index can land on any slot, or on none: what the
      // slots hold is no longer known, but on some path it is still there.
      if !any && let Some(base) = step.indexed_store {
         now.spills.retain(|&(reg, ..)| reg != base);
      }
      now.held.retain(|&(reg, _)| step.writes & 1 << reg == 0);
      if returns {
         now.held
            .retain(|&(reg, _)| isa.caller_saved() & 1 << reg == 0);
      }
      let moved = moved_base(step).filter(|_| any);
      now.spills.retain(|&(base, ..)| {
         step.writes & 1 << base == 0 || moved.is_some_and(|(reg, _)| reg == base)
      });
      now.spills.extend(spilled);
      // The same slots, from where their base is now.
      if let Some((reg, by)) = moved {
         for (_, slot, _) in now.spills.iter_mut().filter(|&&mut (base, ..)| base == reg) {
            *slot = slot.wrapping_sub(by);
         }
      }
      if any && step.moves_sp {
         now.spills.retain(|&(base, ..)| base != isa.sp());
      }
      now.held.extend(aliases);
      if any {
         now.track_frames(isa, step, returns);
         now.dedup();
      }
      let Some(incoming) = incoming.as_deref_mut() else {
         popped = pops(isa.sp(), step, popped);
         continue;
      };
      let away = jumps_away(step);
      branched |= away || matches!(step.op, Op::Branch(_) | Op::Jump(_) | Op::Ret);
      if let Op::Branch(target) | Op::Jump(target) = step.op {
         learned |= incoming.targets.entry(target).or_default().merge(&now);
      } else if away {
         learned |= incoming.indirect.merge(&now);
      }
      // Nothing runs on past an ending, so what follows only has what is
      // carried to it.
      if away || matches!(step.op, Op::Jump(_) | Op::Ret) {
         now = Facts::default();
      }
   }
   learned
}

/// The register `step` moves by a constant, and by how much.
const fn moved_base(step: &Step) -> Option<(Reg, isize)> {
   match (step.writeback, step.op) {
      (Some(moved), _) => Some(moved),
      (None, Op::Offset { reg, base, offset }) if reg == base => Some((reg, offset)),
      _ => None,
   }
}

/// The slots `step` saves what is `held` in, and the registers it copies or
/// reloads it to, `derived` addresses included.
fn carried(
   step: &Step,
   held: &[Held],
   spills: &[Saved],
   derived: bool,
) -> (Vec<Saved>, Vec<Held>) {
   let of = |from: Reg| {
      held
         .iter()
         .filter(move |&&(reg, _)| reg == from)
         .map(|&(_, at)| at)
   };
   let reload = |to: Reg, from: Reg, slot: isize| {
      spills
         .iter()
         .filter(move |&&(base, offset, _)| (base, offset) == (from, slot))
         .map(move |&(.., at)| (to, at))
   };
   let mut saved = Vec::new();
   let mut aliases = Vec::new();
   match step.op {
      Op::Store {
         value: Value::Reg(value),
         base,
         offset,
         size: 8,
      } => saved.extend(of(value).map(|at| (base, offset, at))),
      Op::StorePair {
         values: [first, second],
         base,
         offset,
         size: 8,
      } => {
         saved.extend(of(first).map(|at| (base, offset, at)));
         saved.extend(of(second).map(|at| (base, offset + 8, at)));
      },
      Op::Move { dst, src } => aliases.extend(of(src).map(|at| (dst, at))),
      Op::Offset { reg, base, offset } if derived => {
         aliases.extend(of(base).map(|at| (reg, at.wrapping_add(offset))));
      },
      Op::Select {
         dst,
         if_true,
         if_false,
         increment,
         size: 8,
         ..
      } if derived => {
         let by = isize::from(increment);
         aliases.extend(of(if_true).map(|at| (dst, at)));
         aliases.extend(of(if_false).map(|at| (dst, at.wrapping_add(by))));
      },
      Op::Load {
         reg,
         base,
         offset,
         size: 8,
      } => aliases.extend(reload(reg, base, offset)),
      Op::LoadPair {
         regs: [first, second],
         base,
         offset,
         size: 8,
      } => {
         aliases.extend(reload(first, base, offset));
         aliases.extend(reload(second, base, offset + 8));
      },
      _ => {},
   }
   if derived && let Some((reg, by)) = step.writeback {
      aliases.extend(of(reg).map(|at| (reg, at.wrapping_add(by))));
   }
   (saved, aliases)
}

/// Whether the call at `steps[index]` is Windows' `__chkstk`, which a frame
/// over a page opens with as `mov eax, size; call __chkstk` on x86-64 (keeping
/// every register but `rax`) and `mov x15, size / 16; bl __chkstk` on arm64
/// (keeping all but `x16` and `x17`).
#[cfg(desktop_locators)]
pub(crate) fn probes_stack(isa: Isa, steps: &[Step], index: usize) -> bool {
   let size = match isa {
      Isa::X86_64 { win64: true } => isa.ret(),
      Isa::Aarch64 => 15,
      _ => return false,
   };
   index
      .checked_sub(1)
      .and_then(|at| steps.get(at))
      .is_some_and(|before| matches!(before.op, Op::Imm { reg, .. } if reg == size))
}

#[cfg(not(desktop_locators))]
pub(crate) const fn probes_stack(_isa: Isa, _steps: &[Step], _index: usize) -> bool {
   false
}

/// Where `steps` first read or write through what `entry` held on entry.
#[must_use]
pub fn dereferenced(isa: Isa, steps: &[Step], entry: Reg) -> Option<usize> {
   let mut found = None;
   follow(isa, steps, entry, |step, holds| {
      if found.is_none() && base(step.op).is_some_and(holds) {
         found = Some(step.at);
      }
   });
   found
}

/// The register `op` reads or writes memory through.
#[must_use]
pub const fn base(op: Op) -> Option<Reg> {
   match op {
      Op::Load { base, .. }
      | Op::LoadIndexed { base, .. }
      | Op::Store { base, .. }
      | Op::LoadPair { base, .. }
      | Op::StorePair { base, .. }
      | Op::VecLoad { base, .. }
      | Op::VecStore { base, .. }
      | Op::VecLoadPair { base, .. }
      | Op::VecStorePair { base, .. }
      | Op::CmpMem { base, .. }
      | Op::TestMem { base, .. }
      | Op::Atomic { base, .. } => Some(base),
      _ => None,
   }
}

#[test]
fn paired_word_store_only_kills_overlapping_spills() {
   use crate::index::test_image::{BASE, arm64};

   for (pair, survives) in [(0x2905_5A77, true), (0x2905_DA77, false)] {
      let code = [
         0xF900_1A68, // str x8, [x19, #48]
         0x9400_0010, // bl
         pair,        // stp w23, w22, [x19, #40] or [x19, #44]
         0xF940_1A68, // ldr x8, [x19, #48]
         0xD65F_03C0, // ret
      ];
      arm64(&code, |ix| {
         let steps = ix.func(BASE).unwrap().steps();
         let mut held = None;
         follow(ix.isa, &steps, 8, |step, holds| {
            if step.op == Op::Ret {
               held = Some(holds(8));
            }
         });
         assert_eq!(held, Some(survives));
      });
   }
}

#[cfg(desktop_locators)]
#[test]
fn a_store_through_an_index_may_replace_a_spill() {
   use phoenix_hook::image::Format;

   use crate::index::{
      Index,
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // mov [rsp + 0x20], rdi; `store`; mov rax, [rsp + 0x20]; ret
   let reloads = |store: &[u8]| {
      let code = [
         &[0x48, 0x89, 0x7C, 0x24, 0x20][..],
         store,
         &[0x48, 0x8B, 0x44, 0x24, 0x20, 0xC3],
      ]
      .concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, end);
      let (mut held, mut may_hold) = (None, None);
      follow(ix.isa, &steps, 7, |step, holds| {
         if step.op == Op::Ret {
            held = Some(holds(0));
         }
      });
      assert!(follow_any(ix.isa, &steps, 7, |step, holds| {
         if step.op == Op::Ret {
            may_hold = Some(holds(0) == [0]);
         }
      }));
      (held, may_hold)
   };
   // mov [rsp + rax + 0x20], rdx
   assert_eq!(reloads(&[0x48, 0x89, 0x54, 0x04, 0x20]), (Some(false), Some(true)));
   // mov [rbx + rax + 0x20], rdx
   assert_eq!(reloads(&[0x48, 0x89, 0x54, 0x03, 0x20]), (Some(true), Some(true)));
}

#[cfg(desktop_locators)]
#[test]
fn a_copy_no_op_tells_of_leaves_the_rest_unknown() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // What rax may hold at the end, when every path was followed.
   let held = |code: &[u8]| {
      let code = [code, &[0xC3]].concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let steps = op::decode(&image, SYSV, BASE, end);
      let mut last = Vec::new();
      follow_any(SYSV, &steps, 7, |step, holds| {
         if step.op == Op::Ret {
            last = holds(0);
         }
      })
      .then_some(last)
   };
   // xor eax, eax; mov [rsp + rax + 0x20], rdi; mov rax, [rsp + 0x20]
   assert_eq!(
      held(&[
         0x31, 0xC0, 0x48, 0x89, 0x7C, 0x04, 0x20, 0x48, 0x8B, 0x44, 0x24, 0x20,
      ]),
      None
   );
   // push rdi; pop rax
   assert_eq!(held(&[0x57, 0x58]), None);
   // mov [rsp + 0x20], rdi; push [rsp + 0x20]; pop rax
   assert_eq!(held(&[0x48, 0x89, 0x7C, 0x24, 0x20, 0xFF, 0x74, 0x24, 0x20, 0x58]), None);
   // mov [rsp + 0x20], rdi; movups xmm0, [rsp + 0x18]
   assert_eq!(held(&[0x48, 0x89, 0x7C, 0x24, 0x20, 0x0F, 0x10, 0x44, 0x24, 0x18]), None);
   // mov [rsp + 0x20], rdi; add rax, [rsp + 0x20]
   assert_eq!(held(&[0x48, 0x89, 0x7C, 0x24, 0x20, 0x48, 0x03, 0x44, 0x24, 0x20]), None);
   // mov [rsp], rdi; pop rax
   assert_eq!(held(&[0x48, 0x89, 0x3C, 0x24, 0x58]), None);
   // mov [rsp + 0x20], rdi; push [rsp + 0x28]; pop rax reads past it
   assert_eq!(
      held(&[0x48, 0x89, 0x7C, 0x24, 0x20, 0xFF, 0x74, 0x24, 0x28, 0x58]),
      Some(vec![])
   );
   // mov [rsp + 0x20], rdi; cmp rax, [rsp + 0x20] copies nothing
   assert_eq!(
      held(&[0x48, 0x89, 0x7C, 0x24, 0x20, 0x48, 0x3B, 0x44, 0x24, 0x20]),
      Some(vec![])
   );
   // xchg rax, rdi
   assert_eq!(held(&[0x48, 0x97]), None);
   // lea rax, [rdi + rcx]
   assert_eq!(held(&[0x48, 0x8D, 0x04, 0x0F]), None);
   // movq xmm0, rdi
   assert_eq!(held(&[0x66, 0x48, 0x0F, 0x6E, 0xC7]), None);
   // mov [rdi + rcx], rdx only writes through it; test rdi, rdi writes nothing
   assert_eq!(held(&[0x48, 0x89, 0x14, 0x0F, 0x48, 0x85, 0xFF]), Some(vec![]));
   // lea rax, [rdi + 8]; cmove rax, rdi
   assert_eq!(
      held(&[0x48, 0x8D, 0x47, 0x08, 0x48, 0x0F, 0x44, 0xC7]),
      Some(vec![0, 8])
   );
}

#[cfg(desktop_locators)]
#[test]
fn a_spill_moves_with_its_base() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // mov [rsp + 0x20], rdi; `between`; mov rax, [rsp + `slot`]; ret
   let held = |between: &[u8], slot: u8| {
      let code = [
         &[0x48, 0x89, 0x7C, 0x24, 0x20][..],
         between,
         &[0x48, 0x8B, 0x44, 0x24, slot, 0xC3],
      ]
      .concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let steps = op::decode(&image, SYSV, BASE, end);
      let mut last = Vec::new();
      follow_any(SYSV, &steps, 7, |step, holds| {
         if step.op == Op::Ret {
            last = holds(0);
         }
      })
      .then_some(last)
   };
   // sub rsp, 8
   assert_eq!(held(&[0x48, 0x83, 0xEC, 0x08], 0x28), Some(vec![0]));
   assert_eq!(held(&[0x48, 0x83, 0xEC, 0x08], 0x20), Some(vec![]));
   // push rbx
   assert_eq!(held(&[0x53], 0x28), Some(vec![0]));
   // lea rsp, [rsp - 8]
   assert_eq!(held(&[0x48, 0x8D, 0x64, 0x24, 0xF8], 0x28), Some(vec![0]));
   // sub rsp, 8; add rsp, 8
   assert_eq!(
      held(&[0x48, 0x83, 0xEC, 0x08, 0x48, 0x83, 0xC4, 0x08], 0x20),
      Some(vec![0])
   );
   // and rsp, -32; sub rsp, rcx: nowhere known.
   assert_eq!(held(&[0x48, 0x83, 0xE4, 0xE0], 0x20), None);
   assert_eq!(held(&[0x48, 0x29, 0xCC], 0x20), None);
}

#[cfg(desktop_locators)]
#[test]
fn a_slot_is_the_same_one_through_any_frame_register() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // What rax may hold at the end, when every path was followed.
   let held = |code: &[&[u8]]| {
      let code = [&code.concat()[..], &[0xC3]].concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let steps = op::decode(&image, SYSV, BASE, end);
      let mut last = Vec::new();
      follow_any(SYSV, &steps, 7, |step, holds| {
         if step.op == Op::Ret {
            last = holds(0);
         }
      })
      .then_some(last)
   };
   // mov [rsp + 0x20], rdi; mov rax, [rsp + 0x20]
   let save = &[0x48, 0x89, 0x7C, 0x24, 0x20][..];
   let reload = &[0x48, 0x8B, 0x44, 0x24, 0x20][..];
   // lea r12, [rsp + 0x20]; mov [r12], rdi; mov rax, [r12]
   let slot = &[0x4C, 0x8D, 0x64, 0x24, 0x20][..];
   let save_through = &[0x49, 0x89, 0x3C, 0x24][..];
   let reload_through = &[0x49, 0x8B, 0x04, 0x24][..];
   assert_eq!(held(&[save, slot, reload_through]), Some(vec![0]));
   assert_eq!(held(&[slot, save, reload_through]), Some(vec![0]));
   assert_eq!(held(&[slot, save_through, reload]), Some(vec![0]));
   // sub rsp, 8 between: the register still points at the slot.
   let push = &[0x48, 0x83, 0xEC, 0x08][..];
   assert_eq!(held(&[slot, save, push, reload_through]), Some(vec![0]));
   assert_eq!(held(&[slot, save_through, push, reload]), Some(vec![]));
   // lea r12, [r12 + 8] is past it.
   let past = &[0x4D, 0x8D, 0x64, 0x24, 0x08][..];
   assert_eq!(held(&[save, slot, past, reload_through]), Some(vec![]));
   // mov [r12], rsi; mov [rsp + 0x20], rsi: either replaces it for both.
   let replace_through = &[0x49, 0x89, 0x34, 0x24][..];
   let replace = &[0x48, 0x89, 0x74, 0x24, 0x20][..];
   for reload in [reload, reload_through] {
      for replace in [replace, replace_through] {
         assert_eq!(held(&[slot, save_through, replace, reload]), Some(vec![]));
         assert_eq!(held(&[slot, save, replace, reload]), Some(vec![]));
      }
   }
   // Past the slot, the write leaves it.
   assert_eq!(held(&[slot, save, past, replace_through, reload]), Some(vec![0]));
   // test esi, esi; je +3; mov r12, rbx: r12 may be elsewhere, so the slot may
   // still hold it.
   let maybe = &[0x85, 0xF6, 0x74, 0x03, 0x49, 0x89, 0xDC][..];
   assert_eq!(held(&[slot, save, maybe, replace_through, reload]), Some(vec![0]));
   // test esi, esi; je +5; lea r12, [r12 + 8]: one slot or the next.
   let either = &[&[0x85, 0xF6, 0x74, 0x05][..], past].concat();
   assert_eq!(held(&[slot, save, either, replace_through, reload]), Some(vec![0]));
   // Saved through r12 while it is one slot or the next: replacing one leaves
   // it in the other, replacing both leaves it nowhere.
   let replace_next = &[0x48, 0x89, 0x74, 0x24, 0x28][..];
   let saved_either = [slot, either, save_through];
   assert_eq!(held(&[&saved_either[..], &[replace, reload_through]].concat()), Some(vec![0]));
   assert_eq!(
      held(&[&saved_either[..], &[replace, replace_next, reload_through]].concat()),
      Some(vec![])
   );
}

#[cfg(desktop_locators)]
#[test]
fn a_slot_outside_the_frame_is_only_known_through_its_own_base() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // What rax may hold at the end, when every path was followed.
   let held = |code: &[&[u8]]| {
      let code = [&code.concat()[..], &[0xC3]].concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let steps = op::decode(&image, SYSV, BASE, end);
      let mut last = Vec::new();
      follow_any(SYSV, &steps, 7, |step, holds| {
         if step.op == Op::Ret {
            last = holds(0);
         }
      })
      .then_some(last)
   };
   // mov [rbx + 0x20], rdi; mov r12, rbx; mov rax, [r12 + 0x20]
   let save = &[0x48, 0x89, 0x7B, 0x20][..];
   let copy = &[0x49, 0x89, 0xDC][..];
   let reload_copy = &[0x49, 0x8B, 0x44, 0x24, 0x20][..];
   assert_eq!(held(&[save, copy, reload_copy]), None);
   assert_eq!(held(&[copy, save, reload_copy]), None);
   // mov rax, [rbx + 0x20] and mov rax, [rbx + 0x28]
   assert_eq!(held(&[save, copy, &[0x48, 0x8B, 0x43, 0x20]]), Some(vec![0]));
   assert_eq!(held(&[save, copy, &[0x48, 0x8B, 0x43, 0x28]]), Some(vec![]));
   // xor ebx, ebx; mov rax, [rbx + 0x20]: rbx no longer reaches it, and the
   // word it does reach may be it.
   assert_eq!(held(&[save, &[0x31, 0xDB, 0x48, 0x8B, 0x43, 0x20]]), None);
   // mov rax, [rsp + 0x20]: the frame is elsewhere.
   assert_eq!(held(&[save, &[0x48, 0x8B, 0x44, 0x24, 0x20]]), Some(vec![]));
   // Nothing saved: any load is fine.
   assert_eq!(held(&[copy, reload_copy]), Some(vec![]));
}

#[cfg(desktop_locators)]
#[test]
fn an_address_two_registers_merge_is_held_once() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // mov rbx, rdi; cmove rdi, rbx; mov [rsp + 0x20], rdi; mov rax, [rsp + 0x20];
   // ret
   let code = [
      &[0x48, 0x89, 0xFB, 0x48, 0x0F, 0x44, 0xFB][..],
      &[0x48, 0x89, 0x7C, 0x24, 0x20, 0x48, 0x8B, 0x44, 0x24, 0x20, 0xC3],
   ]
   .concat();
   let end = BASE + code.len();
   let image = image(Format::Elf, code);
   let steps = op::decode(&image, SYSV, BASE, end);
   let mut last = Vec::new();
   assert!(follow_any(SYSV, &steps, 7, |step, held| {
      if step.op == Op::Ret {
         last = vec![held(7), held(0)];
      }
   }));
   assert_eq!(last, [[0], [0]]);
}

#[cfg(desktop_locators)]
#[test]
fn a_copy_of_the_frame_next_to_a_spill_leaves_it_followed() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // mov [rsp + 0x20], rdi; lea rsi, [rsp + `from`]; `count`; mov rdi, rbx;
   // rep movsq; ret
   let followed = |from: u8, count: &[u8], after: &[u8]| {
      let code = [
         &[0x48, 0x89, 0x7C, 0x24, 0x20, 0x48, 0x8D, 0x74, 0x24, from][..],
         count,
         &[0x48, 0x89, 0xDF, 0xF3, 0x48, 0xA5],
         after,
         &[0xC3],
      ]
      .concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let steps = op::decode(&image, SYSV, BASE, end);
      follow_any(SYSV, &steps, 7, |_, _| {})
   };
   // mov ecx, 2
   let two = &[0xB9, 2, 0, 0, 0][..];
   assert!(followed(0x28, two, &[]));
   assert!(followed(0x10, two, &[]));
   assert!(!followed(0x18, two, &[]));
   assert!(!followed(0x20, two, &[]));
   // mov ecx, 3 reaches the spill from there.
   assert!(!followed(0x10, &[0xB9, 3, 0, 0, 0], &[]));
   // mov ecx, eax
   assert!(!followed(0x28, &[0x89, 0xC1], &[]));
   // je back to the mov rdi, rbx, with any count
   assert!(!followed(0x28, two, &[0x74, 0xF8]));
   // jmp rax
   assert!(!followed(0x28, two, &[0xFF, 0xE0]));
}

#[cfg(desktop_locators)]
#[test]
fn an_indirect_jump_may_reach_any_step() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // mov rax, rdi; xor edi, edi; jmp rsi; xor eax, eax; mov [rax + 0x18],
   // rdx; ret
   let code = vec![
      0x48, 0x89, 0xF8, 0x31, 0xFF, 0xFF, 0xE6, 0x31, 0xC0, 0x48, 0x89, 0x50, 0x18, 0xC3,
   ];
   let end = BASE + code.len();
   let image = image(Format::Elf, code);
   let steps = op::decode(&image, SYSV, BASE, end);
   let mut stored = Vec::new();
   assert!(follow_any(SYSV, &steps, 7, |step, holds| {
      if let Op::Store { base, .. } = step.op {
         stored = holds(base);
      }
   }));
   assert_eq!(stored, [0]);
}

#[cfg(desktop_locators)]
#[test]
fn a_spill_whose_base_moves_by_an_unknown_amount_is_lost() {
   use phoenix_hook::image::Format;

   use crate::index::{
      op,
      test_image::{
         BASE,
         image,
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   // mov [rbx + 0x20], rdi; `between`; mov rax, [rbx + 0x20]; ret
   let held = |between: &[u8]| {
      let code = [
         &[0x48, 0x89, 0x7B, 0x20][..],
         between,
         &[0x48, 0x8B, 0x43, 0x20, 0xC3],
      ]
      .concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let steps = op::decode(&image, SYSV, BASE, end);
      let mut last = Vec::new();
      follow_any(SYSV, &steps, 7, |step, holds| {
         if step.op == Op::Ret {
            last = holds(0);
         }
      })
      .then_some(last)
   };
   assert_eq!(held(&[]), Some(vec![0]));
   // add rbx, rcx
   assert_eq!(held(&[0x48, 0x01, 0xCB]), None);
   // lea rbx, [rbx + rcx]
   assert_eq!(held(&[0x48, 0x8D, 0x1C, 0x0B]), None);
   // inc rbx
   assert_eq!(held(&[0x48, 0xFF, 0xC3]), None);
   // mov rbx, rcx: rcx may have been a copy of it.
   assert_eq!(held(&[0x48, 0x89, 0xCB]), None);
}

#[test]
fn an_epilogue_reloads_no_spill() {
   use crate::index::test_image::{
      BASE,
      arm64,
   };

   let code = [
      0xF900_0BE8, // str x8, [sp, #16]
      0x9100_83FF, // add sp, sp, #32
      0xF940_0BF3, // ldr x19, [sp, #16]
      0xD65F_03C0, // ret
      0xF940_0BF4, // ldr x20, [sp, #16]
      0xD65F_03C0, // ret
   ];
   arm64(&code, |ix| {
      let steps = ix.func(BASE).unwrap().steps();
      let mut held = Vec::new();
      follow(ix.isa, &steps, 8, |step, holds| {
         if step.op == Op::Ret {
            held.push([holds(19), holds(20)]);
         }
      });
      assert_eq!(held, [[false, false], [false, true]]);
   });
}
