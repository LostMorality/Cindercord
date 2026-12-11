//! The site the `normalize-message-links` tweak hooks. Copy Message Link
//! copies a discord.com link whichever build (PTB, Canary) runs.
//!
//! libdiscord's `client/src/ops/links.rs` builds a channel link, which the
//! message link extends with the message id, by formatting
//! `/channels/{guild}/{channel}` and joining it onto the build's web base URL,
//! read from the runtime config:
//!
//! ```text
//! call config
//! mov  rdx, [rax+150h]      ; base url ptr
//! mov  r8,  [rax+158h]      ; base url len
//! mov  [rsp+20h], r14       ; path len
//! mov  rcx, rsi             ; out String
//! mov  r9, rbx              ; path ptr
//! call join_url
//! ```
//!
//! The runtime hooks that one call and hands the join a discord.com base.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
   },
};

/// The template the channel link formats, before the join.
const CHANNELS: &[u8] = b"/channels/";
/// How far into a loaded template [`CHANNELS`] may start.
const TEMPLATE_REACH: usize = 16;
/// The steps between the base url's loads and the join's call.
const REACH: usize = 5;

/// The channel link builder's call that joins the base url and the path.
pub fn channel_link_join(ix: &Index<'_>) -> Found<usize> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the message link join is only located on x86-64".into());
   }
   let ptr = ix.isa.arg(1).ok_or("no second argument register")?;
   let len = ix.isa.arg(2).ok_or("no third argument register")?;
   let mut found = ix
      .source("client/src/ops/links.rs")
      .iter()
      .filter(|func| formats_channels(ix, func))
      .filter_map(|func| {
         let steps = func.steps();
         let joins = steps
            .windows(2)
            .enumerate()
            .filter_map(|(at, pair)| {
               let (
                  Op::Load {
                     reg: first,
                     base,
                     offset,
                     size: 8,
                  },
                  Op::Load {
                     reg: second,
                     base: base2,
                     offset: offset2,
                     size: 8,
                  },
               ) = (pair[0].op, pair[1].op)
               else {
                  return None;
               };
               if first != ptr || second != len || base != base2 || offset2 != offset + 8 {
                  return None;
               }
               let after = &steps[at + 2..(at + 2 + REACH).min(steps.len())];
               let call = after.iter().find(|step| matches!(step.op, Op::Call(_)))?;
               // Nothing between the loads and the call may move the base url.
               let clobbered = after
                  .iter()
                  .take_while(|step| step.at != call.at)
                  .any(|step| step.writes & (1 << ptr | 1 << len) != 0);
               (!clobbered).then_some(call.at)
            })
            .collect::<Vec<_>>();
         match joins[..] {
            [join] => Some(join),
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   let site = crate::one("message link join", &found)?;
   // `call rel32`, which the call-site hook rewrites.
   if ix.image.read(site, 1) != Some(&[0xE8][..]) {
      return Err(format!("message link join {site:#x} is not a direct call"));
   }
   Ok(site)
}

/// Whether `func` loads a template holding `/channels/`.
fn formats_channels(ix: &Index<'_>, func: &Func<'_>) -> bool {
   func.loads().into_iter().any(|target| {
      ix.image
         .read(target, TEMPLATE_REACH + CHANNELS.len())
         .is_some_and(|bytes| {
            bytes
               .windows(CHANNELS.len())
               .any(|window| window == CHANNELS)
         })
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   channel_link_join(ix).map(|at| format!("{at:#x}"))
}
