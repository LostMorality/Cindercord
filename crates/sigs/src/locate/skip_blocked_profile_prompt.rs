//! The checks the `skip-blocked-profile-prompt` tweak takes away. Opening a
//! blocked user's profile skips the prompt asking whether to view it.
//!
//! A profile of someone blocked or ignored first shows a panel ("You blocked
//! **{username}**, so just making sure.") with a button to view it anyway.
//! Two or three places decide on it:
//!
//! - The profile modal asks a small function with panics in
//!   `nav/profile/restricted.rs` for the restriction to show. It answers 2,
//!   none, when the modal was already revealed (`mov r, 2; cmp byte [modal +
//!   revealed], 0; jne done`), else the relationship's restriction unless it
//!   was dismissed.
//! - The profile card (`ui/accessories/cards/profile.rs`) works out the
//!   restriction itself and calls the panel builder, the function loading
//!   `USER_PROFILE_BLOCKED_PANEL_BODY_CONFIRMATION_V3`, behind `cmp kind, 2;
//!   setne; not revealed; test; jne panel`.
//!
//! Windows 2.0.100825 has one of each. 2.0.101966 draws other people's full
//! profile with a view of its own, the caller of the panel naming
//! `restricted-full-profile`, and that view asks a copy of the modal's
//! function. Its card's panel names `profile-embed-restricted`.

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
      Step,
   },
   locate::CodePatch,
};

/// The steps decoded from the start of the modal's restriction function to
/// its revealed check.
const HEAD: usize = 16;
/// The most steps between the card's `cmp kind, 2` and its `jne panel`.
const GATE: usize = 6;
/// The most steps from the card's panel branch target to the builder call.
const REACH: usize = 32;

/// The patches that open every profile straight away, the modal's first.
///
/// - The `jne done` on the revealed flag of the modal's restriction function,
///   and of the full profile's where it has one, becomes `jmp short`, so it
///   always answers none.
/// - The card's `jne panel` becomes `jo`, which `test` leaves never taken.
///
/// One byte each, so [`crate::locate::apply_all`] can run them in either
/// order.
pub fn restriction_checks(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the blocked profile prompt is only located on x86-64".into());
   }
   let mut patches = vec![modal_revealed(ix)?];
   patches.extend(full_revealed(ix)?);
   patches.push(card_gate(ix)?);
   Ok(patches)
}

/// The modal restriction function's `jne done` after `mov r, 2; cmp byte
/// [..], 0`, where `done` returns `r`, as a `jmp short`.
fn modal_revealed(ix: &Index<'_>) -> Found<CodePatch> {
   let sites = ix
      .source("nav/profile/restricted.rs")
      .iter()
      .filter_map(|func| revealed_check(ix, &func.head(HEAD)))
      .collect::<Vec<_>>();
   let [site] = sites[..] else {
      return Err(format!(
         "{} profile restriction functions answer none when revealed, expected 1",
         sites.len()
      ));
   };
   CodePatch::at(ix, site, &[0xEB])
}

/// The same check of the function the full profile's own view asks, on a build
/// that has the view.
fn full_revealed(ix: &Index<'_>) -> Found<Option<CodePatch>> {
   let panels = ix.literal(b"restricted-full-profile");
   if panels.is_empty() {
      return Ok(None);
   }
   let view = panels
      .one("full profile restricted panel")?
      .callers()
      .one("full profile")?;
   let mut asked = view
      .steps()
      .iter()
      .filter_map(|step| match step.op {
         Op::Call(callee) => Some(callee),
         _ => None,
      })
      .collect::<Vec<_>>();
   asked.sort_unstable();
   asked.dedup();
   let sites = asked
      .iter()
      .filter_map(|&callee| revealed_check(ix, &ix.function(callee)?.head(HEAD)))
      .collect::<Vec<_>>();
   let [site] = sites[..] else {
      return Err(format!(
         "the full profile {view:?} asks {} functions that answer none when revealed, expected 1",
         sites.len()
      ));
   };
   CodePatch::at(ix, site, &[0xEB]).map(Some)
}

/// The `jne short` of `mov r, 2; cmp byte [..], 0; jne done` in `head`,
/// where `done` is `mov eax, r`.
fn revealed_check(ix: &Index<'_>, head: &[Step]) -> Option<usize> {
   head.windows(3).find_map(|window| {
      let [none, cmp, jne] = window else {
         return None;
      };
      let Op::Imm { reg, value: 2 } = none.op else {
         return None;
      };
      let Op::Branch(done) = jne.op else {
         return None;
      };
      let shaped = matches!(cmp.op, Op::CmpMem {
         size: 1,
         value: 0,
         ..
      }) && matches!(jne.native, Native::X86(Mnemonic::Jne))
         && ix.image.read(jne.at, 1) == Some(&[0x75][..]);
      let answers = ix.function(done).is_some_and(|func| {
         func.steps().iter().any(|step| {
            step.at == done && matches!(step.op, Op::Move { dst: 0, src } if src == reg)
         })
      });
      (shaped && answers).then_some(jne.at)
   })
}

/// The card's `jne panel` after `cmp kind, 2`, where `panel` leads to the
/// blocked panel builder's call.
fn card_gate(ix: &Index<'_>) -> Found<CodePatch> {
   let named = ix
      .literal(b"profile-embed-restricted")
      .and(&ix.literal(b"USER_PROFILE_SPEED_BUMP_IGNORE_SUPPRESS"));
   let panel = if named.is_empty() {
      ix.literal(b"USER_PROFILE_BLOCKED_PANEL_BODY_CONFIRMATION_V3")
         .and(&ix.source("ui/accessories/cards/profile.rs"))
   } else {
      named
   }
   .one("profile card blocked panel")?;
   let card = panel.callers().one("profile card")?;
   let steps = card.steps();
   let calls_panel = |from: usize| {
      steps
         .iter()
         .skip_while(|step| step.at < from)
         .take(REACH)
         .any(|step| step.op == Op::Call(panel.start))
   };
   let sites = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| matches!(step.op, Op::Cmp { value: 2, .. }))
      .filter_map(|(at, _)| {
         steps[at + 1..].windows(2).take(GATE).find_map(|pair| {
            let [test, jne] = pair else {
               return None;
            };
            match jne.op {
               Op::Branch(target)
                  if matches!(test.native, Native::X86(Mnemonic::Test))
                     && matches!(jne.native, Native::X86(Mnemonic::Jne)) =>
               {
                  Some((jne.at, target))
               },
               _ => None,
            }
         })
      })
      .filter(|&(_, target)| calls_panel(target))
      .map(|(site, _)| site)
      .collect::<Vec<_>>();
   let [site] = sites[..] else {
      return Err(format!(
         "{} restriction branches lead to the card's blocked panel {panel:?}, expected 1",
         sites.len()
      ));
   };
   match ix.image.read(site, 2) {
      Some([0x75, _]) => CodePatch::at(ix, site, &[0x70]),
      Some([0x0F, 0x85]) => CodePatch::at(ix, site + 1, &[0x80]),
      _ => Err(format!("the card's panel branch at {site:#x} is no jne")),
   }
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   restriction_checks(ix).map(|patches| format!("{patches:x?}"))
}
