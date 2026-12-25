//! How the chat pane takes files the user dropped on it or pasted into it.
//!
//! Two methods of `ChatPaneView` in `chat/pane_staging.rs`:
//!
//! - `files_dropped(&mut self, paths: Vec<PathBuf>, shift: bool, &mut Window,
//!   &mut Context<Self>)`, the drop handler. It takes the drop overlay down,
//!   stages the files as `"drag_drop"` (none for an empty vector) and focuses
//!   the message box, which is what tells this pane from the other views that
//!   take drops: its `Entity` is the field the composer insertion edits.
//! - `add_files(&mut self, paths: Vec<PathBuf>, source: Option<&'static str>,
//!   &mut Context<Self>) -> bool`, which pasted files go through as
//!   `"clipboard"` and picked ones as `"file_picker"`.
//!
//! Both get the vector by pointer and own it, and hand its pointer and length
//! to one function that reads each file, where a `PathBuf`'s 32 bytes on
//! Windows show as the length shifted by 5:
//!
//! ```text
//! mov  rax, rdx          ; paths
//! mov  rdx, [rax+8]
//! mov  r8, [rax+10h]
//! lea  rcx, [rbp+40h]
//! call stage             ; shl rdi, 5
//! ```

use iced_x86::Mnemonic;
use phoenix_hook::image::Format;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Native,
      Op,
      Step,
   },
};

const FILE: &str = "pane_staging.rs";
const DROPPED: &[u8] = b"drag_drop";
const PASTED: &[u8] = b"clipboard";
const PICKED: &[u8] = b"file_picker";
/// How far before a call its source is loaded.
const LOAD: usize = 12;
/// How far into a function that reads files it measures their paths.
const HEAD: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatFiles {
   pub files_dropped: usize,
   pub add_files:     usize,
}

fn supported(ix: &Index<'_>) -> bool {
   matches!(ix.isa, Isa::X86_64 { win64: true }) && ix.image.format == Format::Pe
}

/// What functions loading the text `source` pass it to as the third and
/// fourth arguments, a `&str`.
fn takers(ix: &Index<'_>, source: &[u8]) -> Vec<usize> {
   let (Some(text), Some(len)) = (ix.isa.arg(2), ix.isa.arg(3)) else {
      return Vec::new();
   };
   let mut found = Vec::new();
   for func in ix.literal(source).iter() {
      let steps = func.steps();
      for (at, step) in steps.iter().enumerate() {
         let Op::Call(target) = step.op else { continue };
         let given = |arg: u8| {
            steps[at.saturating_sub(LOAD)..at]
               .iter()
               .rev()
               .take_while(|step| !matches!(step.op, Op::Call(_)))
               .find(|step| step.writes & (1 << arg) != 0)
               .map(|step| step.op)
         };
         if let Some(Op::Addr { target: at, .. }) = given(text)
            && ix.image.read(at, source.len()) == Some(source)
            && matches!(given(len), Some(Op::Imm { value, .. }) if value == source.len() as u64)
            && !found.contains(&target)
         {
            found.push(target);
         }
      }
   }
   found
}

/// The calls of `func` handed the pointer and length of the `Vec` behind its
/// second argument, kept in a register or the frame.
fn measures(ix: &Index<'_>, func: &Func<'_>) -> Vec<usize> {
   let (Some(pointer), Some(count)) = (ix.isa.arg(1), ix.isa.arg(2)) else {
      return Vec::new();
   };
   let steps = func.steps();
   let read = |step: &Step, into, field| match step.op {
      Op::Load {
         reg,
         base,
         offset,
         size: 8,
      } if reg == into && offset == field => Some(base),
      _ => None,
   };
   steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         let Op::Call(target) = step.op else {
            return None;
         };
         let before = &steps[at.saturating_sub(LOAD)..at];
         let first = before.iter().rposition(|step| read(step, pointer, 8).is_some())?;
         let second = before.iter().rposition(|step| read(step, count, 16).is_some())?;
         // The pointer is read over the vector's own register, so the length
         // comes through a copy of it.
         let whole = before[first.min(second)..]
            .iter()
            .all(|step| !matches!(step.op, Op::Call(_)));
         let from = read(&before[second], count, 16)?;
         let same = read(&before[first], pointer, 8) == Some(from)
            || before[..first].iter().any(|step| {
               matches!(step.op, Op::Move { dst, src } if dst == from && src == pointer)
            });
         (first < second && whole && same).then_some(target)
      })
      .collect()
}

/// Whether the function at `at` steps through 32 byte entries.
fn steps_by_32(ix: &Index<'_>, at: usize) -> bool {
   ix.func(at).is_ok_and(|func| {
      func
      .steps()
      .iter()
      .take(HEAD)
      .any(|step| {
         matches!(step.native, Native::X86(Mnemonic::Shl))
            // `shl r64, 5`: a REX.W, C1 /4, 5.
            && ix.image.read(step.at, 4).is_some_and(|code| {
               code[0] & 0xF8 == 0x48 && code[1] == 0xC1 && code[2] & 0xF8 == 0xE0 && code[3] == 5
            })
      })
   })
}

/// The function `at` is, or jumps to at once.
fn past_jump(ix: &Index<'_>, at: usize) -> usize {
   let first = ix
      .func(at)
      .ok()
      .and_then(|func| func.steps().first().map(|step| step.op));
   match first {
      Some(Op::Jump(target)) => target,
      _ => at,
   }
}

/// What reads the files of the vector `func` owns.
fn stage(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
   measures(ix, func)
      .into_iter()
      .map(|at| past_jump(ix, at))
      .find(|&at| steps_by_32(ix, at))
}

/// Both methods, of the pane whose message box is the `Entity` at `editor`.
pub fn chat_files(ix: &Index<'_>, editor: usize) -> Found<ChatFiles> {
   if !supported(ix) {
      return Err("a chat's dropped files are only located on Windows x86-64".to_owned());
   }
   let focuses = |func: &Func<'_>| {
      func.steps().iter().any(
         |step| matches!(step.op, Op::Offset { offset, .. } if usize::try_from(offset) == Ok(editor)),
      )
   };
   let source = ix.source(FILE);
   let handlers = ix
      .literal(DROPPED)
      .iter()
      .filter(|func| source.iter().any(|other| other.start == func.start) && focuses(func))
      .filter_map(|func| Some((func.start, stage(ix, func)?)))
      .collect::<Vec<_>>();
   let (files_dropped, reads) = crate::one("the chat's drop handler", &handlers)?;

   let picked = takers(ix, PICKED);
   let mut found = Vec::new();
   for at in takers(ix, PASTED) {
      if picked.contains(&at) && stage(ix, &ix.func(at)?) == Some(reads) {
         found.push(at);
      }
   }
   Ok(ChatFiles {
      files_dropped,
      add_files: crate::one("the chat's pasted files", &found)?,
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   if !supported(ix) {
      return Ok("unsupported desktop target".to_owned());
   }
   let editor = super::gpui::composer_input::locate(ix)?.editor;
   let found = chat_files(ix, editor)?;
   Ok(format!(
      "dropped {}, added {}",
      crate::locate::hookable(ix, found.files_dropped)?,
      crate::locate::hookable(ix, found.add_files)?
   ))
}
