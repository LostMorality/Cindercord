//! The chat bar's button row, where `phoenix.ui.addComposerButton` draws.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      LITERAL_REACH,
      Op,
      Step,
      Value,
      flow::{
         Regs,
         Val,
         walk,
      },
   },
   locate::{
      CodePatch,
      clears,
   },
   one,
};

/// The chat bar's button row render, the one function loading the gift
/// button wrapper's `gift-button.wrap` element id.
///
/// It takes five arguments and returns its `AnyElement` through the return
/// slot on every desktop.
pub fn composer_buttons(ix: &Index<'_>) -> Found<usize> {
   ix.literal(b"gift-button.wrap")
      .one("composer buttons")
      .map(|func| func.start)
}

/// The emoji button's render when it is its own component, as from build
/// 101321, with the bar's signature. `None` while `bar` names the emoji
/// button's wrapper itself.
pub fn composer_emoji(ix: &Index<'_>, bar: usize) -> Found<Option<usize>> {
   let wrappers = ix.literal(b"emoji-tooltip");
   if wrappers.iter().any(|func| func.start == bar) {
      return Ok(None);
   }
   // Its tooltip key is pooled behind other text on macOS, so any load
   // reaching the key counts, not only the closest literal start.
   let labels = ix.funcs(
      ix.text(b"CHAT_INPUT_BUTTON_INSERT_EMOJI")
         .into_iter()
         .flat_map(|hit| ix.loads_of(hit.saturating_sub(LITERAL_REACH)..hit + 1))
         .map(|(site, _)| site),
   );
   wrappers
      .and(&labels)
      .one("composer emoji button")
      .map(|func| Some(func.start))
}

/// The branch that leaves the composer's Nitro gift button out, and the
/// patch jumping there unconditionally.
///
/// After the `gift-button.wrap` id, the button's block stores `Some` (`1`) in
/// an `Option` and jumps past the `None` store, a zero stored to the stack
/// (build 2383 reloads a register between the store and the jump). The first
/// branch to just before that store skips the button. On x86 it is a `jne
/// rel32`, patched to `nop; jmp` with the same displacement, its two opcode
/// bytes in one word so the rewrite is one atomic store.
pub fn composer_gift(ix: &Index<'_>) -> Found<CodePatch> {
   /// How many steps after the id the `Some` store comes.
   const BLOCK: usize = 128;
   /// How far before the `None` store the skipped button may end.
   const SKIP: usize = 0x20;
   /// How many steps after the `Some` store its jump may come, past the
   /// register loads 101557 makes on Windows between them.
   const GAP: usize = 6;
   // Windows build gb71ec80 pools the id without a NUL, so `literal` misses it.
   let ids = ix
      .text(b"gift-button.wrap")
      .into_iter()
      .flat_map(|text| ix.loads_of(text..text + 1))
      .map(|(site, _)| site)
      .collect::<Vec<_>>();
   let id = one("gift button id", &ids)?;
   let func = ix
      .function(id)
      .ok_or("gift button has no function bounds")?;
   let steps = func.steps();
   let mut regs = Vec::<Regs>::with_capacity(steps.len());
   walk(ix.isa, &steps, |_, _, before| regs.push(*before));
   let at = steps
      .iter()
      .position(|step| step.at == id)
      .ok_or("gift button id not decoded")?;
   let stores_one = |index: usize| {
      match steps[index].op {
         Op::Store {
            value: Value::Imm(1),
            size: 8,
            ..
         } => true,
         Op::Store {
            value: Value::Reg(reg),
            size: 8,
            ..
         } => regs[index][usize::from(reg)] == Val::Imm(1),
         _ => false,
      }
   };
   let after = (at..steps.len().min(at + BLOCK).saturating_sub(1))
      .find_map(|index| {
         let next = steps[index + 1..]
            .iter()
            .take(GAP)
            .find(|step| matches!(step.op, Op::Jump(_) | Op::Call(_) | Op::Branch(_)))?;
         match next.op {
            Op::Jump(after) if stores_one(index) => Some(after),
            _ => None,
         }
      })
      .ok_or("gift button stores no Some")?;
   let none = none_store(ix, &steps, &regs, after)?;
   let skips = |target: usize| (none.saturating_sub(SKIP)..=none).contains(&target);
   let first = steps
      .iter()
      .take_while(|step| step.at < none)
      .position(|step| matches!(step.op, Op::Branch(target) if skips(target)))
      .ok_or_else(|| format!("no branch skips the gift button before {none:#x}"))?;
   let Op::Branch(target) = steps[first].op else {
      return Err("the gift button skip is no branch".to_owned());
   };
   let site = steps[first].at;
   if let Isa::X86_64 { .. } = ix.isa {
      // From 101557 Linux tests three flags in a row, each skipping the button
      // with its own `jne`, and any of them taken always skips it.
      let patchable = |at: usize| ix.image.read(at, 2) == Some(&[0x0F, 0x85][..]) && at % 8 != 7;
      let jne = steps[first..]
         .iter()
         .take_while(|step| {
            !matches!(step.op, Op::Branch(to) | Op::Jump(to) if to != target)
               && !matches!(step.op, Op::Call(_) | Op::Ret)
         })
         .filter(|step| step.op == Op::Branch(target))
         .map(|step| step.at)
         .find(|&at| patchable(at))
         .ok_or_else(|| format!("the gift button branch at {site:#x} is no patchable jne"))?;
      return CodePatch::at(ix, jne, &[0x90, 0xE9]);
   }
   let delta = target.cast_signed() - site.cast_signed();
   if delta % 4 != 0 || !(-(1 << 27)..(1 << 27)).contains(&delta) {
      return Err(format!("gift button branch at {site:#x} out of B range"));
   }
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "checked 26-bit signed word offset"
   )]
   let jump = 0x1400_0000 | (((delta >> 2) as u32) & 0x03FF_FFFF);
   CodePatch::at(ix, site, &jump.to_le_bytes())
}

