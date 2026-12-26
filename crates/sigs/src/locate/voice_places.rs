//! Where a call draws the people in it and its state: their rows under a
//! channel, the card over a row, the connection status and the incoming call.
//!
//! All but the rows are nodes, which one function names, `(node, name, len) ->
//! node`, and another adds to each other, `(node, child) -> node`.

use crate::{
   Found,
   index::{
      Index,
      Step,
      flow::{
         self,
         Val,
      },
   },
   locate::{
      role_colors,
      rows::{
         hookable,
         x86_frame,
      },
   },
};

const CARD: &[u8] = b"voice-user-popout-card";
/// Only the function that says whose card is open loads this among its few
/// steps. The card's own render, which does too, is many times as long.
const CARD_OPEN: &[u8] = b"stream-hover-card";
const OPEN_SIZE: usize = 0x800;
const JOIN: &[u8] = b"incoming-call-join";

/// The call putting the name into its box in a voice user's row, `Div::child`
/// by value, `(out, div, &name) -> out`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceRow {
   pub site: usize,
   /// The user's id, from [`super::Frame::of`] like the two after it.
   pub user:   isize,
   /// 1 where `guild` is set.
   pub server: isize,
   pub guild:  isize,
}

/// The first call after the box got its color that takes the box, and
/// something to put in it.
pub fn voice_row(ix: &Index<'_>) -> Found<VoiceRow> {
   let name = role_colors::voice_name(ix)?;
   let row = ix
      .function(name.site)
      .ok_or("the voice user's row is in no function")?;
   let args = [ix.isa.arg(0), ix.isa.arg(1), ix.isa.arg(2)];
   let [Some(out), Some(div), Some(child)] = args else {
      return Err("no registers for the name's box".to_owned());
   };
   let mut held = None;
   let mut site = None;
   flow::walk(ix.isa, &row.flat_steps(), |_, step, regs| {
      if site.is_some() || !flow::calls(step) {
         return;
      }
      let arg = |reg| regs[usize::from(reg)];
      if step.at == name.site {
         held = Some(arg(out)).filter(|slot| matches!(slot, Val::Stack(_)));
      } else if held.is_some() && Some(arg(div)) == held {
         site = Some((*step, matches!(arg(child), Val::Stack(_))));
      }
   });
   match site {
      Some((step, true)) if hookable(ix, &step) => {
         Ok(VoiceRow {
            site: step.at,
            user: name.user,
            server: name.server,
            guild: name.guild,
         })
      },
      Some((step, _)) => {
         Err(format!(
            "the call at {:#x} puts nothing in the voice user's box",
            step.at
         ))
      },
      None => Err("nothing goes in the voice user's box".to_owned()),
   }
}

/// The card over someone in voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceCard {
   /// The call naming the card's node.
   pub site: usize,
   /// `(out: &mut Option<..>, user, ..) -> out`, whose first word is 0 unless
   /// the card is open for that user.
   pub open: usize,
}

pub fn voice_card(ix: &Index<'_>) -> Found<VoiceCard> {
   let open = ix
      .literal(CARD_OPEN)
      .filter(|func| func.size() <= OPEN_SIZE)
      .one("what opens the card of someone in voice")?;
   super::abi::Abi::sret(&[
      super::abi::Arg::Scalar,
      super::abi::Arg::Scalar,
      super::abi::Arg::Scalar,
   ])
   .check(ix, "what opens the card of someone in voice", open.start)?;
   let (steps, at) = naming(ix, CARD)?;
   Ok(VoiceCard {
      site: steps[at].at,
      open: open.start,
   })
}

/// The row of an incoming call's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CallRow {
   /// The call adding Join, the last of them, `(node, child) -> node`.
   pub site:    usize,
   /// The channel's id, from [`super::Frame::of`].
   pub channel: isize,
}

/// Whether this build draws an incoming call with nodes. Older ones, 2.0.101652
/// among them, write the channel into Join's name.
pub fn has_call_row(ix: &Index<'_>) -> bool {
   ix.text(b"incoming-call-join:").is_empty()
}

