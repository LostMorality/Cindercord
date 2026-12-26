//! The workspace's own opener of channel links, which shows a channel, or a
//! message in it, in the main window.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
   },
   locate::stack_arity,
   only,
};

/// `open(workspace, has server, server, channel, has message, message, [mode,]
/// window, cx)`, with `mode` where `mode` is set, 0 as for a plain link.
///
/// The window is a `&mut Window` some pages are shown through, never null.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OpenChannel {
   pub func: usize,
   pub mode: bool,
}

/// Locates [`OpenChannel`]: the task it starts for a channel it does not know
/// carries its name, and is made two calls below it.
pub fn open_channel(ix: &Index<'_>) -> Found<OpenChannel> {
   const TASK: &[u8] = b"::open_channel_link";
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the channel link opener is only read on x86-64".to_owned());
   }
   let found = ix
      .literal(TASK)
      .iter()
      .filter_map(|task| shared_caller(*task))
      .map(|func| (func.start, stack_arity(ix, &func)))
      .collect::<Vec<_>>();
   let (func, args) = only(found, "channel link opener")?;
   let mode = match args {
      Some(8) => false,
      Some(9) => true,
      other => return Err(format!("the channel link opener at {func:#x} takes {other:?} arguments")),
   };
   Ok(OpenChannel { func, mode })
}

/// The first function up from `func` that more than one calls, past the only
/// callers before it.
fn shared_caller(func: Func<'_>) -> Option<Func<'_>> {
   /// The task's box, then its spawn.
   const STEPS: usize = 4;
   let mut at = func;
   for _ in 0..STEPS {
      let callers = at.callers();
      let mut each = callers.iter();
      let first = *each.next()?;
      if each.next().is_some() {
         return (at.start != func.start).then_some(at);
      }
      at = first;
   }
   None
}