/// The `None` store, a zero stored to the stack, that ends just before the
/// `Some` branch's jump target `after`.
fn none_store(ix: &Index<'_>, steps: &[Step], regs: &[Regs], after: usize) -> Found<usize> {
   /// How many register loads may sit between the store and the jump's
   /// target, where Windows 2.0.100825 reloads a register, 2.0.101321
   /// zeroes one and 2.0.101557's macOS x64 also spills one.
   const RELOADS: usize = 3;
   let end = steps
      .iter()
      .position(|step| step.at + usize::from(step.len) == after)
      .ok_or_else(|| format!("gift button jumps to {after:#x}, between steps"))?;
   (end.saturating_sub(RELOADS)..=end)
      .rev()
      .take_while(|&index| {
         index == end
            || (index + 1..=end).all(|later| {
               match steps[later].op {
                  Op::Load { .. } | Op::Imm { .. } => true,
                  Op::Store {
                     value: Value::Reg(_),
                     base,
                     ..
                  } => matches!(regs[later][usize::from(base)], Val::Stack(_)),
                  _ => false,
               }
            })
      })
      .find(|&index| {
         let (base, size) = match steps[index].op {
            Op::Store {
               value, base, size, ..
            } if value == Value::Imm(0) || Some(value) == ix.isa.zero().map(Value::Reg) => {
               (base, size)
            },
            _ => {
               let Some((base, _, size)) = clears(ix, &steps[index]) else {
                  return false;
               };
               (base, size)
            },
         };
         size == 8 && matches!(regs[index][usize::from(base)], Val::Stack(_))
      })
      .map(|index| steps[index].at)
      .ok_or_else(|| format!("gift button jumps to {after:#x}, after no None store"))
}

/// Where the chat pane reads its message box's draft, and how an edit
/// reaches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ComposerDraft {
   /// The pane's observer of its editor, `fn(&mut ChatPaneView, &mut
   /// Context<ChatPaneView>)`, which runs after every change to the draft.
   pub change:    usize,
   /// GPUI's entity map lookup, `fn(&EntityMap, id: u32, version: u32)`,
   /// answering the entity's state, null while it is leased or gone.
   pub lookup:    usize,
   /// The `EntityMap` inside `App`.
   pub entities:  usize,
   /// `RichTextState`'s text `String`: its pointer, then its length.
   pub text:      usize,
   /// `RichTextState`'s selection, two byte offsets into the text.
   pub selection: usize,
   /// `RichTextState`'s IME marked range, an `Option<Range<usize>>` whose
   /// tag word reads 0 for `None`.
   pub marked:    usize,
}

/// The text length offsets `steps` test right after each call to `read`,
/// sorted and deduplicated.
fn text_lengths(steps: &[Step], read: usize) -> Vec<usize> {
   let mut lens = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| matches!(step.op, Op::Call(target) if target == read))
      .filter_map(|(at, _)| {
         // A `nop` may follow the call.
         steps[at + 1..].iter().take(2).find_map(|step| {
            match step.op {
               Op::CmpMem {
                  base: 0,
                  offset,
                  size: 8,
                  value: 0,
               } if offset >= 8 => Some(offset.unsigned_abs()),
               _ => None,
            }
         })
      })
      .collect::<Vec<_>>();
   lens.sort_unstable();
   lens.dedup();
   lens
}

