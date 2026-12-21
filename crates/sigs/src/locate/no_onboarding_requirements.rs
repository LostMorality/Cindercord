//! The sites the `no-onboarding-requirements` tweak patches. Channel edits and
//! deletes skip the onboarding requirements check (the default channel
//! threshold warning).
//!
//! The warning's builder loads the `ONBOARDING_CHANNEL_THRESHOLD_WARNING` key.
//! Three checks lead to it on Windows 2.0.100825:
//!
//! - A permission edit's continuation reads the check's state byte, `movzx ecx,
//!   byte [..]; lea rdx, [rcx - 1]; xor eax, eax; cmp rcx, 2; cmovae rax, rdx;
//!   test rax, rax; je warn; cmp eax, 1; jne save`, and both warning arms call
//!   a shared helper that defers the dialog.
//! - A second continuation calls the same helper behind `cmp byte [rbp + d], 1;
//!   jne warn`, saving on the fall-through.
//! - A channel delete's continuation tests the check's answer, `cmp reg8, 0xFF;
//!   je confirm`, and builds the warning itself on the fall-through, the plain
//!   "Are you sure you want to delete" confirmation on the jump.
//!
//! The helper's fourth caller answers a save the server already took, so it
//! is left alone.

use phoenix_hook::pattern::Pattern;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
   },
   locate::{
      CodePatch,
      no_permission_lockout::reaches,
   },
};

/// `test rax, rax; je short warn; cmp eax, 1; jne save`.
const STATE: Pattern = Pattern::new("48 85 C0 74 ?? 83 F8 01 0F 85");
/// `cmp byte [rbp + d], 1; jne short warn`.
const FLAG: Pattern = Pattern::new("80 7D ?? 01 75 ??");
/// How far past a branch target the helper's call may sit.
const ARM: usize = 0x80;

/// The patches that let every checked edit and delete through:
///
/// - the state check's `je warn` becomes `jo` (`74` to `70`) and its `jne save`
///   becomes `nop; jmp save` (`0F 85` to `90 E9`, same target),
/// - the flag check's `jne short warn` becomes a two-byte `nop` (`66 90`),
/// - the delete check's `je confirm` becomes `nop; jmp confirm`.
pub fn onboarding_checks(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("onboarding requirements check: x86-64 only".to_owned());
   }
   let builder = ix
      .literal(b"ONBOARDING_CHANNEL_THRESHOLD_WARNING")
      .one("onboarding warning builder")?;
   let (state, helper) = state_check(ix, builder.start)?;
   let flag = flag_check(ix, helper, state)?;
   let delete = delete_check(ix, builder.start)?;
   Ok(vec![
      CodePatch::at(ix, state + 3, &[0x70])?,
      CodePatch::whole(ix, state + 8, &[0x90, 0xE9])?,
      CodePatch::whole(ix, flag, &[0x66, 0x90])?,
      CodePatch::whole(ix, delete, &[0x90, 0xE9])?,
   ])
}

/// The first call at or after `from`, within [`ARM`] bytes and the function.
fn first_call(ix: &Index<'_>, from: usize) -> Option<(usize, usize)> {
   let func = ix.function(from)?;
   func
      .calls_at()
      .into_iter()
      .find(|&(at, _)| (from..from + ARM).contains(&at))
}

/// Whether the function holding `from` calls `callee` within [`ARM`] bytes
/// after `from`.
fn calls_near(ix: &Index<'_>, from: usize, callee: usize) -> bool {
   ix.function(from).is_some_and(|func| {
      func
         .calls_at()
         .into_iter()
         .any(|(at, target)| target == callee && (from..from + ARM).contains(&at))
   })
}

/// The target of the branch at `site`, short or near.
fn branch_target(ix: &Index<'_>, site: usize) -> Option<usize> {
   let bytes = ix.image.read(site, 6)?;
   match bytes {
      [0x0F, 0x80..=0x8F, a, b, c, d] => {
         (site + 6).checked_add_signed(i32::from_le_bytes([*a, *b, *c, *d]) as isize)
      },
      [0x70..=0x7F | 0xEB, rel, ..] => (site + 2).checked_add_signed(isize::from(rel.cast_signed())),
      _ => None,
   }
}

