//! What shows Discord's own toasts, `toast(target, app, text, kind)`.
//!
//! Two failures Discord tells with a toast hand the function their
//! translated text and the failure kind, so it is the one function both call
//! with that kind:
//!
//! ```text
//! translate(&text, "DESKTOP_FILE_DIALOG_FAILED", ..)
//! toast(&target, app, &text, 2)
//! ```
//!
//! Some builds do the second half in a function of its own that the first
//! calls, others translate in one that a caller shows the text of, so those
//! are looked through as well.
//!
//! It builds the toast from the text, writes the kind into it and queues it
//! for every window the target names, a zero word naming all of them. The
//! kinds count up in the order of their names, `message`, `success`,
//! `failure`, `clip`, `link` and so on.

use std::collections::BTreeSet;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
      flow::{
         self,
         Val,
      },
   },
   locate::abi::{
      Abi,
      Arg::{
         Ptr,
         Scalar,
      },
   },
};

const FAILURES: [&[u8]; 2] = [
   b"DESKTOP_SECRETS_SESSION_ONLY_WARNING",
   b"DESKTOP_FILE_DIALOG_FAILED",
];
/// The names of the first two kinds, which every build keeps as one run. Where
/// the rest follow depends on the linker.
const KINDS: &[u8] = b"messagesuccess";
/// The most bytes of a function that only shows a text it is handed, or only
/// translates one.
const MOST_INNER: usize = 0x200;
/// The place of `failure` among them.
const FAILURE: u64 = 2;

/// `toast(&Target, &mut App, &SharedString, kind)`, which moves the text out.
pub fn show_toast(ix: &Index<'_>) -> Found<usize> {
   if ix.text(KINDS).is_empty() {
      return Err("the toast kinds have other names here".to_owned());
   }
   let [secrets, dialog] = FAILURES.map(|failure| shown_as_failure(ix, failure));
   let both = secrets.intersection(&dialog).copied().collect::<Vec<_>>();
   // Where the dialog's text goes through more hands, the other one names the
   // toast alone.
   let toasts = if both.is_empty() { secrets.into_iter().collect() } else { both };
   let &[toast] = toasts.as_slice() else {
      return Err(format!(
         "{} functions show a failure with its kind, expected one toast",
         toasts.len()
      ));
   };
   Abi::plain(&[Ptr, Ptr, Ptr, Scalar]).check(ix, "toast", toast)?;
   Ok(toast)
}

/// What takes a kind as [`forwards_kind`] and is called with `failure`'s around
/// where that text is translated.
fn shown_as_failure(ix: &Index<'_>, failure: &[u8]) -> BTreeSet<usize> {
   let mut called = BTreeSet::new();
   for func in ix.literal(failure).iter() {
      called.extend(called_with(ix, func, FAILURE));
      if func.size() <= MOST_INNER {
         for caller in func.callers().iter() {
            called.extend(called_with(ix, caller, FAILURE));
         }
      }
      let steps = func.flat_steps();
      for step in steps.iter().filter(|step| matches!(step.op, Op::Call(_))) {
         if let Some(inner) = func.callee(step).and_then(|start| ix.func(start).ok())
            && inner.size() <= MOST_INNER
         {
            called.extend(called_with(ix, &inner, FAILURE));
         }
      }
   }
   called.retain(|&start| forwards_kind(ix, start));
   called
}

/// What `func` calls with `kind` as the fourth argument.
fn called_with(ix: &Index<'_>, func: &Func<'_>, kind: u64) -> BTreeSet<usize> {
   let mut called = BTreeSet::new();
   let Some(fourth) = ix.isa.arg(3) else {
      return called;
   };
   flow::walk(ix.isa, &func.flat_steps(), |_, step, regs| {
      if let Op::Call(_) = step.op
         && regs[usize::from(fourth)] == Val::Imm(kind)
      {
         called.extend(func.callee(step));
      }
   });
   called
}

/// Whether the function at `start` writes its fourth argument into the toast
/// as one byte.
fn forwards_kind(ix: &Index<'_>, start: usize) -> bool {
   const MOST: usize = 0x200;
   let (Ok(func), Some(fourth)) = (ix.func(start), ix.isa.arg(3)) else {
      return false;
   };
   if func.size() > MOST {
      return false;
   }
   let steps = func.flat_steps();
   let mut held = vec![fourth];
   for step in &steps {
      match step.op {
         Op::Move { dst, src } if held.contains(&src) => held.push(dst),
         op => {
            if let Some((reg, _, 1)) = op.stored_reg()
               && held.contains(&reg)
            {
               return true;
            }
         },
      }
   }
   false
}