/// The draft observer `change`'s callees that read one of `cx`'s entities
/// for `this`, as `(read, lookup, entities offset, calls from change)`.
fn entity_reads(
   ix: &Index<'_>,
   change: &crate::index::Func<'_>,
   this: crate::index::Reg,
   cx: crate::index::Reg,
) -> Vec<(usize, usize, usize, usize)> {
   /// The entity read is a short wrapper around the map lookup.
   const READ_BYTES: usize = 0x100;
   let mut reads = Vec::<(usize, usize, usize, usize)>::new();
   for callee in change.calls() {
      if reads.iter().any(|&(read, ..)| read == callee) {
         continue;
      }
      let Ok(func) = ix.func(callee) else { continue };
      if func.end - func.start > READ_BYTES {
         continue;
      }
      let head = func.steps();
      let entities = head.iter().find_map(|step| {
         match step.op {
            Op::Offset { base, offset, .. } if base == cx && offset > 0 => {
               Some(offset.unsigned_abs())
            },
            _ => None,
         }
      });
      let lookup = head.iter().find_map(|step| {
         match step.op {
            Op::Call(target) => Some(target),
            _ => None,
         }
      });
      let id_loads = head
         .iter()
         .filter(|step| {
            matches!(step.op, Op::Load { base, offset: 0 | 4, size: 4, .. } if base == this)
         })
         .count();
      if let (Some(entities), Some(lookup)) = (entities, lookup)
         && id_loads == 2
      {
         let uses = change.calls().iter().filter(|&&at| at == callee).count();
         reads.push((callee, lookup, entities, uses));
      }
   }
   reads
}

/// The entity reads written out inside `steps` rather than called, as
/// `(lookup, entities offset, text length offsets tested after them)`.
///
/// ```text
/// mov rcx, [cx]; add rcx, entities; mov edx, [id]; mov r8d, [id + 4]; call lookup
/// ...; cmp qword [state + len], 0
/// ```
fn inlined_reads(ix: &Index<'_>, steps: &[Step]) -> Vec<(usize, usize, Vec<usize>)> {
   /// The most steps from the map's offset to the lookup's call.
   const SETUP: usize = 5;
   /// The most steps from the lookup to the test of the text, past the
   /// check of the entity's type.
   const CHECKED: usize = 16;
   let (Some(map), Some(id), Some(version)) = (ix.isa.arg(0), ix.isa.arg(1), ix.isa.arg(2)) else {
      return Vec::new();
   };
   let mut reads = Vec::<(usize, usize, Vec<usize>)>::new();
   for (at, step) in steps.iter().enumerate() {
      let Op::Call(lookup) = step.op else { continue };
      let setup = &steps[at.saturating_sub(SETUP)..at];
      let entities = setup.iter().rev().find_map(|step| {
         match step.op {
            Op::Offset { reg, base, offset } if reg == map && base == map && offset > 0 => {
               Some(offset.unsigned_abs())
            },
            _ => None,
         }
      });
      let half = |half| {
         setup.iter().rev().find_map(|step| {
            match step.op {
               Op::Load {
                  reg,
                  offset,
                  size: 4,
                  ..
               } if reg == half => Some(offset),
               _ => None,
            }
         })
      };
      let (Some(entities), Some(low), Some(high)) = (entities, half(id), half(version)) else {
         continue;
      };
      if high != low + 4 {
         continue;
      }
      let lens = steps[at + 1..]
         .iter()
         .take(CHECKED)
         .take_while(|step| !matches!(step.op, Op::Call(_)))
         .filter_map(|step| {
            match step.op {
               Op::CmpMem {
                  offset,
                  size: 8,
                  value: 0,
                  ..
               } if offset >= 8 => Some(offset.unsigned_abs()),
               _ => None,
            }
         });
      match reads
         .iter_mut()
         .find(|read| (read.0, read.1) == (lookup, entities))
      {
         Some(read) => read.2.extend(lens),
         None => reads.push((lookup, entities, lens.collect())),
      }
   }
   for (.., lens) in &mut reads {
      lens.sort_unstable();
      lens.dedup();
   }
   reads
}

/// The draft observer of a build whose binary no longer names its file, with
/// its entity lookup, the entities' offset and the text's length offset: the
/// one function nothing calls that opens with its pane's editor, reads it
/// where it stands and tests one length of it.
fn unnamed_observer<'ix>(
   ix: &'ix Index<'_>,
   this: crate::index::Reg,
   editor: usize,
   opening: usize,
) -> Found<(crate::index::Func<'ix>, usize, usize, usize)> {
   let takes_editor = ix.heads(opening, |head| {
      head.iter().any(|step| {
         matches!(step.op, Op::Offset { base, offset, .. }
            if base == this && offset > 0 && offset.unsigned_abs() == editor)
      })
   });
   let found = takes_editor.iter().filter_map(|func| {
      if func.callers().iter().next().is_some() {
         return None;
      }
      let reads = inlined_reads(ix, &func.steps());
      let mut tested = reads
         .iter()
         .filter_map(|(lookup, entities, lens)| {
            match lens.as_slice() {
               &[len] => Some((*lookup, *entities, len)),
               _ => None,
            }
         });
      let (lookup, entities, len) = tested.next()?;
      tested
         .next()
         .is_none()
         .then_some((*func, lookup, entities, len))
   });
   one("draft observer", &found.collect::<Vec<_>>())
}