/// The state check and the warning helper it calls: the [`STATE`] hit whose
/// `je` target first calls a function reaching the builder, which the
/// fall-through calls too.
fn state_check(ix: &Index<'_>, builder: usize) -> Found<(usize, usize)> {
   let found: Vec<(usize, usize)> = ix
      .image
      .scan(STATE)
      .into_iter()
      .filter_map(|hit| {
         let warn = branch_target(ix, hit + 3)?;
         let (_, helper) = first_call(ix, warn)?;
         (calls_near(ix, hit + 14, helper) && reaches(ix, helper, builder)).then_some((hit, helper))
      })
      .collect();
   match found[..] {
      [one] => Ok(one),
      _ => {
         Err(format!(
            "onboarding state check: {} hits call the warning, expected 1",
            found.len()
         ))
      },
   }
}

/// The flag check: among the helper's other callers, the one [`FLAG`] hit
/// whose `jne` target calls the helper.
fn flag_check(ix: &Index<'_>, helper: usize, state: usize) -> Found<usize> {
   let skip = ix.function(state).map(|func| func.start);
   let mut found = Vec::new();
   for caller in ix.funcs(ix.call_sites(helper)) {
      if Some(caller.start) == skip {
         continue;
      }
      let Some(bytes) = ix.image.read(caller.start, caller.end - caller.start) else {
         continue;
      };
      for offset in FLAG.find_in(bytes) {
         let site = caller.start + offset + 4;
         if branch_target(ix, site).is_some_and(|warn| calls_near(ix, warn, helper)) {
            found.push(site);
         }
      }
   }
   match found[..] {
      [one] => Ok(one),
      _ => {
         Err(format!(
            "onboarding flag check: {} hits call the warning, expected 1",
            found.len()
         ))
      },
   }
}

/// The delete check: in a function calling the builder, the `cmp reg8, 0xFF;
/// je rel32` whose fall-through calls the builder and whose target leads to the
/// delete confirmation.
fn delete_check(ix: &Index<'_>, builder: usize) -> Found<usize> {
   let question = b"Are you sure you want to delete **{channelName}**";
   let confirm = ix
      .literal(question)
      .into_iter()
      .map(|func| func.start)
      .collect::<Vec<_>>();
   let asked = ix.text(question);
   let mut found = Vec::new();
   for caller in ix.funcs(ix.call_sites(builder)) {
      for step in caller.steps() {
         let site = step.at;
         let Some(head) = ix.image.read(site, step.len as usize) else {
            continue;
         };
         let is_cmp = matches!(
            head,
            [0x80, 0xF8..=0xFF, 0xFF] | [0x41, 0x80, 0xF8..=0xFF, 0xFF]
         );
         let branch = site + head.len();
         if !is_cmp || ix.image.read(branch, 2) != Some(&[0x0F, 0x84][..]) {
            continue;
         }
         let Some(target) = branch_target(ix, branch) else {
            continue;
         };
         let warns = calls_through(ix, branch + 6, builder);
         // The confirmation is built by a function of its own, or in place.
         let confirms = confirm.iter().any(|&c| calls_through(ix, target, c))
            || caller.steps().iter().any(|step| {
               step.at >= target
                  && matches!(step.op, Op::Addr { target, .. } if asked.contains(&target))
            });
         if warns && confirms {
            found.push(branch);
         }
      }
   }
   match found[..] {
      [one] => Ok(one),
      _ => {
         Err(format!(
            "onboarding delete check: {} hits pick the warning, expected 1",
            found.len()
         ))
      },
   }
}

/// Whether the function holding `from` calls `callee` within `0x200` bytes
/// after `from`, the length of a dialog's argument setup.
fn calls_through(ix: &Index<'_>, from: usize, callee: usize) -> bool {
   ix.function(from).is_some_and(|func| {
      func
         .calls_at()
         .into_iter()
         .any(|(at, target)| target == callee && (from..from + 0x200).contains(&at))
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   onboarding_checks(ix).map(|patches| format!("{patches:x?}"))
}
