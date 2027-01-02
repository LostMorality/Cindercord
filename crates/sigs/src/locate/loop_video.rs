//! Discord's element for a video file, `render(out, &video, window, cx) ->
//! Option<AnyElement>`.
//!
//! Its media viewer and file previews draw it. Asked for a loop it keeps the
//! player itself and plays the file over and over with no controls, as large as
//! its box. The render names both elements it can draw. 2.0.101652 has no loop.

use std::collections::BTreeSet;

use crate::{
   Found,
   index::{
      Index,
      Op,
      Value,
      flow,
   },
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoopVideo {
   pub render: usize,
   /// Where the video keeps an `Option` of a string, a byte of `0xFF` for
   /// `None`.
   pub absent: Vec<usize>,
   /// Where it keeps its first flag of five. The second has it play, the next
   /// two are for sound and transparency, and the last is GPUI's `ObjectFit`.
   pub flags:  usize,
}

impl LoopVideo {
   /// What the video's first word is for a loop, which its copy writes too: the
   /// second kind past the three values a video with controls has there. The
   /// file follows it.
   pub const KIND: u64 = 4;
   /// Room for the video, 0x100 bytes so far.
   pub const CAP: usize = 0x200;

   /// The bytes at [`Self::flags`] that play a loop, silent and covering its
   /// box.
   pub const PLAYING: [u8; 5] = [0, 1, 0, 0, 2];
}

/// The render, and the parts of the video its copy, which the render makes
/// first, tests for `None`.
pub fn loop_video(ix: &Index<'_>) -> Found<LoopVideo> {
   let isa = ix.isa;
   let this = isa.slot_arg(0).ok_or("no first argument register")?;
   let render = ix
      .literal(b"loop-video")
      .and(&ix.literal(b"file-video-halo"))
      .one("loop video renders")?;
   let mut copy = None;
   flow::follow(isa, &render.steps(), this, |step, holds| {
      if let Op::Call(target) = step.op
         && holds(this)
      {
         copy = copy.or(Some(target));
      }
   });
   let copy = ix.func(copy.ok_or("the loop video's render copies none")?)?;
   let (mut loaded, mut absent, mut bytes) = (None, Vec::new(), BTreeSet::new());
   let (mut file, mut kinds) = (false, BTreeSet::new());
   flow::follow(isa, &copy.steps(), this, |step, holds| {
      match step.op {
         Op::Cmp { reg, value: 0xFF } => {
            absent.extend(
               loaded
                  .filter(|&(held, _)| held == reg)
                  .and_then(|(_, at)| usize::try_from(at).ok()),
            );
         },
         // A `SharedString`'s tag, `0x19` for one on the heap.
         Op::CmpMem {
            base,
            offset: 8,
            size: 1,
            value: 0x19,
         } => file |= holds(base),
         Op::Store {
            value: Value::Imm(kind @ 0..=0xFF),
            size: 8,
            ..
         } => {
            kinds.insert(kind);
         },
         _ => {},
      }
      if let Op::Load {
         reg,
         base,
         offset,
         size: 1,
      } = step.op
         && holds(base)
      {
         loaded = Some((reg, offset));
         bytes.extend(usize::try_from(offset));
      }
   });
   if !file || !kinds.contains(&LoopVideo::KIND) {
      return Err(format!(
         "the loop video keeps a file: {file}, kinds {kinds:?}"
      ));
   }
   absent.sort_unstable();
   absent.dedup();
   if absent.is_empty() || absent.iter().any(|&at| at >= LoopVideo::CAP) {
      return Err(format!("the loop video's options are at {absent:x?}"));
   }
   // The copied bytes that are neither an option's nor the file's tag.
   let flags = bytes
      .into_iter()
      .filter(|at| *at > 8 && !absent.contains(at))
      .collect::<Vec<_>>();
   let &[first, .., last] = flags.as_slice() else {
      return Err("the loop video has no flags".to_owned());
   };
   if (flags.len(), last)
      != (
         LoopVideo::PLAYING.len(),
         first + LoopVideo::PLAYING.len() - 1,
      )
   {
      return Err(format!("the loop video's flags are at {flags:x?}"));
   }
   Ok(LoopVideo {
      render: render.start,
      absent,
      flags: first,
   })
}
