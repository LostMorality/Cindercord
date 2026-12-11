//! The site the `menu-quick-reactions-N` tweak patches. The message context
//! menu's quick reaction row shows N reactions in place of Discord's count.
//!
//! The context menu calls a small function that builds the frecent reactions
//! (through the same frecent list the hover bar's take reads), lays the
//! result out as an iterator, writes `take(4)`'s `n` into it and collects:
//!
//! ```text
//! call build_reactions
//! ...
//! mov  qword ptr [rdi+20h], 4
//! lea  rdx, [rsp+20h]
//! call collect
//! ```
//!
//! Changing the store's `imm32` changes how many the next menu keeps, as the
//! hover bar's take does.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Value,
   },
   locate::reactions,
};

/// How many quick reactions the context menu ships.
pub const SHIPPED: u8 = 4;
/// The most steps the take's function spans.
const SMALL: usize = 40;
/// The steps between the store and the collect's call.
const REACH: usize = 4;
/// A callee the builder shares with the hover bar's take counts only when it
/// has at most this many callers, so shared runtime helpers do not.
const FEW_CALLERS: usize = 8;

/// The address of the four code bytes that hold the menu's count, the store's
/// `imm32`.
pub fn menu_take(ix: &Index<'_>) -> Found<usize> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the menu quick reaction take is only located on x86-64".into());
   }
   let hover = reactions::quick_reaction_take(ix)?;
   let hover = ix
      .function(hover)
      .ok_or_else(|| format!("hover bar take {hover:#x} is outside a function"))?;
   let mut shared = hover.calls();
   shared.retain(|&callee| ix.call_sites(callee).len() <= FEW_CALLERS);
   let mut callees = ix
      .source("chat/context_menu.rs")
      .iter()
      .flat_map(Func::calls)
      .collect::<Vec<_>>();
   callees.sort_unstable();
   callees.dedup();
   let mut found = callees
      .into_iter()
      .filter_map(|callee| take_site(ix, &ix.func(callee).ok()?, &shared))
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   crate::one("menu quick reaction take", &found)
}

/// The count's address in `func`'s only 8-byte store of [`SHIPPED`], when a
/// call follows it and a call before it reaches a callee of `shared`.
fn take_site(ix: &Index<'_>, func: &Func<'_>, shared: &[usize]) -> Option<usize> {
   let steps = func.steps();
   if steps.len() > SMALL {
      return None;
   }
   let stores = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| {
         matches!(
            step.op,
            Op::Store {
               value: Value::Imm(value),
               size: 8,
               ..
            } if value == u64::from(SHIPPED)
         )
      })
      .map(|(at, _)| at)
      .collect::<Vec<_>>();
   let [store] = stores[..] else {
      return None;
   };
   let collects = steps[store + 1..(store + 1 + REACH).min(steps.len())]
      .iter()
      .any(|step| matches!(step.op, Op::Call(_)));
   let builds = steps[..store].iter().any(|step| {
      let Op::Call(builder) = step.op else {
         return false;
      };
      ix.func(builder)
         .is_ok_and(|builder| builder.calls().iter().any(|callee| shared.contains(callee)))
   });
   if !collects || !builds {
      return None;
   }
   // `REX.W C7 /0 disp8 imm32`, the immediate in the last four bytes.
   let code = steps[store].at + usize::from(steps[store].len).checked_sub(4)?;
   let bytes = ix.image.read(code, 4)?.try_into().ok()?;
   (reactions::count(ix.isa, bytes) == Some(SHIPPED)).then_some(code)
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   menu_take(ix).map(|at| format!("{at:#x}"))
}
