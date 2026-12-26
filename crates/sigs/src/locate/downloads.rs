//! Where a press on the Download button over a message's media starts.
//!
//! The button's file holds one function that keeps the button's entity from
//! starting twice, then runs the `Rc<dyn Fn>` its caller gave it: it loads the
//! closure's box and its vtable from two words of its first argument, and the
//! size and the call from that vtable. What the closure answers is the work it
//! does next, and without an answer it returns, so a detour that returns
//! first has started nothing.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
   },
};

const SOURCE: &str = "features_ui/mosaic_hover_buttons.rs";
/// The size and the first method of a trait object's vtable.
const SIZE: isize = 0x10;
const CALL: isize = 0x28;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Press {
   /// `(&button, _, _, &mut App)`.
   pub start:   usize,
   /// Where the closure's box is in the button, its vtable in the next word.
   pub closure: usize,
}

/// The function a press on Download runs.
pub fn press(ix: &Index<'_>) -> Found<Press> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the download press is only located on x86-64".into());
   }
   let found = ix
      .source(SOURCE)
      .iter()
      .filter_map(|func| {
         Some(Press {
            start:   func.start,
            closure: runs(ix, func)?,
         })
      })
      .collect::<Vec<_>>();
   match found[..] {
      [press] => Ok(press),
      [] => Err("no download button runs a closure of its own".into()),
      _ => Err(format!("{} functions run the download closure", found.len())),
   }
}

/// Where the closure `func` runs is in its first argument.
fn runs(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
   let first = ix.isa.arg(0)?;
   let steps = func.steps();
   let mut this = vec![first];
   steps.iter().take(32).for_each(|step| {
      if let Op::Move { dst, src } = step.op
         && src == first
      {
         this.push(dst);
      }
   });
   let word = |op: &Op, base: Reg, offset: isize| {
      matches!(*op, Op::Load { base: from, offset: at, size: 8, .. } if from == base && at == offset)
   };
   steps.windows(6).find_map(|window| {
      let Op::Load {
         base,
         offset,
         size: 8,
         ..
      } = window[0].op
      else {
         return None;
      };
      let Op::Load {
         reg: vtable,
         base: again,
         offset: next,
         size: 8,
      } = window[1].op
      else {
         return None;
      };
      let rest = &window[2..];
      (this.contains(&base)
         && again == base
         && next == offset + 8
         && rest.iter().any(|step| word(&step.op, vtable, SIZE))
         && rest.iter().any(|step| word(&step.op, vtable, CALL)))
      .then(|| usize::try_from(offset).ok())
      .flatten()
   })
}
