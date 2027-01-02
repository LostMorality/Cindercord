//! The noise suppression popout's Krisp switch, which `alt-krisp` turns into
//! a switch between Krisp and no noise suppression.
//!
//! Voice processing is four `bool` bytes in the voice settings: echo
//! cancellation, Standard noise suppression, Krisp and gain control, read
//! together as a `u32`. One generic setter, monomorphized per writer, stores
//! the new values, applies the fields an `apply` mask names to the engine and
//! reports them to analytics with a location: 0 is User Settings, 1 the
//! popout, 2 none. The popout's switch writes Krisp alone (`apply` 1), so
//! turning it off leaves Standard on as stored and the popout flips between
//! Krisp and Standard.
//!
//! The runtime hooks the switch's change handler and calls the setter the
//! voice event loop uses instead, whose value is the four fields as
//! `Option<bool>` bytes (2 leaves a field alone): Krisp as switched and
//! Standard off, applying both.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
      Reg,
      Step,
   },
};

/// The setters' span name for the settings update they make.
const VOICE_PROCESSING: &[u8] = b"voice processing";
/// The `apply` mask of the Krisp field alone.
const APPLY_KRISP: u64 = 1;
/// The analytics location the popout reports.
const POPOUT: u64 = 1;
/// The analytics location the voice event loop reports, none.
const NO_LOCATION: u64 = 2;
/// The handler stores the switch's `bool` and calls the setter: 34 bytes on
/// Windows.
const HANDLER: usize = 0x40;
/// The calls every monomorphized setter opens with, reading the voice
/// settings entity.
const SHARED_CALLS: usize = 3;
/// How far before a call its arguments are set.
const REACH: usize = 8;

/// What `alt-krisp` hooks and calls.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct AltKrisp {
   /// The popout switch's change handler, `fn(&self, checked: bool, cx: &mut
   /// App)`, which calls the Krisp-only setter with `apply` 1 and location 1.
   pub on_change: usize,
   /// The setter taking every field, `fn(cx: &mut App, apply: u32, location:
   /// u8, value: &u32)`. `value` holds a byte per field, low to high: echo
   /// cancellation, Standard noise suppression, Krisp, gain control, where 2
   /// leaves the field as stored. An `apply` byte of 1 applies a field to the
   /// engine, in an order of its own: Krisp is the lowest byte and Standard
   /// the next.
   pub set_flags: usize,
}

impl AltKrisp {
   /// `apply` for Krisp and Standard noise suppression.
   pub const APPLY: u32 = 0x0000_0101;

   /// `value` for Krisp switched to `checked` and Standard off, leaving echo
   /// cancellation and gain control alone.
   #[must_use]
   pub const fn value(checked: bool) -> u32 {
      0x0200_0002 | (checked as u32) << 16
   }
}

pub fn alt_krisp(ix: &Index<'_>) -> Found<AltKrisp> {
   let apply = ix.isa.arg(1).ok_or("no second argument register")?;
   let location = ix.isa.arg(2).ok_or("no third argument register")?;
   let app = ix.isa.arg(0).ok_or("no first argument register")?;
   let setters = ix.literal(VOICE_PROCESSING);
   let is_setter = |target: usize| setters.iter().any(|setter| setter.start == target);
   let mut handlers = setters
      .callers()
      .filter(|func| func.end - func.start <= HANDLER)
      .iter()
      .flat_map(|handler| {
         calls_with(handler, &is_setter)
            .into_iter()
            .filter(|(_, before)| {
               set_to(before, apply) == Some(APPLY_KRISP)
                  && set_to(before, location) == Some(POPOUT)
            })
            .map(|(target, _)| (handler.start, target))
            .collect::<Vec<_>>()
      })
      .collect::<Vec<_>>();
   handlers.sort_unstable();
   handlers.dedup();
   let (on_change, krisp) = crate::one("popout Krisp switch handler", &handlers)?;
   let passes_app = ix
      .func(on_change)?
      .steps()
      .iter()
      .take_while(|step| step.writes & 1 << location == 0)
      // The third argument, as passed, becomes the setter's first.
      .any(|step| matches!(step.op, Op::Move { dst, src } if dst == app && src == location));
   if !passes_app {
      return Err(format!(
         "Krisp switch handler {on_change:#x} doesn't take the app third"
      ));
   }
   let shared = opening_calls(&ix.func(krisp)?);
   if shared.len() < SHARED_CALLS {
      return Err(format!(
         "Krisp setter {krisp:#x} makes {} calls",
         shared.len()
      ));
   }
   let mut full = setters
      .iter()
      .filter(|setter| setter.start != krisp && opening_calls(setter) == shared)
      .filter(|setter| {
         setter.callers().iter().any(|caller| {
            calls_with(caller, &|target| target == setter.start)
               .into_iter()
               .any(|(_, before)| set_to(&before, location) == Some(NO_LOCATION))
         })
      })
      .map(|setter| setter.start)
      .collect::<Vec<_>>();
   full.sort_unstable();
   full.dedup();
   Ok(AltKrisp {
      on_change,
      set_flags: crate::one("voice processing setter of every field", &full)?,
   })
}

/// Each call in `func` to a target `keep` takes, with the steps before it.
fn calls_with(func: &Func<'_>, keep: &dyn Fn(usize) -> bool) -> Vec<(usize, Vec<Step>)> {
   let steps = func.steps();
   steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         match step.op {
            Op::Call(target) if keep(target) => {
               Some((target, steps[at.saturating_sub(REACH)..at].to_vec()))
            },
            _ => None,
         }
      })
      .collect()
}

/// The constant the last write to `reg` in `before` sets it to, if that write
/// is a constant.
fn set_to(before: &[Step], reg: Reg) -> Option<u64> {
   before.iter().rev().find_map(|step| {
      match step.op {
         Op::Imm { reg: set, value } if set == reg => Some(Some(value)),
         _ if step.writes & 1 << reg != 0 => Some(None),
         _ => None,
      }
   })?
}

/// The first calls `func` makes.
fn opening_calls(func: &Func<'_>) -> Vec<usize> {
   func.calls().into_iter().take(SHARED_CALLS).collect()
}
