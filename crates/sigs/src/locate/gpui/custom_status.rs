//! Discord's own custom status dialog, `StatusForm` in its profile view.

use super::{
   Expr,
   trace,
   unique,
};
use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
   },
   locate::abi::{
      Abi,
      Arg,
   },
};

/// `StatusForm`'s render and what it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct StatusForm {
   /// `fn(out: *mut Modal, &mut StatusForm, &mut Window, &mut Context)`.
   pub render:      usize,
   /// `Option<{id: Option<u64>, name: Arc<str>}>`: the tag, 0 without an id, 1
   /// with one and 2 without an emoji, then the id, the `Arc` and its length.
   pub emoji:       usize,
   /// The choice of when it is cleared, a byte: today, 4 hours, 1 hour, 30
   /// minutes and never.
   pub clear_after: usize,
   /// The `Entity<FieldState>` of its text.
   pub field:       usize,
}

/// Finds the dialog by its render.
///
/// The one function with the names of both the dialog's Save button and its
/// preview is the render, whose last step hands Save to `footer_button`. It
/// compares the emoji's tag before it takes the name, reads the clear choice
/// for the label and for the menu's check, and takes both halves of the
/// field's id to read its text.
pub fn status_form(ix: &Index<'_>, footer_button: usize) -> Found<StatusForm> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the custom status dialog needs x86-64 code".into());
   }
   let previews = ix.literal(b"custom-status-preview");
   let func = unique(
      ix.literal(b"cs-save")
         .iter()
         .filter(|func| previews.iter().any(|other| other.start == func.start))
         .map(|func| func.start),
      "the custom status dialog's render",
   )?;
   let func = ix.func(func)?;
   if !func.calls().contains(&footer_button) {
      return Err("the custom status dialog has no Save in its footer".into());
   }
   Abi::sret(&[Arg::Ptr, Arg::Ptr, Arg::Ptr]).check(ix, "the custom status render", func.start)?;
   let form = Expr::Arg(ix.isa.arg(1).ok_or("no second argument register")?);
   let mut tags = Vec::new();
   let mut loads = Vec::new();
   trace(ix, &func.steps(), |step, regs| {
      match step.op {
         Op::CmpMem { base, offset, size: 4, value: 2 } if regs.get(base) == form => {
            tags.push(offset);
         },
         Op::Load { base, offset, size, .. } if regs.get(base) == form => {
            loads.push((offset, size));
         },
         _ => (),
      }
   });
   let count = |load| loads.iter().filter(|own| **own == load).count();
   let emoji = unique(
      tags
         .into_iter()
         .filter(|tag| count((*tag + 0x10, 8)) > 0 && count((*tag + 0x18, 8)) > 0),
      "the custom status dialog's emoji",
   )?;
   let clear_after = unique(
      loads
         .iter()
         .filter(|load| load.1 == 1 && count(**load) > 1)
         .map(|load| load.0),
      "the custom status dialog's clear choice",
   )?;
   let field = unique(
      loads
         .iter()
         .filter(|load| load.1 == 4 && count((load.0 + 4, 4)) > 0)
         .map(|load| load.0),
      "the custom status dialog's field",
   )?;
   let at = |offset: isize| usize::try_from(offset).map_err(|err| err.to_string());
   Ok(StatusForm {
      render: func.start,
      emoji: at(emoji)?,
      clear_after: at(clear_after)?,
      field: at(field)?,
   })
}