/// Whether this build draws the card over someone in voice with nodes.
pub fn has_card(ix: &Index<'_>) -> bool {
   !ix.text(CARD).is_empty()
}

/// Join's name comes with the channel's id as its fourth argument.
pub fn call_row(ix: &Index<'_>, child_node: usize) -> Found<CallRow> {
   let (steps, at) = naming(ix, JOIN)?;
   let id = ix.isa.arg(3).ok_or("no register for the call's channel")?;
   let base = x86_frame(ix.isa.arg(4).is_none()).0;
   let mut channel = None;
   flow::walk(ix.isa, &steps[..=at], |index, _, regs| {
      if index == at
         && let Val::Spilled { slot, bias: 0 } = regs[usize::from(id)]
         && let Val::Stack(frame) = regs[usize::from(base)]
      {
         channel = Some(slot - frame);
      }
   });
   Ok(CallRow {
      site:    added(ix, &steps[at + 1..], child_node)
         .next()
         .ok_or("the incoming call's Join is added nowhere")?,
      channel: channel.ok_or("the incoming call's channel is in no slot")?,
   })
}

/// The steps of the one function naming a node `name`, and which of them calls
/// for it.
fn naming(ix: &Index<'_>, name: &[u8]) -> Found<(Vec<Step>, usize)> {
   let [Some(text), Some(len)] = [ix.isa.arg(1), ix.isa.arg(2)] else {
      return Err("no registers for a node's name".to_owned());
   };
   let label = String::from_utf8_lossy(name).into_owned();
   let texts = ix.text(name);
   let func = ix
      .literal(name)
      .one(&format!("the node {label}"))?;
   let steps = func.flat_steps();
   let mut sites = Vec::new();
   flow::walk(ix.isa, &steps, |index, step, regs| {
      if flow::calls(step)
         && matches!(regs[usize::from(text)], Val::Addr(at) if texts.contains(&at))
         && regs[usize::from(len)] == Val::Imm(name.len() as u64)
      {
         sites.push(index);
      }
   });
   let &[at] = sites.as_slice() else {
      return Err(format!("{label} names {} nodes", sites.len()));
   };
   if hookable(ix, &steps[at]) {
      Ok((steps, at))
   } else {
      Err(format!("the call naming {label} can't be hooked"))
   }
}

/// The hookable calls of `steps` adding a node to another as `child_node` does.
fn added<'a>(
   ix: &'a Index<'_>,
   steps: &'a [Step],
   child_node: usize,
) -> impl Iterator<Item = usize> + 'a {
   let wanted = opens_with(ix, child_node);
   let shape = lengths(ix, child_node);
   steps.iter().filter_map(move |step| {
      let callee = called(ix, step).filter(|_| hookable(ix, step))?;
      let copy = match wanted.len() {
         0 => false,
         // Older builds hand it all to one function, a copy of its own.
         1 => lengths(ix, callee) == shape,
         _ => opens_with(ix, callee) == wanted,
      };
      (copy || callee == child_node).then_some(step.at)
   })
}

/// The first two functions `func` calls. Copies of the one adding a node call
/// the same: what makes the parent its own, and what pushes to its children.
fn opens_with(ix: &Index<'_>, func: usize) -> Vec<usize> {
   const ADD_SIZE: usize = 0x200;
   ix.func(func)
      .ok()
      .filter(|func| func.size() <= ADD_SIZE)
      .map_or_else(Vec::new, |func| {
         let steps = func.steps();
         steps
            .iter()
            .filter_map(|step| called(ix, step))
            .take(2)
            .collect()
      })
}

/// How long each step of `func` is.
fn lengths(ix: &Index<'_>, func: usize) -> Vec<u8> {
   ix.func(func).map_or_else(
      |_| Vec::new(),
      |func| func.steps().iter().map(|step| step.len).collect(),
   )
}

/// What `step` calls, through a slot of Linux builds too.
fn called(ix: &Index<'_>, step: &Step) -> Option<usize> {
   ix.function(step.at)?.callee(step)
}