/// `RichTextState`'s selection, off the state whose text length is at `len`:
/// `insert_text` picks it when the marked range is empty.
fn selection(ix: &Index<'_>, this: crate::index::Reg, len: usize) -> Found<usize> {
   /// How many steps `insert_text` takes to pick its range.
   const PICK: usize = 28;
   let picks = ix.heads(PICK, |head| {
      let loads = |at: usize| {
         head.iter().any(|step| {
            matches!(step.op, Op::Load { base, offset, size: 8, .. }
               if base == this && offset >= 0 && offset.unsigned_abs() == at)
         })
      };
      let offsets = head
         .iter()
         .filter_map(|step| {
            match step.op {
               Op::Offset { base, offset, .. } if base == this && offset > 0 => {
                  Some(offset.unsigned_abs())
               },
               _ => None,
            }
         })
         .collect::<Vec<_>>();
      loads(0)
         && loads(len - 8)
         && loads(len)
         && offsets.contains(&8)
         && offsets.contains(&0x10)
         && offsets.iter().any(|&at| at > len && offsets.contains(&(at + 8)))
   });
   let pick = picks.one("rich text insert")?;
   pick
      .head(PICK)
      .iter()
      .filter_map(|step| {
         match step.op {
            Op::Offset { base, offset, .. } if base == this && offset > 0 => {
               Some(offset.unsigned_abs())
            },
            _ => None,
         }
      })
      .filter(|&at| at > len)
      .min()
      .ok_or_else(|| "rich text insert picks no selection".to_owned())
}

/// The draft's change observer, the one function of the chat pane's
/// `pane_composer_change.rs`, and from it the entity read it repeats and the
/// text it tests;
///
/// then `RichTextState::insert_text`, which picks the marked
/// range or else the selection before reading the text.
pub fn composer_draft(ix: &Index<'_>) -> Found<ComposerDraft> {
   /// How many steps into the observer its editor's address is taken.
   const OPENING: usize = 24;
   let (Some(this), Some(cx)) = (ix.isa.arg(0), ix.isa.arg(1)) else {
      return Err("no argument registers".to_owned());
   };
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the draft observer is only read on x86-64".to_owned());
   }
   let editor = crate::locate::gpui::composer_input::locate(ix)?.editor;
   let mut found = ix.source("chat\\pane_composer_change.rs");
   if found.iter().next().is_none() {
      found = ix.source("chat/pane_composer_change.rs");
   }
   if found.iter().next().is_none() {
      let (change, lookup, entities, len) = unnamed_observer(ix, this, editor, OPENING)?;
      return Ok(ComposerDraft {
         change: change.start,
         lookup,
         entities,
         text: len - 8,
         selection: selection(ix, this, len)?,
         marked: 0,
      });
   }
   let change = found.one("draft observer")?;
   let steps = change.steps();
   if !steps.iter().take(OPENING).any(|step| {
      matches!(step.op, Op::Offset { base, offset, .. }
         if base == this && offset.unsigned_abs() == editor && offset > 0)
   }) {
      return Err(format!(
         "draft observer {:#x} takes no editor at +{editor:#x}",
         change.start
      ));
   }
   let mut reads = entity_reads(ix, &change, this, cx);
   reads.retain(|&(.., uses)| uses >= 3);
   let &[(read, lookup, entities, _)] = reads.as_slice() else {
      return Err(format!("draft observer reads {} entities", reads.len()));
   };
   let lens = text_lengths(&steps, read);
   let &[len] = lens.as_slice() else {
      return Err(format!("draft observer tests {} text lengths", lens.len()));
   };
   let text = len - 8;
   if !steps
      .iter()
      .any(|step| matches!(step.op, Op::Load { base: 0, offset, size: 8, .. } if offset.unsigned_abs() == text))
   {
      return Err(format!("draft observer never loads the text at +{text:#x}"));
   }
   Ok(ComposerDraft {
      change: change.start,
      lookup,
      entities,
      text,
      selection: selection(ix, this, len)?,
      marked: 0,
   })
}

#[cfg(all(test, feature = "file"))]
mod tests {
   use crate::{
      file::BinaryFile,
      index::{
         Index,
         Isa,
      },
   };

   /// Runs the draft locator on the build `SUNBIRD_DISCORD_EXE` names.
   #[test]
   #[ignore = "needs SUNBIRD_DISCORD_EXE"]
   fn locates_the_draft_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::composer_draft(&ix).unwrap();
      println!("{found:x?}");
      assert!(found.selection > found.text + 8);
      assert_eq!(found.marked, 0);
   }
}
