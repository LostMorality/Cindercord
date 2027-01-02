//! `MenuItem::Submenu`, which plugin message actions copy for their submenus.

#[cfg(desktop_locators)]
use std::collections::{
   HashMap,
   HashSet,
};

#[cfg(desktop_locators)] use phoenix_hook::image::Image;

use crate::{
   Found,
   index::{
      Index,
      Op,
      Reg,
      Step,
      Value,
      flow,
   },
};
#[cfg(desktop_locators)]
use crate::locate::vec_push::{
   GrowLayout,
   VecPush,
};
#[cfg(desktop_locators)]
use crate::{
   index::{
      Func,
      flow::{
         Regs,
         Val,
      },
   },
   layout,
   locate::{
      abi::{
         Abi,
         Arg::{
            Ptr,
            Scalar,
         },
      },
      arg_offset,
      clears,
      copies,
      http::{
         parked_slots,
         seeded_spills,
      },
      regs_of,
      seeded_steps,
   },
   one,
   only,
};

/// `MenuItem::Submenu`, from the constructor Discord's own submenus ("Create
/// Reminder", "Apps") go through.
#[derive(
   Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct SubmenuLayout {
   pub tag:        u64,
   /// The `Rc<dyn Fn() -> Vec<MenuItem>>` that builds the items on opening,
   /// its vtable in the next word.
   pub builder:    usize,
   /// A word the constructor sets to `kind_value` past the builder.
   pub kind:       usize,
   pub kind_value: u64,
   /// `MenuItemProps`, `props_size` bytes.
   pub props:      usize,
   pub props_size: usize,
}

/// Instructions a constructor runs before its last store: its frame, the
/// label's conversion, the props copy and the variant's words.
const HEAD: usize = 40;

/// Every copy of `MenuItem::submenu(label, builder)` copies the props it built
/// to `out + props`, then stores the tag at `out`, the builder's `Rc` and
/// vtable, and the kind word. On x86-64:
///
/// ```text
/// lea rdi, [rbx + props]; ..; mov ecx, props_size; rep movsb
/// mov qword ptr [rbx], tag
/// mov [rbx + builder], rax
/// lea rax, [rip + vtable]; mov [rbx + builder + 8], rax
/// mov qword ptr [rbx + kind], kind_value
/// ```
///
/// arm64 copies through an outlined stub that loads the length before its
/// `b memcpy`. Tags 0 and 1 share this shape, and only tag 1's builders take
/// no arguments past `self`, as Sunbird's do. Every copy of the layout whose
/// builders never read one must agree.
pub fn submenu(ix: &Index<'_>) -> Found<SubmenuLayout> {
   let sp = ix.isa.sp();
   let len = ix.isa.arg(2).ok_or("ISA has no arg2 register")?;
   let shapes = ix
      .heads(HEAD, |head| shape(head, sp, |_| Some(0)).is_some())
      .iter()
      .filter_map(|func| {
         shape(&func.head(HEAD), sp, |target| {
            // The length goes to memcpy's third argument.
            ix.outlined(target, 4)?.iter().find_map(|step| {
               match step.op {
                  Op::Imm { reg, value } if reg == len => Some(value),
                  _ => None,
               }
            })
         })
      })
      .collect::<Vec<_>>();
   let builders = shapes
      .into_iter()
      .filter_map(|(layout, vtable)| Some((layout, takes_context(ix, vtable)?)))
      .collect::<Vec<_>>();
   let contextual = builders
      .iter()
      .filter(|(_, context)| *context)
      .map(|(layout, _)| *layout)
      .collect::<Vec<_>>();
   let mut found = builders
      .into_iter()
      .map(|(layout, _)| layout)
      .filter(|layout| !contextual.contains(layout))
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   match found.as_slice() {
      [layout] => Ok(*layout),
      [] => Err("no MenuItem::submenu constructor".to_owned()),
      layouts => {
         Err(format!(
            "MenuItem::submenu constructors disagree: {layouts:x?}"
         ))
      },
   }
}

/// `Fn::call` in an `Rc<dyn Fn>` vtable.
const CALL: usize = 0x28;

/// Whether the builder whose vtable is `vtable` reads through an argument past
/// `self` (Discord's `Fn(&mut Window, &mut App)` builders), `None` when it is
/// no closure vtable.
fn takes_context(ix: &Index<'_>, vtable: usize) -> Option<bool> {
   let size = ix.image.read_usize(vtable + 8)?;
   let align = ix.image.read_usize(vtable + 16)?;
   let call = ix.image.read_usize(vtable + CALL)?;
   if size > 0x400 || !align.is_power_of_two() || align > 16 || !ix.image.is_code(call) {
      return None;
   }
   let steps = ix.func(call).ok()?.flat_steps();
   let this = usize::from(ix.isa.arg(0) == Some(ix.isa.sret()));
   Some((this + 1..=this + 2).any(|index| {
      ix.isa.arg(index).is_some_and(|reg| flow::dereferenced(ix.isa, &steps, reg).is_some())
   }))
}

/// What a store wrote, with constants loaded into a register first (arm64
/// stores them from one) followed through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Word {
   Imm(u64),
   Addr(usize),
   Other,
}

struct Stored {
   /// Its place in the head.
   step:   usize,
   base:   Reg,
   offset: isize,
   word:   Word,
}

/// `(step, base, offset)`: a field's address.
type Field = (usize, Reg, isize);

const fn imm(op: Op) -> Option<u64> {
   match op {
      Op::Imm { value, .. } => Some(value),
      _ => None,
   }
}

/// The head's 8-byte stores and field addresses.
fn trace(head: &[Step]) -> (Vec<Stored>, Vec<Field>) {
   let mut regs = [Word::Other; 32];
   let mut fields: Vec<Field> = Vec::new();
   let mut stores = Vec::new();
   for (index, step) in head.iter().enumerate() {
      let word = |value: Value| {
         match value {
            Value::Imm(imm) => Word::Imm(imm),
            Value::Reg(reg) => regs.get(usize::from(reg)).copied().unwrap_or(Word::Other),
         }
      };
      match step.op {
         Op::Store {
            value,
            base,
            offset,
            size: 8,
         } => {
            stores.push(Stored {
               step: index,
               base,
               offset,
               word: word(value),
            });
         },
         Op::StorePair {
            values,
            base,
            offset,
            size: 8,
         } => {
            for (at, reg) in [offset, offset + 8].into_iter().zip(values) {
               stores.push(Stored {
                  step: index,
                  base,
                  offset: at,
                  word: word(Value::Reg(reg)),
               });
            }
         },
         _ => {},
      }
      for (reg, slot) in regs.iter_mut().enumerate() {
         if step.writes & (1 << reg) != 0 {
            *slot = Word::Other;
         }
      }
      match step.op {
         Op::Imm { reg, value } => {
            if let Some(slot) = regs.get_mut(usize::from(reg)) {
               *slot = Word::Imm(value);
            }
         },
         Op::Addr { reg, target } => {
            if let Some(slot) = regs.get_mut(usize::from(reg)) {
               *slot = Word::Addr(target);
            }
         },
         Op::Offset { base, offset, .. } => fields.push((index, base, offset)),
         _ => {},
      }
   }
   (stores, fields)
}

/// The layout and the builder's vtable. `copied` reads the length an
/// outlined copy stub at its address loads.
fn shape(
   head: &[Step],
   sp: Reg,
   copied: impl Fn(usize) -> Option<u64>,
) -> Option<(SubmenuLayout, usize)> {
   let (stores, fields) = trace(head);
   let small = |word| matches!(word, Word::Imm(imm) if imm < 0x10);
   let at = |base, offset| {
      stores
         .iter()
         .find(|store| store.base == base && store.offset == offset)
         .map(|store| store.word)
   };
   let tag = stores
      .iter()
      .find(|store| store.offset == 0 && store.base != sp && small(store.word))?;
   let base = tag.base;
   let (builder, vtable) = stores.iter().find_map(|store| {
      match at(base, store.offset + 8) {
         Some(Word::Addr(vtable))
            if store.base == base && store.offset > 0 && store.word == Word::Other =>
         {
            Some((store, vtable))
         },
         _ => None,
      }
   })?;
   let kind = stores
      .iter()
      .find(|store| store.base == base && store.offset > builder.offset + 8 && small(store.word))?;
   // The props are copied in before the variant's words go on.
   let &(field, _, props) = fields.iter().find(|&&(step, field_base, offset)| {
      step < tag.step && field_base == base && offset > kind.offset
   })?;
   let size = head.get(field + 1..tag.step)?.iter().find_map(|step| {
      match step.op {
         Op::Call(target) | Op::Jump(target) => Some(copied(target)),
         op => imm(op).map(Some),
      }
   })?;
   let word = |word| {
      match word {
         Word::Imm(imm) => Some(imm),
         Word::Addr(_) | Word::Other => None,
      }
   };
   let layout = SubmenuLayout {
      tag:        word(tag.word)?,
      builder:    usize::try_from(builder.offset).ok()?,
      kind:       usize::try_from(kind.offset).ok()?,
      kind_value: word(kind.word)?,
      props:      usize::try_from(props).ok()?,
      props_size: usize::try_from(size?).ok()?,
   };
   Some((layout, vtable))
}

/// `MenuItem` and its `Action` variant.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct MenuLayout {
   pub size:         usize,
   /// `MenuItemProps` inside `MenuItem::Action`.
   pub props:        usize,
   pub props_size:   usize,
   pub action_tag:   u64,
   /// The click handler `Rc<dyn Fn>`, and the word before it Discord zeroes.
   pub on_click:     usize,
   pub on_click_tag: usize,
}

/// What `phoenix.ui.addMessageAction` needs from `MessageContextMenu`: the
/// builder, where its input holds the message and its ids, and the
/// `MenuItem` constructors its items are made with.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct MessageMenu {
   /// Takes the input by value and returns `Vec<MenuItem>` through its
   /// return slot.
   pub build_fn:               usize,
   /// The input field holding `&Message`.
   pub message:                usize,
   pub message_id_offset:      usize,
   pub channel_id_offset:      usize,
   /// `Message::channel_id`, which the builder's permission check reads.
   pub message_channel_offset: usize,
   /// `props_new(out, &SharedString, ..)`.
   pub props_new:              usize,
   /// `with_id(out, item, ptr, len)`.
   pub with_id:                usize,
   /// `with_icon(out, item, icon)`.
   pub with_icon:              usize,
   /// `with_color(out, item, color)`, which Discord calls with 2 (danger) on
   /// destructive actions.
   pub with_color:             Option<usize>,
   pub vec_push:               VecPush,
   /// `MenuItem::Separator`'s tag, from a push of an item that is only a tag.
   pub separator_tag:          Option<u64>,
   pub layout:                 MenuLayout,
}

/// The most common value occurring at least `least` times.
#[cfg(desktop_locators)]
fn most_common(values: impl IntoIterator<Item = usize>, least: usize) -> Option<usize> {
   let mut counts = HashMap::<usize, usize>::new();
   for value in values {
      *counts.entry(value).or_default() += 1;
   }
   counts
      .into_iter()
      .filter(|&(_, count)| count >= least)
      .max_by_key(|&(value, count)| (count, std::cmp::Reverse(value)))
      .map(|(value, _)| value)
}

/// What a register or a store's value holds as a constant, the zero register
/// included.
#[cfg(desktop_locators)]
fn constant(ix: &Index<'_>, regs: &Regs, value: Value) -> Option<u64> {
   match value {
      Value::Imm(imm) => Some(imm),
      Value::Reg(reg) if Some(reg) == ix.isa.zero() => Some(0),
      Value::Reg(reg) => {
         match regs[usize::from(reg)] {
            Val::Imm(imm) => Some(imm),
            _ => None,
         }
      },
   }
}

/// Each 8-byte word a step stores, as `(base, offset, value)`.
#[cfg(desktop_locators)]
pub(super) fn stored_words(ix: &Index<'_>, step: &Step) -> Vec<(Reg, isize, Value)> {
   match step.op {
      Op::Store {
         value,
         base,
         offset,
         size: 8,
      } => vec![(base, offset, value)],
      Op::StorePair {
         values: [first, second],
         base,
         offset,
         size: 8,
      } => {
         vec![
            (base, offset, Value::Reg(first)),
            (base, offset + 8, Value::Reg(second)),
         ]
      },
      _ => {
         clears(ix, step)
            .filter(|&(.., size)| size == 8)
            .map_or_else(Vec::new, |(base, offset, _)| {
               vec![(base, offset, Value::Imm(0))]
            })
      },
   }
}

/// A `MenuItem::Action` constructor core: the props constructor it calls and
/// the layout it writes, with the layout's size left 0.
#[cfg(desktop_locators)]
#[derive(Clone, Copy)]
struct ActionCore {
   props_new: usize,
   layout:    MenuLayout,
}

/// A `MenuItem::Action` constructor's core, [`ActionCore`].
///
/// It builds the props into a stack slot (`props_new`), copies them to `out +
/// props`, zeroes the word before the click handler, stores the handler's
/// `Rc` and vtable, and writes the variant's tag at `out`:
///
/// ```text
/// lea rdi, [out + props]; lea rsi, [props]; mov ecx, props_size; rep movsb
/// and qword ptr [out + on_click - 8], 0
/// mov [out + on_click], rc; lea rax, [vtable]; mov [out + on_click + 8], rax
/// mov qword ptr [out], tag
/// ```
///
/// arm64 copies through `memcpy`, stores the handler with `stp rc, vtable`
/// and the tag with `stp tag, xzr`, which zeroes the same word.
#[cfg(desktop_locators)]
fn action_core(ix: &Index<'_>, core: &Func<'_>) -> Option<ActionCore> {
   let slot = ix.isa.slot()?;
   let steps = seeded_steps(ix, core.flat_steps(), &[(slot, 0)]);
   let regs = regs_of(ix, &steps);
   let props_new = steps.iter().enumerate().find_map(|(at, step)| {
      match (step.op, regs[at][usize::from(slot)]) {
         (Op::Call(callee), value @ Val::Stack(_)) if arg_offset(value).is_none() => Some(callee),
         _ => None,
      }
   })?;
   let (props, props_size) = copies(ix, &steps, &regs).into_iter().find_map(|copy| {
      let props = arg_offset(copy.dest).filter(|&props| props > 0)?;
      Some((usize::try_from(props).ok()?, copy.len))
   })?;
   let mut words = Vec::new();
   for (at, step) in steps.iter().enumerate() {
      for (base, offset, value) in stored_words(ix, step) {
         if let Some(into) = arg_offset(regs[at][usize::from(base)]) {
            words.push((at, into + offset, value));
         }
      }
   }
   let word = |field: isize| words.iter().find(|&&(_, at, _)| at == field);
   let &(tag_at, _, tag) = word(0)?;
   let action_tag = constant(ix, &regs[tag_at], tag).filter(|&tag| tag < 0x10)?;
   // Two handler layouts in one core leave which is the action's open.
   let mut handlers = words.iter().filter_map(|&(_, field, value)| {
      let Value::Reg(_) = value else {
         return None;
      };
      let &(vtable_at, _, vtable) = word(field + 8)?;
      let Value::Reg(vtable) = vtable else {
         return None;
      };
      let &(zero_at, _, zero) = word(field - 8)?;
      let on_click = usize::try_from(field)
         .ok()
         .filter(|&at| at >= 0x10 && at + 16 <= props)?;
      let handler = matches!(regs[vtable_at][usize::from(vtable)], Val::Addr(_))
         && constant(ix, &regs[zero_at], zero) == Some(0);
      handler.then_some(on_click)
   });
   let on_click = handlers.next()?;
   if handlers.any(|field| field != on_click) {
      return None;
   }
   Some(ActionCore {
      props_new,
      layout: MenuLayout {
         size: 0,
         props,
         props_size,
         action_tag,
         on_click,
         on_click_tag: on_click - 8,
      },
   })
}

/// The tag of the payload-less `MenuItem` other menus push: the only word
/// stored into the item's stack slot right before the call. Every such push
/// must agree.
#[cfg(desktop_locators)]
fn separator_tag(ix: &Index<'_>, vec_push: &Func<'_>, layout: &MenuLayout) -> Option<u64> {
   const BEFORE: usize = 12;
   let item = ix.isa.arg(1)?;
   let mut tags = Vec::new();
   for caller in vec_push.flat_callers() {
      let steps = caller.flat_steps();
      for (at, step) in steps.iter().enumerate() {
         if step.op != Op::Call(vec_push.start) {
            continue;
         }
         let window = &steps[at.saturating_sub(BEFORE)..=at];
         let regs = regs_of(ix, window);
         let Some(Val::Stack(slot)) = regs.last().map(|regs| regs[usize::from(item)]) else {
            continue;
         };
         let size = isize::try_from(layout.size).unwrap_or(isize::MAX);
         let stores = window
            .iter()
            .enumerate()
            .filter_map(|(index, step)| {
               let (base, offset, size_of, value) = match step.op {
                  Op::Store {
                     value,
                     base,
                     offset,
                     size,
                  } => (base, offset, size, value),
                  Op::StorePair {
                     values: [first, _],
                     base,
                     offset,
                     size,
                  } => (base, offset, size * 2, Value::Reg(first)),
                  _ => return None,
               };
               let Val::Stack(from) = regs[index][usize::from(base)] else {
                  return None;
               };
               let field = from + offset - slot;
               (0..size)
                  .contains(&field)
                  .then_some((index, field, size_of, value))
            })
            .collect::<Vec<_>>();
         if let [(index, 0, 8, value)] = stores[..]
            && let Some(tag) = constant(ix, &regs[index], value)
            && tag < 0x10
            && tag != layout.action_tag
         {
            tags.push(tag);
         }
      }
   }
   tags.sort_unstable();
   tags.dedup();
   match tags[..] {
      [tag] => Some(tag),
      _ => None,
   }
}

/// [`MessageMenu`], from the one builder that loads the bare
/// `MessageContextMenu` name.
///
/// - The builder clones the message out of its input (`&input.message` into the
///   first argument, then a call), and reads the input's channel and message
///   ids as adjacent words.
/// - A permission check the clone is passed to looks the channel up by
///   `&message.channel_id` in its second argument (100825 moved it a call
///   deeper and well past the name).
/// - Its items are built `label -> MenuItem::new::<F> -> with_id(ptr, len) ->
///   [with_icon(icon)] -> [with_color(2)] -> push`, and each
///   `MenuItem::new::<F>` reaches an `Action` core a few small calls down.
#[cfg(desktop_locators)]
pub fn message_context_menu(ix: &Index<'_>) -> Found<MessageMenu> {
   let sites = ix
      .text(b"MessageContextMenu")
      .into_iter()
      .flat_map(|hit| ix.loads_of(hit..hit + 1))
      .map(|(site, _)| site)
      .collect::<Vec<_>>();
   let mut builders = sites
      .iter()
      .filter_map(|&site| ix.function(site))
      .map(|func| func.start)
      .collect::<Vec<_>>();
   builders.sort_unstable();
   builders.dedup();
   // 2.0.3 also loads the name from enum name tables, whose functions decode
   // no menu, so the builder is the one candidate that decodes.
   let menus = builders
      .iter()
      .filter_map(|&build| menu_from(ix, ix.func(build).ok()?).ok())
      .collect::<Vec<_>>();
   match <[MessageMenu; 1]>::try_from(menus) {
      Ok([menu]) => Ok(menu),
      Err(menus) if menus.is_empty() => {
         // The builder is the biggest loader, so its error is the one to tell.
         let biggest = builders
            .iter()
            .filter_map(|&build| ix.func(build).ok())
            .max_by_key(Func::size)
            .ok_or("MessageContextMenu builder not found")?;
         menu_from(ix, biggest)
      },
      Err(menus) => {
         Err(format!(
            "{} MessageContextMenu builders decode",
            menus.len()
         ))
      },
   }
}

#[cfg(desktop_locators)]
#[expect(clippy::too_many_lines, reason = "one pass per located part")]
fn menu_from(ix: &Index<'_>, build: Func<'_>) -> Found<MessageMenu> {
   const HEAD: usize = 64;
   let input = ix.isa.slot_arg(0).ok_or("ISA has no input register")?;
   let (Some(first), Some(second)) = (ix.isa.arg(0), ix.isa.arg(1)) else {
      return Err("ISA has no argument registers".to_owned());
   };
   let (Some(value), Some(len)) = (ix.isa.slot_arg(1), ix.isa.slot_arg(2)) else {
      return Err("ISA has no setter argument registers".to_owned());
   };
   // The message's address goes to the clone after its return slot, which
   // arm64 passes in `x8`.
   let by_ref = if ix.isa.arg(0) == Some(ix.isa.sret()) {
      second
   } else {
      first
   };
   let steps = build.flat_steps();

   let head = &steps[..steps.len().min(HEAD)];
   let mut message = None;
   let mut cloned = None;
   // From build 101557 the field holds the message's address, which the
   // builder clones into a slot of its own.
   let mut into_slot = false;
   let mut loaded = Vec::new();
   let mut index = 0;
   flow::follow(ix.isa, head, input, |step, holds| {
      let at = index;
      index += 1;
      let fields = 0x20..0x400;
      let by_address = matches!(step.op, Op::Load { .. });
      match step.op {
         Op::Offset { reg, base, offset }
         | Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } if reg == (if by_address { by_ref } else { first })
            && holds(base)
            && fields.contains(&offset)
            && message.is_none() =>
         {
            cloned = head[at + 1..]
               .iter()
               .take(3)
               .position(flow::calls)
               .map(|call| at + 1 + call);
            message = cloned.map(|_| offset);
            into_slot = by_address;
         },
         Op::Load {
            base,
            offset,
            size: 8,
            ..
         } if holds(base) && fields.contains(&offset) => loaded.push(offset),
         Op::LoadPair {
            base,
            offset,
            size: 8,
            ..
         } if holds(base) && fields.contains(&offset) => loaded.extend([offset, offset + 8]),
         _ => {},
      }
   });
   let message = message.ok_or("MessageContextMenu message field not found")?;
   let channel_id_offset = loaded
      .iter()
      .find_map(|&offset| {
         loaded
            .iter()
            .find(|&&other| other.abs_diff(offset) == 8)
            .map(|&other| other.min(offset))
      })
      .ok_or("MessageContextMenu id loads not found")?;

   let cloned = cloned.ok_or("MessageContextMenu message clone not found")?;
   let regs = regs_of(ix, &steps);
   let (from, holder) = if into_slot {
      moved_clone(ix, &steps, &regs, cloned)
         .ok_or("MessageContextMenu message clone's copy not found")?
   } else {
      (cloned + 1, ix.isa.ret())
   };
   let message_channel_offset = message_channel_offset(ix, &steps[from..], holder)
      .ok_or("MessageContextMenu channel_id offset not found")?;

   let calls = call_steps(&steps);
   let id_calls = calls.iter().filter_map(|&(at, callee)| {
      let named = matches!(regs[at][usize::from(value)], Val::Addr(_))
         && matches!(regs[at][usize::from(len)], Val::Imm(1..64));
      named.then_some(callee)
   });
   let with_id = most_common(id_calls, 3).ok_or("MenuItem::with_id not found")?;
   // `with_icon` keeps the icon as a `u16` first thing, from build 101557
   // after picking the item variant's slot for it, 17 steps in on macOS
   // x86-64 behind its frame pointer.
   let icon_calls = calls.iter().filter_map(|&(at, callee)| {
      matches!(regs[at][usize::from(value)], Val::Imm(_)).then_some(callee)
   });
   let mut icon_targets = icon_calls.collect::<Vec<_>>();
   icon_targets.retain(|&callee| ix.func(callee).is_ok_and(|f| stores_value(ix, &f, value, 2)));
   let with_icon = most_common(icon_targets, 2).ok_or("MenuItem::with_icon not found")?;
   let after_icon = calls
      .windows(2)
      .filter_map(|pair| (pair[0].1 == with_icon).then_some(pair[1].1));
   let pushed = most_common(after_icon, 3).ok_or("Vec<MenuItem>::push not found")?;
   let vec_push = VecPush::decode(ix, pushed)?;
   let size = vec_push.size();

   let with_color = with_color(ix, [with_icon, with_id, pushed], value);

   let decoded = action_cores(ix, calls.iter().map(|&(_, callee)| callee).collect());
   // A constructor of another shape may decode too, so most must agree.
   let key = |found: &ActionCore| {
      (
         found.props_new,
         found.layout.props,
         found.layout.props_size,
         found.layout.action_tag,
         found.layout.on_click,
      )
   };
   let mut votes = HashMap::<_, usize>::new();
   for found in &decoded {
      *votes.entry(key(found)).or_default() += 1;
   }
   let winner = votes
      .iter()
      .max_by_key(|&(_, &count)| count)
      .filter(|&(_, &count)| count >= 2 && 2 * count > decoded.len())
      .map(|(&winner, _)| winner)
      .ok_or_else(|| {
         format!(
            "{} MenuItem::new cores decode, no majority agrees",
            decoded.len()
         )
      })?;
   let &ActionCore {
      props_new,
      layout: core,
   } = decoded
      .iter()
      .find(|found| key(found) == winner)
      .ok_or("no MenuItem::new core won")?;
   let layout = MenuLayout { size, ..core };
   let overflows = layout
      .props
      .checked_add(layout.props_size)
      .is_none_or(|end| end > layout.size);
   if overflows || layout.size > layout::SCRATCH_CAP {
      return Err(format!("MenuItem layout doesn't fit: {layout:x?}"));
   }
   Abi::plain(&[Ptr, Ptr, Scalar, Scalar]).check(ix, "MenuItem props", props_new)?;
   Abi::plain(&[Ptr, Ptr, Ptr, Scalar]).check(ix, "MenuItem::with_id", with_id)?;
   Abi::plain(&[Ptr, Ptr, Scalar]).check(ix, "MenuItem::with_icon", with_icon)?;
   if let Some(func) = with_color {
      Abi::plain(&[Ptr, Ptr, Scalar]).check(ix, "MenuItem::with_color", func)?;
   }
   Ok(MessageMenu {
      build_fn: build.start,
      message: usize::try_from(message).map_err(|err| err.to_string())?,
      message_id_offset: usize::try_from(channel_id_offset + 8).map_err(|err| err.to_string())?,
      channel_id_offset: usize::try_from(channel_id_offset).map_err(|err| err.to_string())?,
      message_channel_offset: usize::try_from(message_channel_offset)
         .map_err(|err| err.to_string())?,
      props_new,
      with_id,
      with_icon,
      with_color,
      vec_push,
      separator_tag: match vec_push {
         VecPush::Function { push, .. } => separator_tag(ix, &ix.func(push)?, &layout),
         VecPush::Inline { grow, .. } => {
            inlined_separator_tag(&ix.func(grow)?.flat_callers(), ix, &layout)
         },
      },
      layout,
   })
}

/// [`separator_tag`] on builds that inline the push: the only word stored into
/// an item on the stack before it is copied into the `Vec` that just grew.
#[cfg(desktop_locators)]
fn inlined_separator_tag(
   builders: &crate::index::Funcs<'_>,
   ix: &Index<'_>,
   layout: &MenuLayout,
) -> Option<u64> {
   let mut tags = builders
      .iter()
      .flat_map(|builder| {
         let steps = builder.flat_steps();
         copied_tags(ix, &steps, &regs_of(ix, &steps), layout)
      })
      .collect::<Vec<_>>();
   tags.sort_unstable();
   agreed(&tags)
}

/// The tag nearly all of `tags`, sorted, are. An item whose other fields were
/// written long before its copy reads as a tag alone too.
#[cfg(desktop_locators)]
fn agreed(tags: &[u64]) -> Option<u64> {
   const ENOUGH: usize = 8;
   let most = tags.chunk_by(|a, b| a == b).max_by_key(|same| same.len())?;
   (most.len() >= ENOUGH && (tags.len() - most.len()) * 20 <= most.len()).then(|| most[0])
}

/// The tag of each item of `steps` that is a tag alone when it is copied.
#[cfg(desktop_locators)]
fn copied_tags(ix: &Index<'_>, steps: &[Step], regs: &[Regs], layout: &MenuLayout) -> Vec<u64> {
   const BEFORE: usize = 16;
   let (Some(from), Some(len)) = (ix.isa.arg(1), ix.isa.arg(2)) else {
      return Vec::new();
   };
   let size = isize::try_from(layout.size).unwrap_or(isize::MAX);
   // ELF builds call the copy through the import table.
   let calls = |step: &Step| {
      matches!(step.op, Op::Call(_)) || matches!(
            step.native,
            crate::index::Native::X86(iced_x86::Mnemonic::Call)
         )
   };
   let copied = |at: usize| match regs[at][usize::from(from)] {
      Val::Stack(slot)
         if calls(&steps[at])
            && regs[at][usize::from(len)] == Val::Imm(layout.size as u64) =>
      {
         Some(slot)
      },
      _ => None,
   };
   (0..steps.len())
      .filter_map(|at| Some((at, copied(at)?)))
      .filter_map(|(at, slot)| {
         let mut stores = (at.saturating_sub(BEFORE)..at).filter_map(|index| {
            let (base, offset, value) = match steps[index].op {
               Op::Store { value, base, offset, size: 8 } => (base, offset, Some(value)),
               Op::Store { base, offset, .. }
               | Op::StorePair { base, offset, .. }
               | Op::VecStore { base, offset, .. } => (base, offset, None),
               _ => return None,
            };
            let Val::Stack(held) = regs[index][usize::from(base)] else {
               return None;
            };
            let field = held + offset - slot;
            (0..size).contains(&field).then_some((index, field, value))
         });
         let (index, 0, Some(value)) = stores.next()? else {
            return None;
         };
         if stores.next().is_some() {
            return None;
         }
         constant(ix, &regs[index], value).filter(|&tag| tag < 0x10 && tag != layout.action_tag)
      })
      .collect()
}

/// Each `MenuItem::Action` constructor core that `callees`, or what they call
/// within three calls, decode to.
#[cfg(desktop_locators)]
fn action_cores(ix: &Index<'_>, callees: Vec<usize>) -> Vec<ActionCore> {
   const SMALL: usize = 0x400;
   const DEPTH: usize = 3;
   let mut decoded = Vec::new();
   let mut seen = HashSet::new();
   let mut frontier = callees;
   for _ in 0..DEPTH {
      let mut next = Vec::new();
      for callee in frontier {
         let Some(func) = ix
            .func(callee)
            .ok()
            .filter(|func| func.size() <= SMALL && seen.insert(func.start))
         else {
            continue;
         };
         match action_core(ix, &func) {
            Some(core) => decoded.push(core),
            None => next.extend(func.calls()),
         }
      }
      frontier = next;
   }
   decoded
}

#[cfg(desktop_locators)]
fn stores_value(ix: &Index<'_>, func: &Func<'_>, value: Reg, bytes: u8) -> bool {
   func.flat_steps().iter().take(24).any(|step| {
      matches!(step.op, Op::Store {
         value: Value::Reg(stored), size, ..
      } if stored == value && size == bytes)
         || stores_indexed(ix, step, value, bytes)
   })
}

/// The danger setter takes 2 within two calls of the icon setter. Since
/// 101652 the message actions are no longer a direct callee of the menu
/// builder, so look at the callers of the item type's icon setter itself.
#[cfg(desktop_locators)]
fn with_color(
   ix: &Index<'_>,
   [with_icon, with_id, vec_push]: [usize; 3],
   value: Reg,
) -> Option<usize> {
   const SETTER: usize = 0x80;
   const AFTER: usize = 2;
   let mut setters = Vec::new();
   for caller in ix.func(with_icon).ok()?.flat_callers() {
      let steps = caller.flat_steps();
      let calls = call_steps(&steps);
      let regs = regs_of(ix, &steps);
      for (index, &(_, callee)) in calls.iter().enumerate() {
         if callee != with_icon {
            continue;
         }
         for &(at, setter) in calls.iter().skip(index + 1).take(AFTER) {
            if [with_icon, with_id, vec_push].contains(&setter) {
               break;
            }
            if regs[at][usize::from(value)] == Val::Imm(u64::from(ITEM_DANGER))
               && ix
                  .func(setter)
                  .is_ok_and(|f| f.size() <= SETTER && stores_value(ix, &f, value, 1))
            {
               setters.push(setter);
            }
         }
      }
   }
   only(setters, "the menu item color setter").ok()
}

/// Each call in `steps` with its step index.
#[cfg(desktop_locators)]
fn call_steps(steps: &[Step]) -> Vec<(usize, usize)> {
   steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         match step.op {
            Op::Call(callee) => Some((at, callee)),
            _ => None,
         }
      })
      .collect()
}

/// `&message.channel_id`'s offset in the message the builder cloned, which
/// `after` starts out holding in the return register: from the first call
/// passed the clone that, within a call or two, takes the field's address
/// into its second argument right at its head and calls with it, as the
/// permission check's channel lookup does.
#[cfg(desktop_locators)]
fn message_channel_offset(ix: &Index<'_>, after: &[Step], holder: Reg) -> Option<isize> {
   let mut passed = Vec::new();
   flow::follow(ix.isa, after, holder, |step, holds| {
      if let Op::Call(callee) = step.op {
         passed.extend(holding_args(ix, holds).into_iter().map(|arg| (callee, arg)));
      }
   });
   passed
      .into_iter()
      .find_map(|(callee, arg)| channel_lookup(ix, callee, arg, 2))
}

/// Where the builder copies the message it cloned into the stack slot its
/// call at `steps[cloned]` was handed: `(step, register)` with the register
/// holding the copy's address from that step on, the first argument of the
/// next call reading the slot, moved there from a callee-saved register.
#[cfg(desktop_locators)]
fn moved_clone(
   ix: &Index<'_>,
   steps: &[Step],
   regs: &[Regs],
   cloned: usize,
) -> Option<(usize, Reg)> {
   const MOVE: usize = 4;
   let (first, second) = (ix.isa.arg(0)?, ix.isa.arg(1)?);
   let Val::Stack(slot) = regs[cloned][usize::from(ix.isa.sret())] else {
      return None;
   };
   let copy = (cloned + 1..steps.len())
      .find(|&at| flow::calls(&steps[at]) && regs[at][usize::from(second)] == Val::Stack(slot))?;
   (copy.saturating_sub(MOVE)..copy).rev().find_map(|at| {
      match steps[at].op {
         Op::Move { dst, src } if dst == first && ix.isa.caller_saved() & 1 << src == 0 => {
            Some((at, src))
         },
         _ => None,
      }
   })
}

/// The argument registers `holds` says carry the value.
#[cfg(desktop_locators)]
fn holding_args(ix: &Index<'_>, holds: &dyn Fn(Reg) -> bool) -> Vec<Reg> {
   (0..4)
      .filter_map(|index| ix.isa.arg(index))
      .filter(|&arg| holds(arg))
      .collect()
}

/// The field offset `func`'s head takes from the message in `entry` into its
/// second argument, looking `depth - 1` calls deeper through the calls it
/// passes the message on to.
#[cfg(desktop_locators)]
fn channel_lookup(ix: &Index<'_>, func: usize, entry: Reg, depth: usize) -> Option<isize> {
   const CHECK: usize = 32;
   let second = ix.isa.arg(1)?;
   let mut head = ix.func(func).ok()?.flat_steps();
   head.truncate(CHECK);
   // The address goes straight into the lookup, not into a compare.
   let passed_on = |at: usize| {
      head[at + 1..]
         .iter()
         .take(3)
         .take_while(|step| step.writes & 1 << second == 0 || flow::calls(step))
         .any(flow::calls)
   };
   let moved_on = |at: usize, reg: Reg| {
      (at + 1..head.len().min(at + 4)).find(|&next| {
         head[next].op
            == Op::Move {
               dst: second,
               src: reg,
            }
      })
   };
   let mut found = None;
   let mut deeper = Vec::new();
   let mut index = 0;
   flow::follow(ix.isa, &head, entry, |step, holds| {
      let at = index;
      index += 1;
      match step.op {
         // From build 101557 one branch forms the address in another register
         // and moves it into the second argument.
         Op::Offset { reg, base, offset }
            if found.is_none()
               && base != ix.isa.sp()
               && holds(base)
               && (0x100..=0x300).contains(&offset)
               && (reg == second && passed_on(at)
                  || moved_on(at, reg).is_some_and(passed_on)) =>
         {
            found = Some(offset);
         },
         Op::Call(callee) => {
            deeper.extend(holding_args(ix, holds).into_iter().map(|arg| (callee, arg)));
         },
         _ => {},
      }
   });
   found.or_else(|| {
      (depth > 1)
         .then(|| {
            deeper
               .into_iter()
               .find_map(|(callee, arg)| channel_lookup(ix, callee, arg, depth - 1))
         })
         .flatten()
   })
}

/// A menu Discord builds for one thing, a person, a channel or a server,
/// and the step that turns its items into the menu it draws.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct TargetMenu {
   /// Takes the thing's id in the first argument after the return slot, by
   /// value.
   pub build: usize,
   /// `fn(out, &Vec<MenuItem>)`. Unlike the message menu, which hands its
   /// `Vec<MenuItem>` back to its caller, these convert it themselves, so a
   /// row has to be in the vec before the step runs. Windows compiles one
   /// step for all three menus and Linux one per menu, so the addresses
   /// repeat with the build.
   pub rows:  usize,
   /// Which argument after the return slot holds the id.
   pub id_arg: usize,
   /// `None` when the menu is built from the message menu's `MenuItem`s.
   pub items: Option<ItemMenu>,
   /// Set when `build` leaves naming the rows to a function it calls.
   pub model: Option<ModelMenu>,
}

/// The two halves the person menu is built in since 101966: one function
/// lists the rows and the builder turns the list into items, a submenu's
/// before the menu's own.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ModelMenu {
   /// Lists the rows, taking the arguments of the builder.
   pub list:    usize,
   /// The function turning one row into an item, which runs the rows step on
   /// a submenu's items.
   pub submenu: Option<(usize, usize)>,
}

#[cfg(desktop_locators)]
impl TargetMenu {
   /// The function holding the row ids and the names of the menu's places.
   #[must_use]
   pub fn named(&self) -> usize {
      self.model.map_or(self.build, |model| model.list)
   }
}

/// The items 101056 rebuilt the server menu on. Each one carries a string id,
/// and the menu asks `select` for a row's click handler by that id.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ItemMenu {
   pub size:   usize,
   pub push:   VecPush,
   /// `fn(out, id: *const u8, len, label: &Text) -> out`.
   pub new:    usize,
   /// `fn(out: &mut Text, *const u8, len)`, the string type ids and labels
   /// are kept as.
   pub text:   usize,
   /// `fn(out, handler, id: &Text) -> out`, writing `action_tag` then an
   /// `Rc<dyn Fn>` to the click handler.
   pub select: usize,
   pub action_tag: u64,
   pub style:      ItemStyle,
}

/// What an [`ItemMenu`] row carries past its label, each `None` on a build
/// where it does not decode, which leaves that off the plugin rows.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct ItemStyle {
   /// The first word of a separator.
   pub separator: Option<u64>,
   /// The `u16` Mana icon id.
   pub icon:      Option<usize>,
   /// The color byte, [`ITEM_DANGER`] for red.
   pub color:     Option<usize>,
   pub submenu:   Option<ItemSubmenu>,
   /// The bool that draws a checkbox, right before the one that ticks it.
   pub check:     Option<usize>,
}

/// How an [`ItemMenu`] row opens a submenu.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ItemSubmenu {
   /// The bool that draws the arrow and opens it.
   pub flag:  usize,
   /// `fn(out, handler, &id) -> Vec<Item>`, the `call` of the `Rc<dyn Fn>`
   /// Discord asks for an open submenu's rows.
   pub build: usize,
}

/// The [`ItemStyle::color`] Discord's own Leave Server row has.
#[cfg(desktop_locators)]
pub const ITEM_DANGER: u8 = 2;

/// The folder menu, which builds the server menu's items.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct FolderMenu {
   /// Hands its `Vec` of items back to its caller, as the message menu does,
   /// so a row can be pushed once it has run.
   pub build:  usize,
   /// Which argument after the return slot holds the folder's id.
   pub id_arg: usize,
   /// The server menu's, with this menu's own click handler.
   pub items:  ItemMenu,
}

/// The person, channel, server and folder menus. Each is hooked on its own,
/// since 101056 rebuilt the server menu on items of another type.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TargetMenus {
   pub user:     Found<TargetMenu>,
   pub channel:  Found<TargetMenu>,
   pub group_dm: Found<TargetMenu>,
   pub guild:    Found<TargetMenu>,
   /// `None` on a build from before the folder menu was rebuilt on the
   /// server menu's items, where it gets no rows.
   pub folder:   Found<Option<FolderMenu>>,
}

/// The menu under a server's name, over the channel list. Discord keeps its
/// rows as a list of kinds, and turns each into an item of the server menu's
/// type right before it draws them.
#[cfg(x86_desktop)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ServerDropdown {
   /// `fn(out: &mut Vec<Item>, cx, guild: u64, kinds: *const Kind, len) ->
   /// out`.
   pub items:   usize,
   /// `fn(&self, id: &Text, cx)`, the `call` of the `Rc<dyn Fn>` every
   /// click goes to.
   pub click:   usize,
   /// `fn(out: &mut Vec<Item>, &self, id: &Text) -> out`, the `call` of the
   /// `Rc<dyn Fn>` an open submenu asks for its rows, `None` on a build where
   /// it does not decode.
   pub submenu: Option<usize>,
}

/// Finds [`ServerDropdown`], whose items `new` makes, as [`ItemMenu::new`]
/// does the right-click menu's.
///
/// ```text
/// render -> items -> collect -> extend -> one item: kind's id, new
/// ```
#[cfg(x86_desktop)]
pub fn server_dropdown(ix: &Index<'_>, new: usize) -> Found<ServerDropdown> {
   /// The calls between `items` and the function that makes one item.
   const DEEP: usize = 3;
   let ids = ix
      .literal(b"invite-to-linked-game-organization")
      .filter(|func| {
         func
            .callers()
            .iter()
            .any(|caller| caller.calls().contains(&new))
      })
      .one("the server dropdown's row ids")?;
   let item = ids
      .callers()
      .filter(|func| func.calls().contains(&new))
      .one("the server dropdown's item maker")?
      .start;
   let makes_items = |start: usize| {
      let mut level = vec![start];
      for _ in 0..DEEP {
         level = level
            .into_iter()
            .filter_map(|start| ix.func(start).ok())
            .flat_map(|func| func.calls())
            .collect();
         if level.contains(&item) {
            return true;
         }
      }
      false
   };
   let mut items = ix
      .source("channel-list-view/src/server_menu.rs")
      .iter()
      .flat_map(Func::calls)
      .filter(|&callee| makes_items(callee))
      .collect::<Vec<_>>();
   items.sort_unstable();
   items.dedup();
   let items = only(items, "the server dropdown's items")?;
   crate::locate::hookable(ix, items)?;
   Abi::sret(&[Ptr, Scalar, Ptr, Scalar]).check(ix, "server dropdown items", items)?;
   let click = ix
      .literal(b"server menu row has no workspace")
      .one("the server dropdown's click handler")?
      .start;
   crate::locate::hookable(ix, click)?;
   Abi::plain(&[Ptr, Ptr, Ptr]).check(ix, "server dropdown click", click)?;
   Ok(ServerDropdown {
      items,
      click,
      submenu: dropdown_submenu(ix, items).ok(),
   })
}

/// The builder of an open submenu's rows under a server's name, whose vtable is
/// loaded where the one of the menu's own rows is: of the handlers there, the
/// one that reads a row id.
#[cfg(x86_desktop)]
fn dropdown_submenu(ix: &Index<'_>, items: usize) -> Found<usize> {
   let makes_rows = ix
      .source("channel-list-view/src/server_menu.rs")
      .filter(|func| func.calls().contains(&items));
   let builders = makes_rows.iter().map(|func| func.start).collect::<Vec<_>>();
   let sites = ix
      .all_loads()
      .filter(|&(_, table)| {
         ix.image
            .read_usize(table + 5 * 8)
            .is_some_and(|call| builders.contains(&call))
      })
      .map(|(site, _)| site)
      .collect::<Vec<_>>();
   let mut found = ix
      .funcs(sites)
      .iter()
      .flat_map(|func| fn_vtable_calls(ix, func))
      .filter(|handler| {
         reads_row_id(ix, handler, "server dropdown submenu") && !handler.calls().contains(&items)
      })
      .map(|handler| handler.start)
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   let submenu = only(found, "the server dropdown's submenu builder")?;
   crate::locate::hookable(ix, submenu)?;
   Ok(submenu)
}

/// The one builder that loads every one of `ids`, the ids Discord gives its
/// own rows through `with_id`. Those are the client's own analytics names, so
/// they outlive a menu being renamed.
#[cfg(desktop_locators)]
fn builder_of(ix: &Index<'_>, what: &str, ids: &[&[u8]]) -> Found<usize> {
   // 101321 on arm64 returns some ids from leaf functions that only load
   // the string and its hash, so their callers count as loading it.
   const THUNK: usize = 0x20;
   let loaders = |needle: &[u8]| {
      let mut found = ix
         .text(needle)
         .into_iter()
         .flat_map(|hit| ix.loads_of(hit..hit + 1))
         .filter_map(|(site, _)| ix.function(site))
         .flat_map(|func| {
            if func.end - func.start <= THUNK && func.calls().is_empty() {
               func.callers().iter().map(|caller| caller.start).collect()
            } else {
               vec![func.start]
            }
         })
         .collect::<Vec<_>>();
      found.sort_unstable();
      found.dedup();
      found
   };
   let (first, rest) = ids.split_first().ok_or("no ids to look for")?;
   let mut found = loaders(first);
   for needle in rest {
      let also = loaders(needle);
      found.retain(|start| also.contains(start));
   }
   if found.is_empty() {
      found = builder_through_helpers(ix, &ids.iter().map(|id| loaders(id)).collect::<Vec<_>>());
   }
   one(&format!("the {what} menu builder"), &found)
}

/// 100825 builds part of the channel menu's rows in a helper the builder
/// calls, so the builder is a function that loads each id itself or through
/// one of its direct callees. `loaders` holds each id's loaders.
#[cfg(desktop_locators)]
fn builder_through_helpers(ix: &Index<'_>, loaders: &[Vec<usize>]) -> Vec<usize> {
   let mut candidates = loaders
      .iter()
      .flatten()
      .filter_map(|&start| ix.func(start).ok())
      .flat_map(|func| {
         let callers = func
            .callers()
            .iter()
            .map(|caller| caller.start)
            .collect::<Vec<_>>();
         std::iter::once(func.start).chain(callers)
      })
      .collect::<Vec<_>>();
   candidates.sort_unstable();
   candidates.dedup();
   candidates.retain(|&start| {
      let Ok(func) = ix.func(start) else {
         return false;
      };
      let mut reach = func.calls();
      reach.push(start);
      loaders
         .iter()
         .all(|id| id.iter().any(|loader| reach.contains(loader)))
   });
   // The favorites menu embeds the channel menu, so it reaches every id too:
   // the builder is the candidate no other candidate is built around.
   let outer = candidates
      .iter()
      .copied()
      .filter(|&start| {
         ix.func(start).is_ok_and(|func| {
            func
               .calls()
               .iter()
               .any(|callee| *callee != start && candidates.contains(callee))
         })
      })
      .collect::<Vec<_>>();
   candidates.retain(|start| !outer.contains(start));
   candidates
}

/// Steps looked at before a builder starts on its items.
#[cfg(desktop_locators)]
const MENU_HEAD: usize = 64;

/// Names only the person menu's rows are listed under.
#[cfg(desktop_locators)]
const USER_MENU_IDS: &[&[u8]] = &[b"GuildUserContextMenu", b"DMUserContextMenu"];

/// A menu built for one id, which comes in by value: nothing loads from that
/// argument, which is what tells a snowflake from a pointer.
#[cfg(desktop_locators)]
fn target_menu(ix: &Index<'_>, what: &str, ids: &[&[u8]]) -> Found<usize> {
   let id = ix.isa.slot_arg(0).ok_or("ISA has no first argument register")?;
   let build = builder_of(ix, what, ids)?;
   crate::locate::hookable(ix, build)?;
   let func = ix.func(build)?;
   if crate::locate::stack_arity(ix, &func).is_some_and(|args| args > 8) {
      return Err(format!("the {what} menu takes more than eight arguments"));
   }
   let steps = func.flat_steps();
   let head = &steps[..steps.len().min(MENU_HEAD)];
   let mut by_value = true;
   flow::follow(ix.isa, head, id, |step, holds| {
      match step.op {
         Op::Load { base, .. } | Op::LoadPair { base, .. } if holds(base) => by_value = false,
         _ => {},
      }
   });
   if by_value {
      Ok(build)
   } else {
      Err(format!("the {what} menu takes a pointer, not an id"))
   }
}

/// The step `build` ends on, reading the `Vec<MenuItem>` it filled: its
/// length at `+0x10`, over the pointer and capacity, and walking items
/// `item_size` apart. The `Vec`'s push reads the length too, and Windows on
/// arm64 calls it from the builders directly, but only the push stores it.
///
/// Windows compiles one step for all three menus. Linux compiles one per menu
/// and reaches two of them through a thunk, so a builder calling no step
/// itself is looked one call deeper, and no deeper than that, where a step
/// stops belonging to this menu alone.
#[cfg(desktop_locators)]
fn menu_rows(ix: &Index<'_>, build: usize, item_size: usize) -> Found<usize> {
   let vec = ix.isa.slot_arg(0).ok_or("ISA has no first argument register")?;
   let walks = |callee: usize| {
      crate::locate::hookable(ix, callee).is_ok()
         && ix.func(callee).is_ok_and(|func| {
            if crate::locate::stack_arity(ix, &func).is_some_and(|args| args > 8) {
               return false;
            }
            let head = func.head(MENU_HEAD);
            let reads_len = head.iter().any(|step| {
               matches!(
                  step.op,
                  Op::Load {
                     base,
                     offset: 0x10,
                     size: 8,
                     ..
                  } if base == vec
               )
            });
            // The stride reaches the decoder as the `lea` onto the next item, or
            // as the size an allocation is asked for, never as the `imul`.
            let strides = head.iter().any(|step| {
               match step.op {
                  Op::Offset { offset, .. } => {
                     usize::try_from(offset).is_ok_and(|at| at == item_size)
                  },
                  Op::Imm { value, .. } => {
                     usize::try_from(value).is_ok_and(|size| size == item_size)
                  },
                  _ => false,
               }
            });
            let mut grows = false;
            flow::follow(ix.isa, &head, vec, |step, holds| {
               if matches!(step.op, Op::Store { base, offset: 0x10, size: 8, .. } if holds(base)) {
                  grows = true;
               }
            });
            reads_len && strides && !grows
         })
   };
   let mut calls = ix.func(build)?.calls();
   calls.sort_unstable();
   calls.dedup();
   let direct = calls
      .iter()
      .copied()
      .filter(|&callee| walks(callee))
      .collect::<Vec<usize>>();
   if !direct.is_empty() {
      return only(direct, "the menu rows step");
   }
   let mut behind = Vec::new();
   for callee in calls {
      let Ok(func) = ix.func(callee) else {
         continue;
      };
      behind.extend(func.calls().into_iter().filter(|&step| walks(step)));
   }
   only(behind, "the menu rows step")
}

/// The function `build` calls that runs the rows step `rows` on a submenu's
/// items, while it makes the menu's own.
#[cfg(desktop_locators)]
fn submenu_items(
   ix: &Index<'_>,
   what: &str,
   build: &Func<'_>,
   rows: usize,
) -> Found<Option<(usize, usize)>> {
   let runs_rows = |start: usize| ix.func(start).is_ok_and(|func| func.calls().contains(&rows));
   let mut submenus = build
      .calls()
      .into_iter()
      .filter(|&callee| callee != rows)
      .filter_map(|callee| ix.func(callee).ok())
      .flat_map(|func| func.calls())
      .filter(|&callee| callee != build.start && callee != rows && runs_rows(callee))
      .collect::<Vec<_>>();
   submenus.sort_unstable();
   submenus.dedup();
   match submenus[..] {
      [] => Ok(None),
      [one] => {
         let func = ix.func(one)?;
         Ok(Some((func.start, func.end)))
      },
      _ => {
         Err(format!(
            "the {what} menu builds submenus in {} places",
            submenus.len()
         ))
      },
   }
}

/// From 2.0.101989 on the user menu's named builder returns a list of row
/// kinds. Its caller passes the same user id through and both its short
/// and full menus end in the same conversion from `Vec<MenuItem>`.
#[cfg(desktop_locators)]
fn wrapped_user_menu(ix: &Index<'_>, kinds: usize, item_size: usize) -> Found<TargetMenu> {
   const OUT: isize = 0;
   const ID: isize = 1;
   let parent = ix.func(kinds)?.callers().one("the user menu wrapper")?;
   crate::locate::hookable(ix, parent.start)?;
   crate::locate::passes_on(ix, &parent, 8)?;
   Abi::sret(&[Scalar]).check(ix, "user menu wrapper", parent.start)?;
   let id = ix.isa.slot_arg(0).ok_or("no user id argument")?;
   let out = ix.isa.sret();
   let mut steps = parent.flat_steps();
   steps.retain(crate::locate::commands::reached());
   let steps = seeded_steps(ix, steps, &[(out, OUT), (id, ID)]);
   let regs = regs_of(ix, &steps);
   let calls = call_steps(&steps);
   // macOS x86-64 2.0.102170 reloads both from the frame, many branches on.
   let spills = seeded_spills(ix, &steps, &regs);
   let held = |value: Val| {
      match value {
         Val::Spilled { slot, bias } => spills.get(&slot).map(|&arg| arg + bias),
         _ => arg_offset(value),
      }
   };
   let given = |reg: Reg, arg: isize| {
      calls
         .iter()
         .copied()
         .filter(|&(at, _)| held(regs[at][usize::from(reg)]) == Some(arg))
         .collect::<Vec<_>>()
   };
   let forwarded = given(id, ID)
      .into_iter()
      .filter(|&(_, target)| target == kinds)
      .collect();
   let (call, _) = only(forwarded, "the forwarded user menu id")?;
   let [(first, rows), (second, other)] = given(out, OUT)[..] else {
      return Err("expected two user menu return paths".to_owned());
   };
   // The full menu runs on from the kinds to its conversion. The short one,
   // laid out before it or after, is a path of its own.
   let run = |at: usize| {
      let end = steps[at..]
         .iter()
         .position(|step| matches!(step.op, Op::Jump(_) | Op::Ret));
      at..end.map_or(steps.len(), |end| at + end)
   };
   let full = run(call);
   if rows != other
      || !(full.contains(&first) || full.contains(&second))
      || run(first).contains(&second)
   {
      return Err("user menu return paths disagree".to_owned());
   }
   let func = ix.func(rows)?;
   crate::locate::hookable(ix, rows)?;
   crate::locate::passes_on(ix, &func, 8)?;
   Abi::sret(&[Ptr]).check(ix, "user menu rows", rows)?;
   if !consumes_menu_items(ix, &func.head(MENU_HEAD), item_size) {
      return Err("user menu does not consume the message menu's item type".to_owned());
   }
   let submenu = submenu_items(ix, "user", &parent, rows)?;
   Ok(TargetMenu {
      build: parent.start,
      rows,
      id_arg: 0,
      items: None,
      model: Some(ModelMenu {
         list: kinds,
         submenu,
      }),
   })
}

/// The new rows step spills the vector argument, then reads its capacity,
/// pointer and `len * size_of::<MenuItem>()` when building an owned iterator.
#[cfg(desktop_locators)]
fn consumes_menu_items(ix: &Index<'_>, steps: &[Step], item_size: usize) -> bool {
   let Some(vec) = ix.isa.slot_arg(0) else {
      return false;
   };
   if ix.isa == crate::index::Isa::Aarch64 {
      return ends_menu_items(ix, steps, vec, item_size);
   }
   let mut cap = false;
   let mut ptr = false;
   let mut stride = false;
   let mut stores = false;
   flow::follow(ix.isa, steps, vec, |step, holds| {
      if let Op::Load {
         base,
         offset,
         size: 8,
         ..
      } = step.op
         && holds(base)
      {
         cap |= offset == 0;
         ptr |= offset == 8;
      }
      stores |= super::selectable::accesses(ix, step)
         .iter()
         .any(|a| a.write && holds(a.base));
      if matches!(
         step.native,
         crate::index::Native::X86(iced_x86::Mnemonic::Imul)
      ) && let Some(insn) = crate::locate::rows::decode(ix, step)
         && insn.op_count() == 3
         && insn.op1_kind() == iced_x86::OpKind::Memory
         && let Some((base, 0x10, 8)) = crate::locate::memory_operand(&insn)
         && holds(base)
         && insn.try_immediate(2).ok() == Some(item_size as u64)
      {
         stride = true;
      }
   });
   cap && ptr && stride && !stores
}

/// [`consumes_menu_items`] on arm64, which loads the capacity and pointer in
/// one `ldp` and ends the iterator at `madd end, len, size, ptr`. Windows
/// keeps the vector's address in the frame across a call before that.
#[cfg(desktop_locators)]
fn ends_menu_items(ix: &Index<'_>, steps: &[Step], vec: Reg, item_size: usize) -> bool {
   use phoenix_hook::arm64::Insn;

   use crate::{
      index::Native,
      locate::ARG,
   };
   const MADD_MASK: u32 = 0xFFE0_8000;
   const MADD: u32 = 0x9B00_0000;
   let field = |offset| {
      Val::Spilled {
         slot: ARG + offset,
         bias: 0,
      }
   };
   let ends = [field(0x10), Val::Imm(item_size as u64), field(8)];
   let mut cap = false;
   let mut stride = false;
   let mut stores = false;
   let steps = parked_slots(ix, seeded_steps(ix, steps.to_vec(), &[(vec, 0)]));
   flow::walk(ix.isa, &steps, |_, step, regs| {
      let in_vec = |base: Reg| arg_offset(regs[usize::from(base)]).is_some();
      match step.op {
         Op::Load {
            base,
            offset: 0,
            size: 8,
            ..
         }
         | Op::LoadPair {
            base,
            offset: 0,
            size: 8,
            ..
         } => cap |= in_vec(base),
         Op::Store { base, .. }
         | Op::StorePair { base, .. }
         | Op::VecStore { base, .. }
         | Op::VecStorePair { base, .. }
         | Op::Atomic { base, .. } => stores |= in_vec(base),
         _ => {},
      }
      if let Native::Arm64(Insn::Other(word)) = step.native
         && word & MADD_MASK == MADD
      {
         stride |= [5, 16, 10].map(|shift| regs[(word >> shift & 31) as usize]) == ends;
      }
   });
   cap && stride && !stores
}

#[cfg(desktop_locators)]
#[test]
fn user_rows_require_the_menu_vector_and_its_item_stride() {
   use phoenix_hook::image::Format;

   use crate::index::{
      Isa,
      op,
      test_image::{
         BASE,
         image,
      },
   };

   let matches = |cap, ptr, len, stride, change: &[u8]| {
      let isa = Isa::X86_64 { win64: true };
      let mut code = vec![
         0x48, 0x89, 0x55, 0, // spill the vector
         0x31, 0xD2, 0x48, 0x8B, 0x55, 0, // clear and reload it
         0x48, 0x8B, 0x42, cap, // capacity
         0x4C, 0x69, 0x42, len, 0x20, 2, 0, 0, // length times 0x220
         0x4C, 0x8B, 0x4A, ptr, // pointer
      ];
      code.extend_from_slice(change);
      let end = BASE + code.len();
      let image = image(Format::Pe, code);
      let ix = Index::new(&image, isa);
      consumes_menu_items(&ix, &op::decode(&image, isa, BASE, end), stride)
   };
   assert!(matches(0, 8, 16, 0x220, &[]));
   assert!(!matches(8, 8, 16, 0x220, &[]));
   assert!(!matches(0, 0, 16, 0x220, &[]));
   assert!(!matches(0, 8, 8, 0x220, &[]));
   assert!(!matches(0, 8, 16, 0x228, &[]));
   assert!(!matches(0, 8, 16, 0x220, &[0x48, 0x89, 0x42, 0x10]));
   assert!(!matches(0, 8, 16, 0x220, &[0x48, 0x83, 0x42, 0x10, 1]));

   let matches = |change: &[(usize, u32)]| {
      let mut code = [
         0xAA00_03F4, // mov x20, x0
         0xD503_201F, // nop
         0xA940_2688, // ldp x8, x9, [x20]
         0xF940_0A8A, // ldr x10, [x20, #0x10]
         0x5280_440B, // mov w11, #0x220
         0x9B0B_254A, // madd x10, x10, x11, x9
         0xA903_A7E9, // stp x9, x9, [sp, #0x38]
      ];
      for &(at, word) in change {
         code[at] = word;
      }
      crate::index::test_image::arm64(&code, |ix| {
         let end = BASE + size_of_val(&code);
         consumes_menu_items(ix, &op::decode(ix.image, ix.isa, BASE, end), 0x220)
      })
   };
   assert!(matches(&[]));
   assert!(matches(&[(0, 0xF900_07E0), (1, 0xF940_07F4)])); // str x0, [sp, #8]; ldr x20, [sp, #8]
   assert!(!matches(&[(3, 0xF940_068A)])); // ldr x10, [x20, #8]
   assert!(!matches(&[(4, 0x5280_430B)])); // mov w11, #0x218
   assert!(!matches(&[(5, 0x9B0B_214A)])); // madd x10, x10, x11, x8
   assert!(!matches(&[(6, 0xF900_0A8A)])); // str x10, [x20, #0x10]
}

/// The menus on a person, a channel and a server.
///
/// One builder covers every place a person is right clicked (the member list,
/// a message's author, a voice channel, a DM) and names itself per place, so
/// the row ids are what it is found by. The server's rows are all shared with
/// a second menu drawing the same set elsewhere, which `MOVE_TO_MENU` is what
/// tells apart. `item_size` is the `MenuItem` stride from the message menu's
/// layout, which tells each menu's rows step from the other slice walks its
/// builder calls.
#[cfg(desktop_locators)]
pub fn target_menus(ix: &Index<'_>, item_size: usize) -> Found<TargetMenus> {
   if linux_arm64(ix) {
      return Err("target context menus are not on Linux arm64 yet".to_owned());
   }
   let menu = |what: &str, ids: &[&[u8]]| {
      let build = target_menu(ix, what, ids)?;
      match menu_rows(ix, build, item_size) {
         Ok(rows) => {
            Ok(TargetMenu {
               build,
               rows,
               id_arg: 0,
               items: None,
               model: None,
            })
         },
         Err(err) => {
            item_menu(ix, build)
               .or_else(|other| {
                  if what == "user" {
                     wrapped_user_menu(ix, build, item_size)
                  } else {
                     Err(other)
                  }
               })
               .map_err(|other| format!("{what} menu: {err}; {other}"))
         },
      }
   };
   let guild = menu("server", &[
      b"GUILD_SERVER_LOCKDOWN_CONTEXT_MENU_LOCK",
      b"MOVE_TO_MENU",
      b"REPORT_SERVER_NO_NAME",
   ]);
   let menus = TargetMenus {
      user:     menu("user", USER_MENU_IDS),
      channel:  menu("channel", &[
         b"COLLAPSE_ALL_CATEGORIES",
         b"EDIT_CHANNEL",
         b"COPY_ID_CHANNEL",
      ]),
      group_dm: menu("group dm", &[
         b"EDIT_GDM",
         b"LEAVE_GROUP_DM",
         b"COPY_ID_CHANNEL",
      ]),
      folder: folder_menu(ix, &guild),
      guild,
   };
   match (&menus.user, &menus.channel, &menus.group_dm, &menus.guild) {
      (Err(user), Err(channel), Err(group_dm), Err(guild)) => {
         Err(format!("{user}; {channel}; {group_dm}; {guild}"))
      },
      _ => Ok(menus),
   }
}

/// The dropdown the account panel opens to set a status (Online, Idle, Do
/// Not Disturb, Invisible).
///
/// It is `fn(out, open, id, len, items: &Rc<Vec<MenuItem>>, cx)`, which the
/// panel calls with the id `account-status` right after it built the
/// statuses' items, so a row pushed into those items before the call shows
/// under Invisible.
///
/// The help text under Invisible is written some calls below the panel's
/// builder, so the search climbs from it to the first callers that open the
/// dropdown.
#[cfg(desktop_locators)]
pub fn status_menu(ix: &Index<'_>) -> Found<usize> {
   /// Steps from the id's load to the call it is passed to.
   const ID_TO_CALL: usize = 24;
   /// Calls from the panel down to the text of a status, at most: 4 on
   /// 2.0.101321, and 6 on 2.0.101652, which lists the statuses in helpers.
   const PANEL_TO_TEXT: usize = 8;
   let mut above = ix.literal(b"STATUS_INVISIBLE_HELP_NEW");
   if above.is_empty() {
      return Err("no function names the statuses".to_owned());
   }
   let ids = ix.text(b"account-status");
   let mut found = Vec::new();
   for _ in 0..PANEL_TO_TEXT {
      above = above.callers();
      for panel in above.iter() {
         let steps = panel.flat_steps();
         for (at, step) in steps.iter().enumerate() {
            let Op::Addr { target, .. } = step.op else {
               continue;
            };
            if !ids.contains(&target) {
               continue;
            }
            let call = steps[at + 1..]
               .iter()
               .take(ID_TO_CALL)
               .find_map(|step| match step.op {
                  Op::Call(target) => Some(panel.through_outlined(target).unwrap_or(target)),
                  _ => None,
               });
            found.extend(call);
         }
      }
      if !found.is_empty() {
         break;
      }
   }
   found.sort_unstable();
   found.dedup();
   let build = one("the status menu builder", &found)?;
   crate::locate::hookable(ix, build)?;
   Ok(build)
}

/// The menu of the message box's `+` button (Upload a File, Create Poll, ..).
///
/// It is built like [`status_menu`]'s dropdown, by a copy of that function
/// the chat pane calls with the id `channel-attach`. The pane loads the id
/// for the menu's element too, so only a call that takes it where the
/// builder does, and its length after it, counts.
#[cfg(desktop_locators)]
pub fn attach_menu(ix: &Index<'_>) -> Found<usize> {
   const ID: &[u8] = b"channel-attach";
   /// Discord opens four menus with this copy, counted on six builds from
   /// 2.0.101321 to 2.0.102204. The runtime leaves those with another id
   /// alone.
   const CALLERS: usize = 4;
   let (Some(id), Some(len)) = (ix.isa.slot_arg(1), ix.isa.slot_arg(2)) else {
      return Err("no registers for the + menu's id".to_owned());
   };
   let ids = ix.text(ID);
   let mut found = Vec::new();
   for pane in ix.literal(ID) {
      flow::walk(ix.isa, &pane.flat_steps(), |_, step, regs| {
         if let Op::Call(target) = step.op
            && matches!(regs[usize::from(id)], Val::Addr(at) if ids.contains(&at))
            && regs[usize::from(len)] == Val::Imm(ID.len() as u64)
         {
            found.push(pane.through_outlined(target).unwrap_or(target));
         }
      });
   }
   found.sort_unstable();
   found.dedup();
   let build = one("the + menu builder", &found)?;
   let callers = ix.func(build)?.callers().len();
   if callers != CALLERS {
      return Err(format!(
         "the + menu builder {build:#x} has {callers} callers, not {CALLERS}"
      ));
   }
   Abi::sret(&[Ptr, Ptr, Scalar, Ptr, Ptr]).check(ix, "the + menu builder", build)?;
   crate::locate::hookable(ix, build)?;
   Ok(build)
}

/// The folder menu, found by the ids of Discord's own rows like the others.
/// It builds its rows with the server menu's item constructor and returns
/// them to its caller.
#[cfg(desktop_locators)]
fn folder_menu(ix: &Index<'_>, guild: &Found<TargetMenu>) -> Found<Option<FolderMenu>> {
   const ROW: &[u8] = b"folder-settings";
   let build = builder_of(ix, "folder", &[
      b"SERVER_FOLDER_MARK_AS_READ",
      b"SERVER_FOLDER_SETTINGS",
      b"DELETE_FOLDER",
   ])?;
   let func = ix.func(build)?;
   let flat = func.flat_steps();
   // Through 101321 the builder gives its rows no ids.
   let named = flat.iter().any(|step| {
      matches!(step.op, Op::Addr { target, .. } if ix.image.read(target, ROW.len()) == Some(ROW))
   });
   if !named {
      return Ok(None);
   }
   let items = guild
      .as_ref()
      .ok()
      .and_then(|menu| menu.items)
      .ok_or("the folder menu builds the server menu's items, which were not found")?;
   crate::locate::hookable(ix, build)?;
   if crate::locate::stack_arity(ix, &func).is_some_and(|args| args > 8) {
      return Err("the folder menu takes more than eight arguments".to_owned());
   }
   if item_new(ix, &flat, ROW)? != items.new {
      return Err("the folder menu builds items of another type".to_owned());
   }
   let id_arg = id_arg(ix, &flat).ok_or("the folder menu takes no id")?;
   let (select, action_tag) = item_select(ix, &func)?;
   Ok(Some(FolderMenu {
      build,
      id_arg,
      items: ItemMenu {
         select,
         action_tag,
         ..items
      },
   }))
}

/// Linux arm64 2498 loads the channel menu's row ids in helpers reached
/// through thunks, which [`builder_of`] does not follow.
#[cfg(desktop_locators)]
pub fn linux_arm64(ix: &Index<'_>) -> bool {
   ix.isa == crate::index::Isa::Aarch64 && ix.image.format == phoenix_hook::image::Format::Elf
}

/// The drop of the message menu's items, from any menu made of them.
#[cfg(desktop_locators)]
pub fn message_item_drop(ix: &Index<'_>, menus: &TargetMenus) -> Found<usize> {
   [&menus.user, &menus.channel, &menus.group_dm, &menus.guild]
      .into_iter()
      .filter_map(|menu| menu.as_ref().ok())
      .filter(|menu| menu.items.is_none())
      .find_map(|menu| item_drop(ix, menu.rows))
      .ok_or_else(|| "message menu: no drop for its items".to_owned())
}

/// The drop of the items the step `rows` walks, which it calls on a separator
/// after another:
///
/// ```text
/// cmp [previous], separator; jne keep; lea arg0, [item]; call drop
/// ```
#[cfg(desktop_locators)]
fn item_drop(ix: &Index<'_>, rows: usize) -> Option<usize> {
   let steps = ix.func(rows).ok()?.flat_steps();
   let item = ix.isa.arg(0)?;
   let doubled = steps
      .windows(4)
      .filter_map(|window| {
         match [window[0].op, window[1].op, window[2].op, window[3].op] {
            [
               Op::Cmp { value: 1..0x10, .. } | Op::CmpMem { value: 1..0x10, .. },
               Op::Branch(_),
               Op::Offset { reg, .. } | Op::Move { dst: reg, .. },
               Op::Call(drop),
            ] if reg == item => Some(drop),
            _ => None,
         }
      })
      .collect();
   only(doubled, "the menu item drop").ok()
}

/// The server menu since 101056: rows of another item type, pushed one call
/// at a time and found by the ids Discord's own rows use.
#[cfg(desktop_locators)]
fn item_menu(ix: &Index<'_>, build: usize) -> Found<TargetMenu> {
   let func = ix.func(build)?;
   let mut counts = HashMap::<usize, usize>::new();
   for callee in func.calls() {
      *counts.entry(callee).or_default() += 1;
   }
   let mut pushes = counts.into_iter().filter(|&(_, count)| count >= 8).collect::<Vec<_>>();
   pushes.sort_unstable_by_key(|&(callee, count)| (std::cmp::Reverse(count), callee));
   let push = pushes
      .iter()
      .find_map(|&(callee, _)| item_push(ix, callee))
      .ok_or("the server menu pushes no rows")?;
   let size = push.size();
   let rows = menu_rows(ix, build, size)?;
   let flat = func.flat_steps();
   let new = item_new(ix, &flat, b"privacy")?;
   let text = ix
      .func(new)?
      .flat_steps()
      .iter()
      .take(16)
      .find_map(|step| match step.op {
         Op::Call(target) => Some(target),
         _ => None,
      })
      .ok_or("the server menu item constructor makes no id")?;
   let id_arg = id_arg(ix, &flat[..flat.len().min(MENU_HEAD)])
      .ok_or_else(|| format!("the server menu {build:#x} takes no id"))?;
   let (select, action_tag) = item_select(ix, &func)?;
   let style = item_style(ix, &func, &flat, rows, new, size)?;
   Abi::sret(&[Ptr, Scalar, Ptr]).check(ix, "server menu item new", new)?;
   Abi::sret(&[Ptr, Scalar]).check(ix, "server menu text", text)?;
   Ok(TargetMenu {
      build,
      rows,
      id_arg,
      items: Some(ItemMenu {
         size,
         push,
         new,
         text,
         select,
         action_tag,
         style,
      }),
      model: None,
   })
}

/// Where the server menu's rows keep what Discord's own rows set on them.
///
/// The rows step drops doubled separators, so the tag is the one it compares
/// items with. Mute Server's own constructor calls `new` and sets the
/// submenu flag. The builder colors Leave Server and the rows like it, and the
/// other menus made of these items give Copy ID its icon.
#[cfg(desktop_locators)]
fn item_style(
   ix: &Index<'_>,
   build: &Func<'_>,
   steps: &[Step],
   rows: usize,
   new: usize,
   size: usize,
) -> Found<ItemStyle> {
   let tags = ix.func(rows)?.flat_steps().into_iter().filter_map(|step| {
      match step.op {
         Op::CmpMem {
            offset: 0, value, ..
         } => usize::try_from(value).ok(),
         _ => None,
      }
      .filter(|tag| (1..0x10).contains(tag))
   });
   let separator = only(tags.collect(), "the server menu separator")
      .ok()
      .and_then(|tag| u64::try_from(tag).ok());

   let flags = item_new(ix, steps, b"mute-guild").and_then(|nested| {
      Ok(stored_constants(ix, &ix.func(nested)?, nested, 1, size)
         .into_iter()
         .filter(|&(_, value)| value == 1)
         .map(|(at, _)| at)
         .collect::<Vec<_>>())
   });
   let submenu = flags
      .and_then(|flags| {
         Ok(ItemSubmenu {
            flag:  only(flags, "the server menu item submenu flag")?,
            build: item_submenu(ix, build, rows)?,
         })
      })
      .ok();

   let check = item_new(ix, steps, b"hide-muted-channels")
      .and_then(|checked| {
         let flags = stored_constants(ix, &ix.func(checked)?, checked, 1, size)
            .into_iter()
            .filter(|&(_, value)| value == 1)
            .map(|(at, _)| at)
            .collect();
         only(flags, "the server menu item checkbox")
      })
      .ok();

   let color = stored_constants(ix, build, new, 1, size)
      .into_iter()
      .filter(|&(_, value)| value == u64::from(ITEM_DANGER))
      .map(|(at, _)| at)
      .collect();

   let id = icon_names(ix.image)
      .ok()
      .and_then(|names| names.binary_search_by(|name| name.as_str().cmp("Id")).ok())
      .and_then(|id| u64::try_from(id).ok());
   let icon = id.and_then(|id| {
      let icons = ix
         .func(new)
         .ok()?
         .callers()
         .iter()
         .flat_map(|caller| stored_constants(ix, caller, new, 2, size))
         .filter(|&(_, value)| value == id)
         .map(|(at, _)| at)
         .collect();
      only(icons, "the server menu item icon").ok()
   });
   let color = only(color, "the server menu item color").ok();
   let overlaps = |at| icon.is_some_and(|start| (start..start + 2).contains(&at));

   Ok(ItemStyle {
      separator,
      icon: icon
         .filter(|_| !color.is_some_and(overlaps) && !submenu.is_some_and(|s| overlaps(s.flag))),
      color: color.filter(|&at| !overlaps(at) && submenu.is_none_or(|s| s.flag != at)),
      submenu: submenu.filter(|s| !overlaps(s.flag) && color != Some(s.flag)),
      check: check.filter(|&at| at + 1 < size).filter(|&at| {
         [at, at + 1]
            .iter()
            .all(|&at| !overlaps(at) && color != Some(at) && submenu.is_none_or(|s| s.flag != at))
      }),
   })
}

/// Every constant `func` stores `size` bytes wide into a struct of at most
/// `limit` bytes, as `(offset, value)`.
#[cfg(desktop_locators)]
fn stored_constants(
   ix: &Index<'_>,
   func: &Func<'_>,
   new: usize,
   size: u8,
   limit: usize,
) -> Vec<(usize, u64)> {
   let steps = func.flat_steps();
   let regs = regs_of(ix, &steps);
   // Only stores into the result of the most recent item constructor.
   let out = crate::locate::selectable::holders(ix.isa, &steps, ix.isa.sret());
   let mut item = None;
   let constructor = func.start == new;
   steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         if let Op::Call(callee) = step.op {
            item = (callee == new).then_some(regs[at][usize::from(ix.isa.sret())]);
         }
         let Op::Store {
            value,
            base,
            offset,
            size: wide,
         } = step.op
         else {
            return None;
         };
         let dest = regs[at][usize::from(base)];
         let field = match (item, dest) {
            // arm64 from 2.0.102170 on stores the color, past `strb`'s reach
            // from `sp`, through another address in the frame. An icon stored
            // like that is left out, since none was tried on arm64.
            (Some(Val::Stack(item)), Val::Stack(dest)) if size == 1 => dest - item + offset,
            _ if constructor && out[at] & (1 << base) != 0 => offset,
            _ if item == Some(dest) && dest != Val::Unknown => offset,
            _ => return None,
         };
         let field = usize::try_from(field).ok().filter(|&field| {
            wide == size
               && field >= 8
               && field
                  .checked_add(usize::from(wide))
                  .is_some_and(|end| end <= limit)
         })?;
         Some((field, constant(ix, &regs[at], value)?))
      })
      .collect()
}

/// The server menu's push when `callee` is one: `grow_one` where 2.0.101557
/// inlines it, else a push whose head copies a fixed item size. The builder's
/// most-called callee there is `_Unwind_Resume`, which neither matches.
#[cfg(desktop_locators)]
fn item_push(ix: &Index<'_>, callee: usize) -> Option<VecPush> {
   let fits = |size: &usize| (0x100..=layout::SCRATCH_CAP).contains(size);
   if let Ok(VecPush::Inline { grow, size }) = VecPush::decode(ix, callee) {
      return fits(&size).then_some(VecPush::Inline { grow, size });
   }
   let size = ix
      .func(callee)
      .ok()?
      .head(MENU_HEAD)
      .iter()
      .find_map(|step| {
         match step.op {
            Op::Imm { value, .. } => usize::try_from(value).ok(),
            _ => None,
         }
         .filter(fits)
      })?;
   Some(VecPush::Function { push: callee, size })
}

/// The constructor `steps` call with `id` and its length, the row id Discord
/// gives its own row.
#[cfg(desktop_locators)]
fn item_new(ix: &Index<'_>, steps: &[Step], id: &[u8]) -> Found<usize> {
   let (Some(ptr), Some(len)) = (ix.isa.slot_arg(0), ix.isa.slot_arg(1)) else {
      return Err("ISA has no argument registers".to_owned());
   };
   let mut addr = None;
   let mut size = None;
   let mut found = Vec::new();
   for step in steps {
      match step.op {
         Op::Addr { reg, target } if reg == ptr => addr = Some(target),
         Op::Imm { reg, value } if reg == len => size = Some(value),
         Op::Call(target) => {
            let named = addr.and_then(|at| ix.image.read(at, id.len())) == Some(id);
            if named && size == u64::try_from(id.len()).ok() {
               found.push(target);
            }
            addr = None;
            size = None;
         },
         _ => {
            if step.writes & (1 << ptr) != 0 {
               addr = None;
            }
            if step.writes & (1 << len) != 0 {
               size = None;
            }
         },
      }
   }
   found.sort_unstable();
   found.dedup();
   only(found, "the server menu item constructor")
}

/// The first argument spilled to the stack is the ID. Folder menus can
/// keep it in a callee-saved register through several calls first.
#[cfg(desktop_locators)]
fn id_arg(ix: &Index<'_>, flat: &[Step]) -> Option<usize> {
   let [a, b, c] = [0, 1, 2].map(|i| ix.isa.slot_arg(i));
   let steps = seeded_steps(ix, flat.to_vec(), &[(a?, 0), (b?, 1), (c?, 2)]);
   let mut id = None;
   flow::walk(ix.isa, &steps, |_, step, regs| {
      if id.is_some() {
         return;
      }
      for (base, _, value) in stored_words(ix, step) {
         let Value::Reg(reg) = value else { continue };
         if let Val::Stack(at) = regs[usize::from(base)]
            && at < crate::locate::ARG / 2
            && let Some(arg @ 0..=2) = arg_offset(regs[usize::from(reg)])
         {
            id = usize::try_from(arg).ok();
            break;
         }
      }
   });
   id
}

/// The labels of the channel menu's mute row, which has no id to find it by.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct MuteLabels {
   /// `fn(out: &mut [Message; 2]) -> out`, the "Mute Channel" and "Unmute
   /// Channel" lines in the user's language.
   pub messages: usize,
   /// The tag byte of a `Message` holding a plain `&'static str` at `+8`.
   pub plain:    u8,
}

/// Finds [`MuteLabels`] by the two intl keys one small function looks up.
#[cfg(desktop_locators)]
pub fn mute_labels(ix: &Index<'_>) -> Found<MuteLabels> {
   const MUTE: &[u8] = b"MUTE_CHANNEL_GENERIC";
   const UNMUTE: &[u8] = b"UNMUTE_CHANNEL_GENERIC";
   /// The function only sets up two lookups and copies their results out.
   const MAX_MESSAGES: usize = 0x180;
   if !matches!(ix.isa, crate::index::Isa::X86_64 { .. }) {
      return Err("the mute row's labels have an x86-64 locator only".to_owned());
   }
   let loads = |func: &Func<'_>, key: &[u8]| {
      func.steps().iter().any(|step| {
         matches!(step.op, Op::Addr { target, .. } if ix.image.read(target, key.len()) == Some(key))
      })
   };
   let mut found = ix
      .text(UNMUTE)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| ix.function(site))
      .filter(|func| func.size() <= MAX_MESSAGES && loads(func, MUTE))
      .filter_map(|func| {
         match func.calls()[..] {
            [first, second] if first == second => Some((func.start, first)),
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   let (messages, lookup) = only(found, "the channel menu's mute labels")?;
   Ok(MuteLabels {
      messages,
      plain: super::gif_search_label::plain_tag(ix, lookup)?,
   })
}

/// The click handler the menu asks for each row's action, from the vtables
/// the builder's caller hands the menu: its `call` clears or tags the first
/// word of its return slot and stores a vtable two words on.
#[cfg(desktop_locators)]
fn item_select(ix: &Index<'_>, build: &Func<'_>) -> Found<(usize, u64)> {
   let mut found = Vec::new();
   for handler in item_handlers(ix, build) {
      if let Some(tag) = item_answer(ix, &handler, MENU_HEAD)? {
         found.push((handler.start, tag));
      }
   }
   only(found, "the server menu's click handler")
}

/// The tag `handler` writes into its return slot before an `Rc<dyn Fn>` in its
/// first `steps`, `None` when it writes no such answer.
#[cfg(desktop_locators)]
pub(crate) fn item_answer(ix: &Index<'_>, handler: &Func<'_>, steps: usize) -> Found<Option<u64>> {
   let out = ix.isa.slot().ok_or("ISA has no return slot")?;
   let mut tag = None;
   let mut vtable = false;
   let flat = handler.flat_steps();
   let head = &flat[..flat.len().min(steps)];
   flow::follow(ix.isa, head, out, |step, holds| {
      if let Some((base, 0, 8)) = clears(ix, step)
         && holds(base)
      {
         tag = Some(0);
      }
      match step.op {
         Op::Store {
            value: Value::Imm(value),
            base,
            offset: 0,
            size: 8,
         } if holds(base) => tag = Some(value),
         Op::Store {
            value,
            base,
            offset: 0,
            size: 8,
         } if holds(base) && ix.isa.is_zero(value) => tag = Some(0),
         Op::Store {
            base,
            offset: 16,
            size: 8,
            ..
         } if holds(base) => vtable = true,
         Op::StorePair {
            base,
            offset: 8 | 16,
            size: 8,
            ..
         } if holds(base) => vtable = true,
         _ => {},
      }
   });
   Ok(tag.filter(|_| vtable))
}

/// The builder of an open submenu's rows, handed to the menu beside
/// [`item_select`]'s handler: it, or the one function it wraps, ends on the
/// rows step like the menu's own builder.
#[cfg(desktop_locators)]
fn item_submenu(ix: &Index<'_>, build: &Func<'_>, rows: usize) -> Found<usize> {
   let found = item_handlers(ix, build)
      .into_iter()
      .filter(|handler| {
         if !reads_row_id(ix, handler, "server submenu") {
            return false;
         }
         let calls = handler.calls();
         calls.contains(&rows)
            || calls
               .iter()
               .filter(|&&callee| callee != build.start)
               .any(|&callee| {
                  ix.func(callee)
                     .is_ok_and(|inner| inner.calls().contains(&rows))
               })
      })
      .map(|handler| handler.start)
      .collect::<Vec<_>>();
   only(found, "the server menu's submenu builder")
}

/// Whether `handler` has the shape of a submenu's builder, `fn(out, &self, id:
/// &Text) -> out`, and hands the id on.
#[cfg(desktop_locators)]
fn reads_row_id(ix: &Index<'_>, handler: &Func<'_>, what: &str) -> bool {
   let Some(id) = ix.isa.slot_arg(1) else {
      return false;
   };
   if Abi::sret(&[Ptr, Ptr])
      .check(ix, what, handler.start)
      .is_err()
   {
      return false;
   }
   let mut passed = false;
   flow::follow(ix.isa, &handler.steps(), id, |step, holds| {
      passed |= matches!(step.op, Op::Call(_) | Op::Jump(_)) && ix.isa.arg(0).is_some_and(holds);
   });
   passed
}

/// The `call` of every `Fn` vtable the callers of `build` load.
#[cfg(desktop_locators)]
fn item_handlers<'ix>(ix: &'ix Index<'_>, build: &Func<'ix>) -> Vec<Func<'ix>> {
   build
      .callers()
      .iter()
      .flat_map(|caller| fn_vtable_calls(ix, caller))
      .collect()
}

/// The `call` of every `Fn` vtable `func` loads.
#[cfg(desktop_locators)]
fn fn_vtable_calls<'ix>(ix: &'ix Index<'_>, func: &Func<'ix>) -> Vec<Func<'ix>> {
   func
      .flat_steps()
      .into_iter()
      .filter_map(|step| {
         let Op::Addr { target, .. } = step.op else {
            return None;
         };
         let word = |slot: usize| ix.image.read_usize(target + slot * 8);
         if word(1)? > 0x100 || !word(2)?.is_power_of_two() {
            return None;
         }
         ix.func(word(5)?).ok()
      })
      .collect()
}

/// The server list menu's Mark As Read, run on `Context<Workspace>` with
/// neither an event nor a window.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum MarkRead {
   /// `(action, _, _, cx)`, which runs the menu's actions by name, so
   /// `mark-guild-read` among them, on the server id at `action + 24`.
   Action(usize),
   /// `call(&guild_id, _, _, cx)`, the row's own boxed handler.
   Row(usize),
}

impl std::fmt::Display for MarkRead {
   fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
      match self {
         Self::Action(func) => write!(out, "action {func:#x}"),
         Self::Row(func) => write!(out, "row {func:#x}"),
      }
   }
}

/// The server list menu's Mark As Read handler.
///
/// Where builds name the menu's actions, it is the one caller of the function
/// in `guild_menu.rs` matching an action against both `mark-guild-read` and
/// `mute-guild-for-`. From 2.0.101557 it compares `mark-guild-read` as two
/// overlapping immediate words, so its last eight bytes are what is found.
///
/// Before that, the server list menu builder (one of those loading "Hide
/// Muted Channels") boxes the server id beside the handler's `Fn` vtable in
/// one of the calls after the row's constructor: drop, size 8, align 8, then
/// `call_once`, `call_mut` and `call`, the last two one function.
#[cfg(desktop_locators)]
pub fn mark_read(ix: &Index<'_>) -> Found<MarkRead> {
   const ID: &[u8] = b"MARK_AS_READ";
   /// Calls past the row's constructor the boxing may sit behind.
   const AFTER: usize = 4;
   /// The last word of `mark-guild-read`.
   const TAIL: u64 = u64::from_le_bytes(*b"ild-read");
   let named = ix.literal(b"mark-guild-read");
   let actions = ix
      .literal(b"mute-guild-for-")
      .and(&ix.source("channel-list-view/src/guild_menu.rs"))
      .filter(|func| {
         named.iter().any(|them| them.start == func.start)
            || func
               .flat_steps()
               .iter()
               .any(|step| matches!(step.op, Op::Imm { value, .. } if value == TAIL))
      });
   if actions.iter().next().is_some() {
      let dispatch = actions.one("the server menu's action dispatcher")?;
      let handler = dispatch.callers().one("the server menu's action handler")?;
      return Ok(MarkRead::Action(handler.start));
   }
   let (Some(ptr), Some(len)) = (ix.isa.slot_arg(0), ix.isa.slot_arg(1)) else {
      return Err("ISA has no argument registers".to_owned());
   };
   let mut found = Vec::new();
   for builder in ix.literal(b"Hide Muted Channels").iter() {
      let calls = builder
         .flat_steps()
         .into_iter()
         .scan((None, None), |(addr, size), step| {
            let call = match step.op {
               Op::Addr { reg, target } if reg == ptr => {
                  *addr = Some(target);
                  None
               },
               Op::Imm { reg, value } if reg == len => {
                  *size = Some(value);
                  None
               },
               Op::Call(target) => {
                  let named = addr.and_then(|at| ix.image.read(at, ID.len())) == Some(ID)
                     && *size == u64::try_from(ID.len()).ok();
                  *addr = None;
                  *size = None;
                  Some((target, named))
               },
               _ => None,
            };
            Some(call)
         })
         .flatten()
         .collect::<Vec<_>>();
      let Some(row) = calls.iter().position(|&(_, named)| named) else {
         continue;
      };
      found.extend(
         calls[row + 1..]
            .iter()
            .take(AFTER)
            .find_map(|&(boxing, _)| row_handler(ix, boxing)),
      );
   }
   found.sort_unstable();
   found.dedup();
   only(found, "the server list menu's Mark As Read handler").map(MarkRead::Row)
}

/// The `call` of the first boxed `Fn` over a `u64` that `boxing` or a
/// function it calls, two calls deep, loads the vtable of.
#[cfg(desktop_locators)]
fn row_handler(ix: &Index<'_>, boxing: usize) -> Option<usize> {
   let mut level = vec![boxing];
   for _ in 0..3 {
      let mut next = Vec::new();
      for start in level {
         let Ok(func) = ix.func(start) else {
            continue;
         };
         for step in func.flat_steps() {
            let Op::Addr { target, .. } = step.op else {
               continue;
            };
            let words = (0..6)
               .map(|slot| ix.image.read_usize(target + slot * 8))
               .collect::<Option<Vec<usize>>>();
            let Some([_, 8, 8, once, call_mut, call]) = words.as_deref() else {
               continue;
            };
            if call_mut == call && ix.func(*call).is_ok() && ix.func(*once).is_ok() {
               return Some(*call);
            }
         }
         next.extend(func.calls());
      }
      level = next;
   }
   None
}

/// The menu a message search result opens: Discord's own short one (Pin,
/// Mark Unread, Copy Message Link, Delete), built on the result's message.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct SearchResultMenu {
   /// `fn(sret, &Message, ..) -> Vec<MenuItem>`, the message in the first
   /// argument after the return slot.
   pub build:             usize,
   /// `Message::id`, as Discord's `Message` serializer places it.
   pub message_id_offset: usize,
   /// `Message::channel_id`, where the serializer and the chat menu both
   /// read it.
   pub channel_id_offset: usize,
   /// The alignment both menus' pushes grow their `Vec<MenuItem>` with.
   pub item_align:        usize,
}

/// Callers the search result menu builder has, its search results view, so a
/// shared helper is never hooked.
#[cfg(desktop_locators)]
const SEARCH_CALLERS: usize = 1;

/// Steps of the search result menu's head that reach its message's ids.
#[cfg(desktop_locators)]
const SEARCH_HEAD: usize = 160;

/// The bytes one store writes: `len` of them at `base + offset`.
#[cfg(desktop_locators)]
#[derive(Clone, Copy)]
pub(super) struct StoreSpan {
   pub base:   Reg,
   pub offset: isize,
   pub len:    usize,
}

/// The span an x86 string store such as `rep movsb` writes from `rdi`: as
/// many elements as `regs` holds in `rcx`, or with no known end.
#[cfg(desktop_locators)]
fn string_store(ix: &Index<'_>, step: &Step, regs: Option<&Regs>) -> Option<StoreSpan> {
   use iced_x86::{
      Mnemonic,
      OpKind,
   };
   const RCX: Reg = 1;
   const RDI: Reg = 7;
   let crate::index::Native::X86(mnemonic) = step.native else {
      return None;
   };
   let width: usize = match mnemonic {
      Mnemonic::Movsb | Mnemonic::Stosb => 1,
      Mnemonic::Movsw | Mnemonic::Stosw => 2,
      Mnemonic::Movsd | Mnemonic::Stosd => 4,
      Mnemonic::Movsq | Mnemonic::Stosq => 8,
      _ => return None,
   };
   let insn = crate::locate::http::x86_insn(ix.image, step)?;
   // SSE's `movsd` shares the mnemonic but writes no string.
   if !matches!(insn.op0_kind(), OpKind::MemoryESRDI | OpKind::MemoryESEDI) {
      return None;
   }
   let len = if insn.has_rep_prefix() {
      regs
         .and_then(|regs| {
            match regs[usize::from(RCX)] {
               Val::Imm(count) => usize::try_from(count).ok()?.checked_mul(width),
               _ => None,
            }
         })
         .unwrap_or(usize::MAX)
   } else {
      width
   };
   Some(StoreSpan {
      base: RDI,
      offset: 0,
      len,
   })
}

/// The span the store `step` makes, vector stores, pairs, string stores and
/// atomics included. `regs`, the registers before it, bound a `rep` store's
/// length. An atomic counts as a store whether or not it writes, as far as
/// its x86 operand reaches, or with no known end.
#[cfg(desktop_locators)]
pub(super) fn store_span(ix: &Index<'_>, step: &Step, regs: Option<&Regs>) -> Option<StoreSpan> {
   if let Some(span) = string_store(ix, step, regs) {
      return Some(span);
   }
   if let Op::Atomic { base, offset } = step.op {
      let x86 = matches!(step.native, crate::index::Native::X86(_));
      let len = x86
         .then(|| crate::locate::http::x86_insn(ix.image, step))
         .flatten()
         .map(|insn| insn.memory_size().size())
         .filter(|&len| len > 0)
         .unwrap_or(usize::MAX);
      return Some(StoreSpan { base, offset, len });
   }
   if let Some(moved) = crate::locate::http::vector_move(ix.image, step)
      && !moved.load
      && moved.len > 0
   {
      return Some(StoreSpan {
         base:   moved.base,
         offset: moved.offset,
         len:    moved.len,
      });
   }
   let (base, offset, len) = match step.op {
      Op::Store {
         base, offset, size, ..
      }
      | Op::VecStore {
         base, offset, size, ..
      } => (base, offset, usize::from(size)),
      Op::StorePair {
         base, offset, size, ..
      }
      | Op::VecStorePair {
         base, offset, size, ..
      } => (base, offset, 2 * usize::from(size)),
      _ => return None,
   };
   Some(StoreSpan { base, offset, len })
}

/// `len` bytes written at `offset` of a return slot.
#[cfg(desktop_locators)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SlotWrite {
   offset: isize,
   len:    usize,
}

/// Every store `steps` make through the return slot in `out`, vector stores
/// included, one per store and in the order the passes find them.
#[cfg(desktop_locators)]
fn slot_stores(ix: &Index<'_>, steps: &[Step], out: Reg) -> Vec<SlotWrite> {
   use crate::locate::{
      regs_of,
      seeded_steps,
   };
   // Stores through an address derived from the slot, such as `out + 24`,
   // with the registers that bound a `rep` store's length.
   let seeded = seeded_steps(ix, steps.to_vec(), &[(out, 0)]);
   let regs = regs_of(ix, &seeded);
   let derived = seeded
      .iter()
      .zip(&regs)
      .filter_map(|(step, regs)| {
         let span = store_span(ix, step, Some(regs))?;
         let at = arg_offset(regs[usize::from(span.base)])?;
         Some((step.at, SlotWrite {
            offset: at + span.offset,
            len:    span.len,
         }))
      })
      .collect::<Vec<_>>();
   // Stores through copies and reloads of `out` and addresses derived from
   // it, on any path into them. A store the seeded pass found at the same
   // offset is the same store, there with its known length.
   let mut stored = Vec::new();
   let steps = seeded_steps(ix, steps.to_vec(), &[]);
   let settled = flow::follow_any(ix.isa, &steps, out, |step, held| {
      let Some(span) = store_span(ix, step, None) else {
         return;
      };
      for at in held(span.base) {
         let offset = at.saturating_add(span.offset);
         if !derived
            .iter()
            .any(|&(at, write)| at == step.at && write.offset == offset)
         {
            stored.push(SlotWrite {
               offset,
               len: span.len,
            });
         }
      }
   });
   // A register may hold the slot where it was not followed to, so a store
   // there may write any of it.
   if !settled {
      stored.push(SlotWrite {
         offset: 0,
         len:    usize::MAX,
      });
   }
   stored.extend(derived.into_iter().map(|(_, write)| write));
   stored
}

/// The first store that reaches outside a `Vec`'s three words.
#[cfg(desktop_locators)]
fn past_vec(stores: &[SlotWrite]) -> Option<SlotWrite> {
   stores.iter().copied().find(|write| {
      write.offset < 0
         || isize::try_from(write.len).map_or(true, |len| write.offset.saturating_add(len) > 24)
   })
}

/// Bytes copied from the frame into the return slot.
#[cfg(desktop_locators)]
#[derive(Clone, Copy)]
struct SlotCopy {
   slot_offset:  isize,
   byte_len:     usize,
   frame_offset: isize,
}

/// Whether `copies` put each byte of the `Vec` at frame offset `local` at the
/// same offset of the slot, and nothing else.
#[cfg(desktop_locators)]
fn copies_vec(copies: &[SlotCopy], local: isize) -> bool {
   let mut covered = [false; 24];
   for copy in copies {
      if copy.frame_offset - local != copy.slot_offset {
         return false;
      }
      let Some(bytes) = usize::try_from(copy.slot_offset)
         .ok()
         .and_then(|start| covered.get_mut(start..start.checked_add(copy.byte_len)?))
      else {
         return false;
      };
      bytes.fill(true);
   }
   covered.iter().all(|&byte| byte)
}

/// The frame offset `reg` holds a word loaded from before `steps[at]`, when
/// a load in `steps[since..at]` put it there and nothing wrote `reg` since:
/// a word kept or copied from before `since` is the old `Vec`'s.
#[cfg(desktop_locators)]
fn fresh_word(
   steps: &[Step],
   states: &[crate::index::flow::Regs],
   since: usize,
   at: usize,
   reg: Reg,
) -> Option<isize> {
   use crate::index::flow::Val;
   let Val::Spilled {
      slot: from,
      bias: 0,
   } = states.get(at)?[usize::from(reg)]
   else {
      return None;
   };
   let loaded = (since..at)
      .rev()
      .find(|&index| matches!(steps[index].op, Op::Load { reg: to, size: 8, .. } if to == reg))?;
   // Nothing after the load writes `reg`, not even a move of the same word,
   // and no call clobbers it.
   steps[loaded + 1..at]
      .iter()
      .all(|step| step.writes & 1 << reg == 0 && !flow::calls(step))
      .then_some(from)
}

/// The registers a call takes arguments or a return slot in.
#[cfg(desktop_locators)]
pub(super) fn call_regs<'a>(ix: &'a Index<'_>) -> impl Iterator<Item = Reg> + 'a {
   (0..8)
      .filter_map(|index| ix.isa.arg(index))
      .chain([ix.isa.sret()])
}

/// Whether `step` hands other code its registers: a call, or a direct jump
/// out of `body`, the function's steps, which is a tail call. Indirect jumps
/// are left out: most are LLVM jump tables that stay in the function.
#[cfg(desktop_locators)]
pub(super) fn hands_off(body: &[Step], step: &Step) -> bool {
   flow::calls(step)
      || matches!(step.op, Op::Jump(target) if !body.iter().any(|step| step.at == target))
}

/// Whether `step` can hand other code its registers or leave `body`: a
/// [`hands_off`], or a jump through a register or memory, which may be a tail
/// call. For checks on what a `Vec` or return slot handed in is handed on to,
/// where a jump table that stays in the function fails closed too.
#[cfg(desktop_locators)]
pub(super) fn hands_off_or_leaves(body: &[Step], step: &Step) -> bool {
   hands_off(body, step) || flow::jumps_away(step)
}

/// The steps of the block that ends in the one return in `steps`: straight
/// from its first step, which a branch or jump lands on or which follows
/// one, to the return. Every path that returns runs all of it. `None` when
/// `steps` return in more than one place, or nowhere.
#[cfg(desktop_locators)]
fn return_block(steps: &[Step]) -> Option<std::ops::Range<usize>> {
   let mut rets = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| step.op == Op::Ret)
      .map(|(index, _)| index);
   let end = rets.next()?;
   if rets.next().is_some() {
      return None;
   }
   let targets = steps
      .iter()
      .filter_map(|step| {
         match step.op {
            Op::Branch(target) | Op::Jump(target) => Some(target),
            _ => None,
         }
      })
      .collect::<HashSet<_>>();
   let mut start = end;
   while start > 0
      && !targets.contains(&steps[start].at)
      && !matches!(steps[start - 1].op, Op::Branch(_) | Op::Jump(_))
   {
      start -= 1;
   }
   Some(start..end)
}

/// What [`track_vector`] made of a step.
#[cfg(desktop_locators)]
enum VectorStep {
   /// Not a vector step: the caller looks at it.
   Scalar,
   /// A vector load, overwrite or copy, now accounted for.
   Tracked,
   /// A vector store into the return slot of bytes from nowhere known.
   Unsourced,
}

/// Whether `step` stores the low one or two `bytes` of `value` through an index
/// register, which [`Op`] leaves as [`Op::Other`] for having no fixed offset.
#[cfg(desktop_locators)]
fn stores_indexed(ix: &Index<'_>, step: &Step, value: Reg, bytes: u8) -> bool {
   use iced_x86::{
      Mnemonic,
      OpKind,
      Register,
   };
   step.op == Op::Other
      && matches!(step.native, crate::index::Native::X86(Mnemonic::Mov))
      && crate::locate::http::x86_insn(ix.image, step).is_some_and(|insn| {
         insn.op0_kind() == OpKind::Memory
            && insn.memory_index() != Register::None
            && insn.op1_kind() == OpKind::Register
            && match bytes {
               // `ah` to `bh` are the second byte of a register.
               1 => {
                  insn.op1_register().is_gpr8()
                     && !matches!(
                        insn.op1_register(),
                        Register::AH | Register::CH | Register::DH | Register::BH
                     )
               },
               2 => insn.op1_register().is_gpr16(),
               _ => false,
            }
            && Reg::try_from(insn.op1_register().full_register().number()) == Ok(value)
      })
}

/// The bytes `step`, one [`Op`] leaves as [`Op::Other`], can write through a
/// register `base` gives an offset for, as offsets past it: its destination
/// operand, or a string store's `rdi`. `None` when it writes through none;
/// unbounded when it can't tell how far, or can't be decoded at all.
#[cfg(desktop_locators)]
pub(super) fn written(
   ix: &Index<'_>,
   step: &Step,
   base: &dyn Fn(Reg) -> Option<isize>,
) -> Option<std::ops::Range<isize>> {
   use iced_x86::{
      OpKind,
      Register,
   };
   const ANY: std::ops::Range<isize> = isize::MIN..isize::MAX;
   if !matches!(step.native, crate::index::Native::X86(_)) {
      return Some(ANY);
   }
   let Some(insn) = crate::locate::http::x86_insn(ix.image, step) else {
      return Some(ANY);
   };
   if matches!(
      insn.mnemonic(),
      iced_x86::Mnemonic::Cmp
         | iced_x86::Mnemonic::Test
         | iced_x86::Mnemonic::Bt
         | iced_x86::Mnemonic::Push
         | iced_x86::Mnemonic::Nop
         | iced_x86::Mnemonic::Prefetchnta
         | iced_x86::Mnemonic::Prefetcht0
         | iced_x86::Mnemonic::Prefetcht1
         | iced_x86::Mnemonic::Prefetcht2
         | iced_x86::Mnemonic::Prefetchw
   ) {
      return None;
   }
   let at = |reg: Register| {
      reg.is_gpr64()
         .then(|| Reg::try_from(reg.number()).ok().and_then(base))
         .flatten()
   };
   (0..insn.op_count())
      .filter(|&op| op == 0 || insn.mnemonic() == iced_x86::Mnemonic::Xchg)
      .find_map(|op| {
         match insn.op_kind(op) {
            OpKind::Memory => {
               let from = at(insn.memory_base());
               if at(insn.memory_index()).is_some() {
                  return Some(ANY);
               }
               let start = from?;
               let len = isize::try_from(insn.memory_size().size()).unwrap_or(0);
               let disp = isize::try_from(insn.memory_displacement64().cast_signed()).ok();
               Some(match disp {
                  Some(disp) if insn.memory_index() == Register::None && len > 0 => {
                     start + disp..start + disp + len
                  },
                  _ => ANY,
               })
            },
            OpKind::MemoryESRDI | OpKind::MemoryESEDI => at(Register::RDI).map(|_| ANY),
            _ => None,
         }
      })
}

/// Follows `step` through the vector registers: `vregs` holds the frame
/// offset each was last loaded from, and a store of one into the return slot
/// joins `copies`. `frame` and `slot` give a base register's frame or slot
/// offset.
#[cfg(desktop_locators)]
fn track_vector(
   ix: &Index<'_>,
   step: &Step,
   frame: &dyn Fn(Reg) -> Option<isize>,
   slot: &dyn Fn(Reg) -> Option<isize>,
   vregs: &mut HashMap<usize, isize>,
   copies: &mut Vec<SlotCopy>,
) -> VectorStep {
   let Some(moved) = crate::locate::http::vector_move(ix.image, step) else {
      // Any other instruction the decoder doesn't model could write a vector
      // register, so none keeps the frame bytes it was loaded from, and one
      // that writes the return slot, like `movq [rdi], xmm0` or `rep movsb`,
      // isn't a copy this follows.
      if step.op == Op::Other {
         vregs.clear();
         if written(ix, step, slot).is_some() {
            return VectorStep::Unsourced;
         }
         return VectorStep::Tracked;
      }
      return VectorStep::Scalar;
   };
   if moved.len == 0 {
      vregs.remove(&moved.vreg);
   } else if moved.load {
      match frame(moved.base) {
         Some(at) => vregs.insert(moved.vreg, at + moved.offset),
         None => vregs.remove(&moved.vreg),
      };
   } else if let Some(at) = slot(moved.base) {
      let Some(&from) = vregs.get(&moved.vreg) else {
         return VectorStep::Unsourced;
      };
      copies.push(SlotCopy {
         slot_offset:  at + moved.offset,
         byte_len:     moved.len,
         frame_offset: from,
      });
   }
   VectorStep::Tracked
}

/// Whether `func` hands `appends`, a push and the `grow_one` it inlines as,
/// one local `Vec` and returns it by copying all three of its words, each to
/// the same offset of its return slot, which it writes nothing else to.
#[cfg(desktop_locators)]
fn returns_pushed_local(
   ix: &Index<'_>,
   func: &Func<'_>,
   appends: &[usize],
   layout: GrowLayout,
) -> bool {
   let body = crate::locate::seeded_steps(ix, func.flat_steps(), &[(ix.isa.sret(), 0)]);
   // A jump through a register or a table could land partway into the
   // return block, past some of the copies.
   if body.iter().any(flow::jumps_away) {
      return false;
   }
   // A branch straight to the return can skip every copy before it.
   let Some(block) = return_block(&body).filter(|block| !block.is_empty()) else {
      return false;
   };
   let mut all_states = crate::locate::regs_of(ix, &body);
   unspill_slot(ix, &body, &mut all_states);
   // A call or tail jump handed the slot could rewrite it after the copy, on
   // any path: a register two of them merge in may hold it on one only.
   let Some(holders) = arg_holders(ix, &body, ix.isa.sret()) else {
      return false;
   };
   if hands_slot(ix, &body, &all_states, &holders) {
      return false;
   }
   let steps = &body[..block.end];
   let states = &all_states[..block.end];
   let mut local = None;
   // What may hold an address in the local on some path only.
   let mut may_local = Vec::new();
   // The last push or the return block's start, whichever came later: words
   // count only when loaded at or after it.
   let mut since = 0;
   // Frame offsets the vector registers were last loaded from.
   let mut vregs = HashMap::<usize, isize>::new();
   let mut copies = Vec::new();
   for (index, (step, regs)) in steps.iter().zip(states).enumerate() {
      // Only copies every returning path makes count, of words loaded on it.
      if index == block.start {
         copies.clear();
         vregs.clear();
         since = index;
      }
      let of = |reg: Reg| regs[usize::from(reg)];
      let frame = |reg: Reg| frame_of(regs, reg);
      let slot = |reg: Reg| arg_offset(of(reg));
      if matches!(step.op, Op::Call(target) if appends.contains(&target)) {
         match (local, ix.isa.arg(0).and_then(frame)) {
            (_, None) => return false,
            (Some(seen), Some(at)) if seen != at => return false,
            (None, Some(at)) => {
               let Some(may) = frame_holders(ix, &body, &all_states, &(at..at + 24)) else {
                  return false;
               };
               may_local = may;
               local = Some(at);
            },
            (Some(_), Some(_)) => {},
         }
         // Only copies made after the last push carry its final words.
         copies.clear();
         since = since.max(index);
      } else if local
         .is_some_and(|local| touches_local(ix, steps, step, regs, &may_local[index], local))
      {
         // An extend or an inlined push's len step changes the Vec too.
         copies.clear();
         vregs.clear();
         since = since.max(index);
      }
      if flow::calls(step) {
         vregs.clear();
         continue;
      }
      // A register that holds the slot on some path only may write any of it.
      if store_span(ix, step, Some(regs))
         .is_some_and(|span| slot(span.base).is_none() && holders[index] & 1 << span.base != 0)
      {
         return false;
      }
      match track_vector(ix, step, &frame, &slot, &mut vregs, &mut copies) {
         VectorStep::Scalar => {},
         VectorStep::Tracked => continue,
         VectorStep::Unsourced => return false,
      }
      match step.op {
         Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size: 8,
         } if let Some(at) = slot(base) => {
            let Some(from) = fresh_word(steps, states, since, index, value) else {
               return false;
            };
            copies.push(SlotCopy {
               slot_offset:  at + offset,
               byte_len:     8,
               frame_offset: from,
            });
         },
         Op::Store { base, .. }
         | Op::StorePair { base, .. }
         | Op::VecStore { base, .. }
         | Op::VecStorePair { base, .. }
         | Op::Atomic { base, .. }
            if slot(base).is_some() =>
         {
            return false;
         },
         // Such as a store through an index register, at no fixed offset.
         Op::Other if written(ix, step, &slot).is_some() => return false,
         _ => {},
      }
   }
   local.is_some_and(|local| {
      copies_vec(&copies, local)
         && !rewrites_local(ix, &body, &all_states, block.end, appends, local, layout)
   })
}

/// Whether any of `steps` hands a call or tail jump the return slot, which
/// `holders` has the registers that may hold.
#[cfg(desktop_locators)]
fn hands_slot(
   ix: &Index<'_>,
   steps: &[Step],
   states: &[crate::index::flow::Regs],
   holders: &[u32],
) -> bool {
   let may_hold = |index: usize, reg: Reg| {
      holders[index] & 1 << reg != 0
         || arg_offset(states[index][usize::from(reg)]).is_some()
   };
   let on_stack = stack_handed(ix, steps, states, may_hold);
   steps.iter().zip(on_stack).enumerate().any(|(index, (step, on_stack))| {
      hands_off(steps, step) && (on_stack || call_regs(ix).any(|reg| may_hold(index, reg)))
   })
}

/// Whether `callee`, handed a `Vec` in its first argument, only appends
/// `layout` items to it, as `Vec::extend` does: it hands the `Vec` only to
/// one [`reserve`](crate::locate::vec_push::reserve), or the generic grow that
/// inlines as, and writes only `len`, to a value that can be a grown `len`.
#[cfg(desktop_locators)]
fn extends_vec(ix: &Index<'_>, callee: usize, layout: GrowLayout) -> bool {
   let (Some(raw), Ok(func)) = (ix.isa.arg(0), ix.func(callee)) else {
      return false;
   };
   let steps = seeded_steps(ix, func.flat_steps(), &[(raw, 0)]);
   let states = regs_of(ix, &steps);
   // A register two paths merge in may hold the `Vec` on one only.
   let Some(holders) = arg_holders(ix, &steps, raw) else {
      return false;
   };
   let on_stack = stack_handed(ix, &steps, &states, |index, reg| {
      holders[index] & 1 << reg != 0 || arg_offset(states[index][usize::from(reg)]).is_some()
   });
   let mut reserved = false;
   for (at, ((step, regs), on_stack)) in steps.iter().zip(&states).zip(on_stack).enumerate() {
      let vec = |reg: Reg| arg_offset(regs[usize::from(reg)]);
      let only_may = |reg: Reg| holders[at] & 1 << reg != 0 && vec(reg).is_none();
      if hands_off_or_leaves(&steps, step) {
         if on_stack || call_regs(ix).any(only_may) {
            return false;
         }
         let mut handed = call_regs(ix).filter(|&reg| vec(reg).is_some()).peekable();
         if handed.peek().is_none() {
            continue;
         }
         let is_reserve = matches!(step.op, Op::Call(target)
            if crate::locate::vec_push::reserve(ix, target) == Some(layout)
               || crate::locate::vec_push::inline_reserve(ix, &steps, &states, at)
                  == Some(layout));
         if reserved || !is_reserve || vec(raw) != Some(0) || !handed.all(|reg| reg == raw) {
            return false;
         }
         reserved = true;
         continue;
      }
      if let Some(span) = store_span(ix, step, Some(regs)) {
         if only_may(span.base)
            || vec(span.base).is_some_and(|at| at + span.offset != 16 || span.len != 8)
         {
            return false;
         }
         // Only a value that can't be a grown `len` rejects.
         let wrong = |value: Value| {
            if constant(ix, regs, value).is_some() {
               return true;
            }
            let Value::Reg(reg) = value else {
               return false;
            };
            let len = crate::locate::ARG + 16;
            match regs[usize::from(reg)] {
               Val::Spilled { slot, bias } if slot == len => bias < 0,
               Val::Spilled { slot, .. } => {
                  (crate::locate::ARG..crate::locate::ARG + 24).contains(&slot)
               },
               Val::Stack(_) | Val::Addr(_) | Val::Returned(_) => true,
               Val::Unknown | Val::Imm(_) => false,
            }
         };
         // A write to `len` whose value isn't read off it, an atomic
         // `lock sub` say, can shrink it.
         let words = stored_words(ix, step);
         let to_len = |&(base, offset, _): &(Reg, isize, Value)| {
            vec(base).is_some_and(|at| at + offset == 16)
         };
         let unread = vec(span.base).is_some() && !words.iter().any(to_len);
         let bad = words.iter().any(|word| to_len(word) && wrong(word.2));
         if unread || bad {
            return false;
         }
      } else {
         let vec = |reg: Reg| vec(reg).or_else(|| only_may(reg).then_some(0));
         if step.op == Op::Other && written(ix, step, &vec).is_some() {
            return false;
         }
      }
   }
   reserved
}

/// Whether `steps`, laid out to return at `end`, can put another `Vec` in the
/// local at `local` once one of `appends` has pushed to it: any write over it
/// but an inlined push's `len + 1`, or a hand-off of it that isn't another
/// push or an [`extends_vec`] by `layout` items.
///
/// Without a graph of the blocks, that is every step from the first push on,
/// from the start of any loop back to before it, and past `end` when a step
/// there jumps back, so a rewrite on any branch counts.
#[cfg(desktop_locators)]
fn rewrites_local(
   ix: &Index<'_>,
   steps: &[Step],
   states: &[crate::index::flow::Regs],
   end: usize,
   appends: &[usize],
   local: isize,
   layout: GrowLayout,
) -> bool {
   use crate::index::flow::Val;
   let pushes = |step: &Step| matches!(step.op, Op::Call(target) if appends.contains(&target));
   let Some(first) = steps[..end].iter().position(pushes) else {
      return true;
   };
   let vec = local..local + 24;
   // A register two paths merge in may hold an address in it on one only.
   let Some(may) = frame_holders(ix, steps, states, &vec) else {
      return true;
   };
   let target = |step: &Step| {
      match step.op {
         Op::Jump(to) | Op::Branch(to) => steps.iter().position(|step| step.at == to),
         _ => None,
      }
   };
   // An arm that fills the local and jumps past the push returns a Vec no
   // push made. Branches past it, as when a grow or a loop is skipped, leave
   // the local as it was.
   let starts = steps.iter().filter_map(target).collect::<HashSet<_>>();
   let fills_and_skips = steps[..first].iter().enumerate().any(|(at, step)| {
      if !matches!(step.op, Op::Jump(_)) || !target(step).is_some_and(|to| to > first && to < end) {
         return false;
      }
      let start = (0..at)
         .rev()
         .find(|&before| {
            starts.contains(&(before + 1))
               || matches!(steps[before].op, Op::Jump(_) | Op::Branch(_) | Op::Ret)
         })
         .map_or(0, |before| before + 1);
      (start..at).any(|arm| touches_local(ix, steps, &steps[arm], &states[arm], &may[arm], local))
   });
   if fills_and_skips {
      return true;
   }
   let from = steps[first..]
      .iter()
      .filter_map(target)
      .fold(first, usize::min);
   let to = if steps[end..]
      .iter()
      .any(|step| target(step).is_some_and(|at| at < end))
   {
      steps.len()
   } else {
      end
   };
   let inline = steps[from..to].iter().any(|step| {
      matches!(step.op, Op::Call(push) if appends.contains(&push)
         && matches!(VecPush::decode(ix, push), Ok(VecPush::Inline { .. })))
   });
   let len = local + 16;
   // An address in it stored before the push can still reach a call after.
   let on_stack = stack_handed(
      ix,
      steps,
      states,
      |index, reg| {
         matches!(states[index][usize::from(reg)], Val::Stack(at) if vec.contains(&at))
            || may[index].iter().any(|&(held, at)| held == reg && vec.contains(&at))
      },
   );
   steps
      .iter()
      .zip(states)
      .zip(&may)
      .zip(on_stack)
      .take(to)
      .skip(from)
      .any(|(((step, regs), may), on_stack)| {
         if on_stack {
            return true;
         }
         if !touches_local(ix, steps, step, regs, may, local) {
            return false;
         }
         if hands_off(steps, step) {
            // Another push or an `extend` keeps the local the push's Vec on
            // any path after it.
            let first = ix.isa.arg(0);
            let only_first = call_regs(ix)
               .filter(|&reg| {
                  frame_of(regs, reg).is_some_and(|at| vec.contains(&at))
                     || may.iter().any(|&(held, at)| held == reg && vec.contains(&at))
               })
               .all(|reg| Some(reg) == first);
            let extends = first.and_then(|reg| frame_of(regs, reg)) == Some(local)
               && only_first
               && (pushes(step)
                  || matches!(step.op, Op::Call(callee) if extends_vec(ix, callee, layout)));
            return !extends;
         }
         let steps_len = matches!(step.op, Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size: 8,
         } if frame_of(regs, base).map(|at| at + offset) == Some(len)
            && regs[usize::from(value)] == Val::Spilled { slot: len, bias: 1 });
         !(inline && steps_len)
      })
}

/// The frame offset `reg` holds an address at, below the arguments.
#[cfg(desktop_locators)]
fn frame_of(regs: &crate::index::flow::Regs, reg: Reg) -> Option<isize> {
   use crate::{
      index::flow::Val,
      locate::ARG,
   };
   match regs[usize::from(reg)] {
      Val::Stack(at) if at < ARG / 2 => Some(at),
      _ => None,
   }
}

/// For each of `steps`, the registers that may hold an address in the frame
/// bytes `range` before it on some path, or one moved on from there, and the
/// frame offset it is at. `None` when they can't be followed.
///
/// An address outside `range` may be moved into it once two paths merge, so
/// those are followed too, as far as they can be: an index into some other
/// local, which nothing can follow, says nothing about `range`.
#[cfg(desktop_locators)]
fn frame_holders(
   ix: &Index<'_>,
   steps: &[Step],
   states: &[crate::index::flow::Regs],
   range: &std::ops::Range<isize>,
) -> Option<Vec<Vec<flow::Held>>> {
   // What the walk knows before each step, and what one that takes a frame
   // address from the stack pointer leaves before the next: two paths may
   // merge there already.
   let known = states
      .iter()
      .enumerate()
      .map(|(index, regs)| {
         let taken = index.checked_sub(1).and_then(|before| {
            let (reg, base, offset) = match steps[before].op {
               Op::Offset { reg, base, offset } => (reg, base, offset),
               Op::Move { dst, src } => (dst, src, 0),
               _ => return None,
            };
            let at = frame_of(&states[before], base).filter(|_| base == ix.isa.sp())?;
            Some((reg, at.wrapping_add(offset)))
         });
         (0..32)
            .filter_map(|reg| Some((reg, frame_of(regs, reg)?)))
            .chain(taken)
            .filter(|&(reg, _)| reg != ix.isa.sp())
            .collect::<Vec<_>>()
      })
      .collect::<Vec<_>>();
   let follow = |seeds: &[Vec<flow::Held>]| {
      let mut holders = Vec::with_capacity(steps.len());
      let followed = flow::follow_seeds(ix.isa, steps, seeds, |_, held| {
         holders.push(held.to_vec());
      });
      (followed, holders)
   };
   let inside = known
      .iter()
      .map(|held| {
         held
            .iter()
            .filter(|(_, at)| range.contains(at))
            .copied()
            .collect()
      })
      .collect::<Vec<_>>();
   let (true, mut holders) = follow(&inside) else {
      return None;
   };
   let (_, anywhere) = follow(&known);
   for (held, more) in holders.iter_mut().zip(anywhere) {
      held.extend(more);
   }
   Some(holders)
}

/// Whether `step` writes any of the 24 bytes of the `Vec` at frame offset
/// `local`, or hands a call or tail jump a pointer into them. `may` is what
/// [`frame_holders`] has for it.
#[cfg(desktop_locators)]
fn touches_local(
   ix: &Index<'_>,
   steps: &[Step],
   step: &Step,
   regs: &crate::index::flow::Regs,
   may: &[flow::Held],
   local: isize,
) -> bool {
   touches_frame(ix, steps, step, regs, may, &(local..local + 24))
}

/// Whether `step` writes any of the frame bytes `vec`, or hands a call or
/// tail jump a pointer into them, on any path. `may` is what
/// [`frame_holders`] has for it.
#[cfg(desktop_locators)]
fn touches_frame(
   ix: &Index<'_>,
   steps: &[Step],
   step: &Step,
   regs: &crate::index::flow::Regs,
   may: &[flow::Held],
   vec: &std::ops::Range<isize>,
) -> bool {
   let frame = |reg: Reg| frame_of(regs, reg);
   let any_at = |reg: Reg| {
      let may = may.iter().filter(move |held| held.0 == reg);
      frame(reg).into_iter().chain(may.map(|held| held.1))
   };
   let inside = |reg: Reg| any_at(reg).any(|at| vec.contains(&at));
   if hands_off(steps, step) {
      return call_regs(ix).any(inside);
   }
   // An address in them stored anywhere can reach a call on the stack.
   let escapes = match step.op {
      Op::Store {
         value: Value::Reg(value),
         ..
      } => inside(value),
      Op::StorePair { values, .. } => values.into_iter().any(inside),
      _ => false,
   };
   if escapes {
      return true;
   }
   let overlaps = |span: std::ops::Range<isize>| span.start < vec.end && vec.start < span.end;
   match store_span(ix, step, Some(regs)) {
      Some(span) => {
         any_at(span.base).any(|at| {
            let start = at + span.offset;
            overlaps(start..start.saturating_add(isize::try_from(span.len).unwrap_or(isize::MAX)))
         })
      },
      None if step.op == Op::Other => {
         written(ix, step, &frame).is_some_and(overlaps)
            || may.iter().any(|&(held, at)| {
               written(ix, step, &|reg| if reg == held { Some(at) } else { frame(reg) })
                  .is_some_and(overlaps)
            })
      },
      None => false,
   }
}

/// `states` with every word reloaded from a frame slot that holds the return
/// slot, as builds that save it across calls reload it, standing for the
/// return slot itself. A slot counts only when the return slot is all that
/// is ever stored there, and every path into the body stores it first.
#[cfg(desktop_locators)]
fn unspill_slot(ix: &Index<'_>, steps: &[Step], states: &mut [crate::index::flow::Regs]) {
   use crate::{
      index::flow::Val,
      locate::ARG,
   };
   let save = |step: &Step, regs: &crate::index::flow::Regs| {
      match step.op {
         Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size: 8,
         } if arg_offset(regs[usize::from(value)]) == Some(0) => {
            frame_of(regs, base).map(|at| at + offset)
         },
         _ => None,
      }
   };
   // Up to the first branch, every path runs every step.
   let straight = steps
      .iter()
      .position(|step| flow::jumps_away(step) || matches!(step.op, Op::Branch(_) | Op::Jump(_)))
      .unwrap_or(steps.len());
   let saved = steps[..straight]
      .iter()
      .zip(&*states)
      .filter_map(|(step, regs)| save(step, regs))
      .collect::<HashSet<_>>()
      .into_iter()
      .filter(|&at| {
         let word = at..at + 8;
         frame_holders(ix, steps, states, &word).is_some_and(|may| {
            steps.iter().zip(&*states).zip(&may).all(|((step, regs), may)| {
               save(step, regs) == Some(at) || !touches_frame(ix, steps, step, regs, may, &word)
            })
         })
      })
      .collect::<HashSet<_>>();
   if saved.is_empty() {
      return;
   }
   for val in states.iter_mut().flatten() {
      if let Val::Spilled { slot, bias } = *val
         && saved.contains(&slot)
      {
         *val = Val::Stack(ARG + bias);
      }
   }
}

/// For each of `steps`, [`seeded_steps`] with `arg`, a bit for each register
/// that may hold what `arg` came with or an address in it before the step, on
/// any path. `None` when it can't be followed.
#[cfg(desktop_locators)]
pub(super) fn arg_holders(ix: &Index<'_>, steps: &[Step], arg: Reg) -> Option<Vec<u32>> {
   let mut holders = Vec::with_capacity(steps.len());
   flow::follow_any(ix.isa, steps, arg, |_, held| {
      let regs = (0..32).filter(|&reg| !held(reg).is_empty());
      holders.push(regs.fold(0, |regs, reg| regs | 1 << reg));
   })
   .then_some(holders)
}

/// For each of `steps`, whether it is a call or tail jump that can get a value
/// `tracked` picks out, by the index of a step and a register before it, as a
/// stack argument.
#[cfg(desktop_locators)]
pub(super) fn stack_handed(
   ix: &Index<'_>,
   steps: &[Step],
   states: &[crate::index::flow::Regs],
   tracked: impl Fn(usize, Reg) -> bool,
) -> Vec<bool> {
   // The words the branches to each step carry there, and those a jump
   // through a register or a table may carry to any.
   let mut carried = HashMap::<usize, Vec<isize>>::new();
   let mut anywhere = Vec::new();
   loop {
      let mut learned = false;
      // Each frame word that has held such a value. Steps run in address
      // order across branches, so a write on one arm doesn't clear a word the
      // other arm stored; a call can also leave the words it is handed as
      // they were.
      let mut stored = Vec::new();
      let handed = steps
         .iter()
         .zip(states)
         .enumerate()
         .map(|(index, (step, regs))| {
            add_words(&mut stored, &anywhere);
            if let Some(words) = carried.get(&step.at) {
               add_words(&mut stored, words);
            }
            if flow::jumps_away(step) {
               learned |= add_words(&mut anywhere, &stored);
            } else if let Op::Branch(target) | Op::Jump(target) = step.op {
               learned |= add_words(carried.entry(target).or_default(), &stored);
            }
            if hands_off_or_leaves(steps, step) {
               passes_on_stack(ix, steps, step, regs, &stored)
            } else {
               track_stores(ix, step, regs, &mut stored, |reg| tracked(index, reg));
               false
            }
         })
         .collect();
      // Only a jump back carries words to a step already passed.
      if !learned {
         return handed;
      }
   }
}

/// Adds those of `new` that `words` lacks, and tells whether there were any.
#[cfg(desktop_locators)]
fn add_words(words: &mut Vec<isize>, new: &[isize]) -> bool {
   let before = words.len();
   for word in new {
      if !words.contains(word) {
         words.push(*word);
      }
   }
   words.len() != before
}

/// `stored`, the frame words that have held the value of a register `tracked`
/// picks out, after `step` writes the frame. Words stay in it once there, so a write
/// that only some paths make can't hide one.
#[cfg(desktop_locators)]
fn track_stores(
   ix: &Index<'_>,
   step: &Step,
   regs: &crate::index::flow::Regs,
   stored: &mut Vec<isize>,
   tracked: impl Fn(Reg) -> bool,
) {
   if let Some(pushed) = pushed(ix, step) {
      let Some(at) = frame_of(regs, ix.isa.sp()).map(|sp| sp - 8) else {
         return;
      };
      let holds = match pushed {
         Pushed::Reg(value) => tracked(value),
         Pushed::Mem { base, offset } => {
            frame_of(regs, base).is_some_and(|word| stored.contains(&(word + offset)))
         },
         Pushed::Unknown => true,
      };
      if holds {
         stored.push(at);
      }
      return;
   }
   let (values, base, offset) = match step.op {
      Op::Store {
         value: Value::Reg(value),
         base,
         offset,
         size: 8,
      } => ([Some(value), None], base, offset),
      Op::StorePair {
         values: [first, second],
         base,
         offset,
         size: 8,
      } => ([Some(first), Some(second)], base, offset),
      _ => return,
   };
   let Some(at) = frame_of(regs, base).map(|at| at + offset) else {
      return;
   };
   for (word, value) in values.into_iter().enumerate() {
      let Some(value) = value else {
         continue;
      };
      if tracked(value) {
         stored.push(at + 8 * isize::try_from(word).unwrap_or(0));
      }
   }
}

/// What an x86 `push` puts below the stack pointer.
#[cfg(desktop_locators)]
enum Pushed {
   Reg(Reg),
   /// The 8 bytes at `base + offset`.
   Mem {
      base:   Reg,
      offset: isize,
   },
   /// A value this can't name.
   Unknown,
}

/// What `step` pushes, when it is an x86 `push` of anything but an
/// immediate. A 16-bit push names nothing.
#[cfg(desktop_locators)]
fn pushed(ix: &Index<'_>, step: &Step) -> Option<Pushed> {
   use iced_x86::OpKind;
   // A seeded step has no bytes and carries the first step's mnemonic.
   if step.len == 0
      || !matches!(
         step.native,
         crate::index::Native::X86(iced_x86::Mnemonic::Push)
      )
   {
      return None;
   }
   let Some(insn) = super::http::x86_insn(ix.image, step) else {
      return Some(Pushed::Unknown);
   };
   let named = match insn.op0_kind() {
      OpKind::Register => {
         let reg = insn.op0_register();
         reg.is_gpr64()
            .then(|| Reg::try_from(reg.number()).ok())
            .flatten()
            .map(Pushed::Reg)
      },
      OpKind::Memory => {
         super::memory_operand(&insn)
            .filter(|&(_, _, size)| size == 8)
            .map(|(base, offset, _)| Pushed::Mem { base, offset })
      },
      OpKind::Immediate8
      | OpKind::Immediate8to64
      | OpKind::Immediate16
      | OpKind::Immediate32to64 => return None,
      _ => None,
   };
   Some(named.unwrap_or(Pushed::Unknown))
}

/// Whether the call or tail jump `step` in `body` can get one of the frame
/// words `stored` as a stack argument: one its callee reads, or any when the
/// callee isn't known.
#[cfg(desktop_locators)]
fn passes_on_stack(
   ix: &Index<'_>,
   body: &[Step],
   step: &Step,
   regs: &crate::index::flow::Regs,
   stored: &[isize],
) -> bool {
   if stored.is_empty() {
      return false;
   }
   let Some(sp) = frame_of(regs, ix.isa.sp()) else {
      return true;
   };
   // Stack arguments are counted from the callee's entry, past the return
   // address an x86 call pushes; a tail jump pushes none.
   let pushed = match ix.isa {
      crate::index::Isa::X86_64 { .. } if flow::calls(step) => 8,
      _ => 0,
   };
   let read = match step.op {
      Op::Call(callee) => Some(callee),
      Op::Jump(callee) if hands_off(body, step) => Some(callee),
      _ => None,
   }
   .and_then(|callee| ix.func(callee).ok())
   .and_then(|func| stack_reads(ix, &func, 3));
   stored.iter().any(|&at| {
      crate::locate::stack_arg(ix, at - sp + pushed)
         .is_some_and(|arg| read.is_none_or(|read| arg < read))
   })
}

/// How many stack arguments `func` reads, counting those it hands on unread
/// to the functions it tail calls, `depth` deep. `None` past that, or when
/// it jumps through a register or memory.
#[cfg(desktop_locators)]
fn stack_reads(ix: &Index<'_>, func: &Func<'_>, depth: u8) -> Option<usize> {
   let steps = func.flat_steps();
   let mut reads = crate::locate::stack_arity(ix, func)
      .unwrap_or(0)
      .max(stack_reads_in_place(ix, func)?);
   for step in &steps {
      if flow::calls(step) || !hands_off_or_leaves(&steps, step) {
         continue;
      }
      let (Op::Jump(target), Some(depth)) = (step.op, depth.checked_sub(1)) else {
         return None;
      };
      reads = reads.max(stack_reads(ix, &ix.func(target).ok()?, depth)?);
   }
   Some(reads)
}

/// How many stack arguments `func` reads through any x86 instruction that
/// takes memory, where [`crate::locate::stack_arity`] counts the loads that
/// start on an argument: also `push [rsp + 0x10]`, `add rax, [rsp + 0x10]`,
/// a compare, or a load of part of one. Any part of an argument counts as all
/// of it, and so does a write over it, which a hook has to have a place for.
/// `None` when one that isn't only a write indexes off the stack, which can
/// reach any. An argument whose address is taken counts as read, since
/// whatever gets the address can read it.
#[cfg(desktop_locators)]
pub(super) fn stack_reads_in_place(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
   stack_reads_where(ix, func, |_| false)
}

/// [`stack_reads_in_place`] where an indexed read off a slot `local` answers
/// for stays in the function's own frame. Slots count from `sp` at entry.
#[cfg(desktop_locators)]
pub(super) fn stack_reads_where(
   ix: &Index<'_>,
   func: &Func<'_>,
   local: impl Fn(isize) -> bool,
) -> Option<usize> {
   use iced_x86::{
      InstructionInfoFactory,
      OpAccess,
      OpKind,
   };

   use crate::index::flow::Val;
   let width = isize::try_from(ix.image.pointer_width).ok()?;
   let steps = crate::locate::framed_steps(func);
   let mut reads = Some(0);
   let mut info = InstructionInfoFactory::new();
   flow::walk(ix.isa, &steps, |_, step, vals| {
      if !matches!(step.native, crate::index::Native::X86(_)) {
         return;
      }
      let Some(insn) = crate::locate::http::x86_insn(ix.image, step) else {
         return;
      };
      for op in 0..insn.op_count() {
         if insn.op_kind(op) != OpKind::Memory {
            continue;
         }
         let base = insn.memory_base();
         let at = base
            .is_gpr64()
            .then(|| Reg::try_from(base.number()).ok())
            .flatten()
            .map(|reg| vals[usize::from(reg)]);
         let access = info.info(&insn).op_access(op);
         // An address alone reads nothing here, but one inside an argument
         // lets whatever it goes to read that argument.
         if access == OpAccess::NoMemAccess {
            if let Some(Val::Stack(at)) = at
               && insn.memory_index() == iced_x86::Register::None
               && let Ok(disp) = isize::try_from(insn.memory_displacement64().cast_signed())
            {
               let start = at + disp;
               reads = reads.map(|reads| {
                  (start - width + 1..=start)
                     .filter_map(|at| crate::locate::stack_arg(ix, at))
                     .fold(reads, |reads, arg| reads.max(arg + 1))
               });
            }
            continue;
         }
         if let Some(Val::Stack(at)) = at
            && insn.memory_index() != iced_x86::Register::None
         {
            let inside = isize::try_from(insn.memory_displacement64().cast_signed())
               .is_ok_and(|disp| local(at + disp));
            if !inside && !matches!(access, OpAccess::Write | OpAccess::CondWrite) {
               reads = None;
            }
            continue;
         }
         let (Some(Val::Stack(at)), Ok(disp), Ok(len)) = (
            at,
            isize::try_from(insn.memory_displacement64().cast_signed()),
            isize::try_from(insn.memory_size().size().max(1)),
         ) else {
            continue;
         };
         // Each slot from the one holding the first byte to the last byte's.
         let start = at + disp;
         reads = reads.map(|reads| {
            (start - width + 1..start + len)
               .filter_map(|at| crate::locate::stack_arg(ix, at))
               .fold(reads, |reads, arg| reads.max(arg + 1))
         });
      }
   });
   reads
}

/// A call or tail jump the return slot reaches.
#[cfg(desktop_locators)]
#[derive(Clone, Copy)]
struct SlotCall {
   at:      usize,
   /// The callee to check as the fill, when this is a direct call.
   callee:  Option<usize>,
   /// Whether the callee gets the slot in its own return slot register, and
   /// in no other its checks would miss a write through.
   in_sret: bool,
}

/// The one call `steps` hand their own return slot to, in any argument, when
/// that callee fills it with the `Vec<MenuItem>` `appends`, a push and the
/// `grow_one` it inlines as, append to: it writes nothing outside the `Vec`'s
/// three words, and those words are the local `Vec` it hands them, copied
/// over word for word after the last push.
#[cfg(desktop_locators)]
fn menu_vec_fill(
   ix: &Index<'_>,
   steps: &[Step],
   appends: &[usize],
   layout: GrowLayout,
) -> Found<usize> {
   use crate::locate::ARG;
   let sret = ix.isa.sret();
   // Where the return slot register holds the slot itself.
   let mut kept = HashSet::new();
   flow::follow(ix.isa, steps, sret, |step, holds| {
      if holds(sret) {
         kept.insert(step.at);
      }
   });
   // Each call or tail jump the slot or an address in it may reach on some
   // path, in any argument.
   let mut handed = Vec::new();
   let settled = flow::follow_any(ix.isa, steps, sret, |step, held| {
      let mut slots = call_regs(ix).filter(|&reg| !held(reg).is_empty()).peekable();
      if hands_off_or_leaves(steps, step) && slots.peek().is_some() {
         let callee = match step.op {
            Op::Call(callee) => Some(callee),
            _ => None,
         };
         handed.push(SlotCall {
            at: step.at,
            callee,
            in_sret: slots.all(|reg| reg == sret)
               && held(sret) == [0]
               && kept.contains(&step.at),
         });
      }
   });
   let lost = || "the search result menu moves its return slot on where it can't be followed".to_owned();
   if !settled {
      return Err(lost());
   }
   // And each that gets an address inside it, such as `out + 8`, or the
   // slot or an address in it on the stack.
   let seeded = seeded_steps(ix, steps.to_vec(), &[(sret, 0)]);
   let states = regs_of(ix, &seeded);
   let holders = arg_holders(ix, &seeded, sret).ok_or_else(lost)?;
   let on_stack = stack_handed(ix, &seeded, &states, |index, reg| {
      holders[index] & 1 << reg != 0 || arg_offset(states[index][usize::from(reg)]).is_some()
   });
   for ((step, regs), on_stack) in seeded.iter().zip(&states).zip(on_stack) {
      if hands_off_or_leaves(&seeded, step)
         && (on_stack
            || call_regs(ix)
               .any(|reg| matches!(regs[usize::from(reg)], Val::Stack(at) if at > ARG)))
      {
         let call = SlotCall {
            at:      step.at,
            callee:  None,
            in_sret: false,
         };
         match handed.iter_mut().find(|handed| handed.at == step.at) {
            Some(found) => *found = call,
            None => handed.push(call),
         }
      }
   }
   let fill = |callee: usize| {
      ix.func(callee).is_ok_and(|func| {
         past_vec(&slot_stores(ix, &func.flat_steps(), sret)).is_none()
            && returns_pushed_local(ix, &func, appends, layout)
      })
   };
   // Any other call could write the slot after the fill, so there is none.
   let [
      SlotCall {
         at,
         callee: Some(callee),
         in_sret,
      },
   ] = handed[..]
   else {
      let sites = handed
         .iter()
         .map(|call| format!("{:#x}", call.at))
         .collect::<Vec<_>>();
      return Err(format!(
         "the search result menu's return slot reaches {} calls or tail jumps, not one fill: {}",
         handed.len(),
         sites.join(", ")
      ));
   };
   // The callee checks read the slot from its return slot register.
   if !in_sret {
      return Err(format!(
         "{callee:#x}, the one call the search result menu hands its return slot, gets it in \
          another register than its own return slot"
      ));
   }
   // A path that returns without it leaves the slot unwritten.
   if !every_return_runs(steps, at) {
      return Err(format!(
         "the search result menu can return without its fill call at {at:#x}"
      ));
   }
   if fill(callee) {
      Ok(callee)
   } else {
      Err(format!(
         "{callee:#x}, the one call the search result menu hands its return slot, does not fill \
          it with the Vec<MenuItem> its push appends to"
      ))
   }
}

/// Whether every path through `body`, the function's steps, from its start
/// to a return or a jump out runs the step at `at` first. A path that
/// reaches a jump through a register or a table first doesn't, since where
/// it lands isn't decoded, and neither does a branch out of `body` or a step
/// falling off its end.
#[cfg(desktop_locators)]
fn every_return_runs(body: &[Step], at: usize) -> bool {
   use iced_x86::Mnemonic;
   let index = body
      .iter()
      .enumerate()
      .map(|(index, step)| (step.at, index))
      .collect::<HashMap<_, _>>();
   let mut seen = vec![false; body.len()];
   let mut todo = vec![0];
   while let Some(next) = todo.pop() {
      let step = &body[next];
      if step.at == at || std::mem::replace(&mut seen[next], true) {
         continue;
      }
      if step.op == Op::Ret || flow::jumps_away(step) {
         return false;
      }
      if let Op::Branch(target) | Op::Jump(target) = step.op {
         match index.get(&target) {
            Some(&target) => todo.push(target),
            None => return false,
         }
      }
      // A trap ends the path; LLVM puts one after each call that can't return.
      let ends = matches!(step.op, Op::Jump(_))
         || matches!(
            step.native,
            crate::index::Native::X86(Mnemonic::Ud2 | Mnemonic::Int3)
         );
      if !ends {
         match index.get(&(step.at + usize::from(step.len))) {
            Some(&after) => todo.push(after),
            None => return false,
         }
      }
   }
   true
}

/// The search result menu's `Vec<MenuItem>` push: the one it calls three
/// times or more at the message menu's stride, once the `MenuItem::Action`
/// constructors it calls decode to the message menu's layout.
#[cfg(desktop_locators)]
fn search_push(ix: &Index<'_>, func: &Func<'_>, chat: &MessageMenu) -> Found<VecPush> {
   let calls = func.calls();
   // Search has its own push and constructor copies, so match their layout.
   let cores = action_cores(ix, calls.clone());
   let same = |core: &MenuLayout| {
      (
         core.props,
         core.props_size,
         core.action_tag,
         core.on_click,
         core.on_click_tag,
      ) == (
         chat.layout.props,
         chat.layout.props_size,
         chat.layout.action_tag,
         chat.layout.on_click,
         chat.layout.on_click_tag,
      )
   };
   let agree = cores.iter().filter(|core| same(&core.layout)).count();
   if agree < 2 || 2 * agree <= cores.len() {
      return Err(format!(
         "{agree} of the {} MenuItem constructors the search result menu calls decode to the \
          message menu's layout",
         cores.len()
      ));
   }
   let mut counts = HashMap::<usize, usize>::new();
   for &callee in &calls {
      *counts.entry(callee).or_default() += 1;
   }
   let mut pushes = counts
      .into_iter()
      .filter(|&(_, count)| count >= 3)
      .filter_map(|(callee, _)| VecPush::decode(ix, callee).ok())
      .filter(|push| push.size() == chat.layout.size)
      .filter(|&push| matches!(push, VecPush::Inline { .. }) || writes_vec(ix, push.callee()))
      .collect::<Vec<_>>();
   pushes.sort_unstable_by_key(|push| push.callee());
   one("the search result menu's MenuItem push", &pushes)
}

/// Whether `push` stores to the `Vec` in its first argument. Dropping one
/// hands its item size to the free the way a push does to a copy, but steps no
/// `len`.
#[cfg(desktop_locators)]
fn writes_vec(ix: &Index<'_>, push: usize) -> bool {
   let (Some(raw), Ok(func)) = (ix.isa.arg(0), ix.func(push)) else {
      return false;
   };
   let steps = seeded_steps(ix, func.flat_steps(), &[(raw, 0)]);
   let states = regs_of(ix, &steps);
   steps.iter().zip(&states).any(|(step, regs)| {
      store_span(ix, step, Some(regs))
         .is_some_and(|span| arg_offset(regs[usize::from(span.base)]).is_some())
   })
}

/// Checks that `push` appends to a `Vec` laid out `[cap, ptr, len]`, the
/// order the detour reads it in, and returns its `grow_one`.
#[cfg(desktop_locators)]
fn push_layout(ix: &Index<'_>, build: &Func<'_>, push: VecPush) -> Found<usize> {
   match push {
      VecPush::Inline { grow, .. } => {
         let grows = build
            .flat_steps()
            .iter()
            .filter(|step| matches!(step.op, Op::Call(target) if build.through_outlined(target) == Some(grow)))
            .count();
         let sites = crate::locate::vec_push::inline_sites(ix, build, grow).len();
         if sites == 0 || sites != grows {
            return Err(format!(
               "inlined push: {sites} of its {grows} MenuItem pushes step len at the Vec's third \
                word"
            ));
         }
         Ok(grow)
      },
      VecPush::Function { push, size } => pushed_layout(ix, push, size),
   }
}

/// [`push_layout`] of an outlined `push` of `size`-byte items.
#[cfg(desktop_locators)]
fn pushed_layout(ix: &Index<'_>, push: usize, size: usize) -> Found<usize> {
   use crate::locate::ARG;
   let raw = ix.isa.arg(0).ok_or("ISA has no first argument register")?;
   let steps = seeded_steps(ix, ix.func(push)?.flat_steps(), &[(raw, 0)]);
   let states = regs_of(ix, &steps);
   let len = Val::Spilled {
      slot: ARG + 16,
      bias: 1,
   };
   // A register two paths merge in may hold the Vec on one only.
   let holders = arg_holders(ix, &steps, raw)
      .ok_or_else(|| format!("push {push:#x} moves its Vec on where it can't be followed"))?;
   let on_stack = stack_handed(ix, &steps, &states, |index, reg| {
      holders[index] & 1 << reg != 0
         || arg_offset(states[index][usize::from(reg)]).is_some()
   });
   let (mut stepped, mut handed) = (false, None);
   for (((step, regs), held), on_stack) in
      steps.iter().zip(&states).zip(&holders).zip(on_stack)
   {
      let vec = |reg: Reg| arg_offset(regs[usize::from(reg)]);
      let only_may = |reg: Reg| held & 1 << reg != 0 && vec(reg).is_none();
      if on_stack {
         return Err(format!(
            "push {push:#x} hands its Vec to {:#x} on the stack",
            step.at
         ));
      }
      if hands_off_or_leaves(&steps, step) {
         let grows = matches!(step.op, Op::Call(target)
            if VecPush::decode(ix, target).is_ok_and(|grow| grow == VecPush::Inline { grow: target, size }));
         let maybe = call_regs(ix).any(only_may);
         let taken = call_regs(ix).any(|reg| vec(reg).is_some());
         if maybe || taken && (!grows || vec(raw) != Some(0)) {
            return Err(format!(
               "push {push:#x} hands its Vec to {:#x}, not to a grow_one",
               step.at
            ));
         }
         // Past the check, a grow that took the Vec took it first.
         if taken && let Op::Call(target) = step.op {
            if handed.is_some_and(|grow| grow != target) {
               return Err(format!("push {push:#x} hands its Vec to two grow_ones"));
            }
            handed = Some(target);
         }
         continue;
      }
      let steps_len = matches!(step.op, Op::Store {
         value: Value::Reg(value),
         size: 8,
         ..
      } if regs[usize::from(value)] == len);
      let writes = match store_span(ix, step, Some(regs)) {
         Some(span) if only_may(span.base) => Some((0, usize::MAX)),
         Some(span) => vec(span.base).map(|at| (at + span.offset, span.len)),
         None
            if step.op == Op::Other
               && written(ix, step, &|reg| {
                  vec(reg).or_else(|| only_may(reg).then_some(0))
               })
               .is_some() =>
         {
            Some((0, usize::MAX))
         },
         None => None,
      };
      match writes {
         Some((16, 8)) if steps_len => stepped = true,
         Some((at, bytes)) => {
            return Err(format!(
               "push {push:#x} writes {bytes} bytes at {at:+#x} of its Vec at {:#x}, not \
                only len at +0x10",
               step.at
            ));
         },
         None => {},
      }
   }
   // The grow_one reads cap from the first word, which with len at the
   // third leaves ptr the second.
   let Some(grow) = handed else {
      return Err(format!("push {push:#x} hands its Vec to no grow_one"));
   };
   if stepped {
      Ok(grow)
   } else {
      Err(format!(
         "push {push:#x} stores no len + 1 at +0x10 of its Vec"
      ))
   }
}

/// The first step in `steps` that [`Op`] leaves as [`Op::Other`] and that can
/// write the return slot in `out`, such as `movq [rcx], xmm0`: through a copy
/// of `out`, a reload of one, or an address derived from it, on any path. The
/// first step of all when the slot is moved on too often to follow.
#[cfg(desktop_locators)]
fn unknown_slot_write(ix: &Index<'_>, steps: &[Step], out: Reg) -> Option<usize> {
   let mut found = None;
   let steps = seeded_steps(ix, steps.to_vec(), &[]);
   let settled = flow::follow_any(ix.isa, &steps, out, |step, held| {
      if found.is_none()
         && step.op == Op::Other
         && written(ix, step, &|reg| held(reg).first().copied()).is_some()
      {
         found = Some(step.at);
      }
   });
   if !settled {
      found = steps.first().map(|step| step.at);
   }
   let seeded = seeded_steps(ix, steps, &[(out, 0)]);
   let states = regs_of(ix, &seeded);
   let derived = seeded.iter().zip(&states).find_map(|(step, regs)| {
      let slot = |reg: Reg| arg_offset(regs[usize::from(reg)]);
      (step.op == Op::Other && written(ix, step, &slot).is_some()).then_some(step.at)
   });
   match (found, derived) {
      (Some(first), Some(second)) => Some(first.min(second)),
      (first, second) => first.or(second),
   }
}

/// [`SearchResultMenu`], from the one function that panics in
/// `nav/menus/message_search.rs` and loads the Mark Unread and Copy Message
/// Link label keys.
///
/// - One call site, so no shared helper is hooked, and no argument past the
///   eight the detour forwards.
/// - Its return slot holds a `Vec<MenuItem>` of the message menu's layout,
///   filled only from the local its push appends to, so rows can append to it.
/// - Its message is the `Message` the serializer reads `id` and `channel_id`
///   from.
#[cfg(desktop_locators)]
pub fn search_result_menu(ix: &Index<'_>, chat: &MessageMenu) -> Found<SearchResultMenu> {
   if !matches!(ix.isa, crate::index::Isa::X86_64 { .. }) {
      return Err("the search result menu is x86-64 only".to_owned());
   }
   let message = ix
      .isa
      .slot_arg(0)
      .ok_or("ISA has no first argument register")?;
   let out = ix.isa.slot().ok_or("ISA has no return slot")?;
   let func = ix
      .source("nav/menus/message_search.rs")
      .and(&ix.literal(b"MARK_UNREAD"))
      .and(&ix.literal(b"COPY_MESSAGE_LINK"))
      .one("the search result menu builder")?;
   let build = func.start;
   // Two sites in one caller are one caller, but both would run the detour.
   let sites = ix.call_sites(build).len();
   if sites != SEARCH_CALLERS {
      return Err(format!(
         "the search result menu builder has {sites} call sites, not {SEARCH_CALLERS}"
      ));
   }
   crate::locate::hookable(ix, build)?;
   crate::locate::passes_on(ix, &func, 8)?;
   Abi::sret(&[Ptr]).check(ix, "the search result menu", build)?;

   let push = search_push(ix, &func, chat)?;
   let grow =
      push_layout(ix, &func, push).map_err(|err| format!("the search result menu's {err}"))?;
   // Rows append with the message menu's push, so its Vec must be laid out
   // the same. An inlined one is written the way the detour reads the Vec.
   let chat_grow = match chat.vec_push {
      VecPush::Function { .. } => {
         push_layout(ix, &func, chat.vec_push).map_err(|err| format!("the message menu's {err}"))?
      },
      VecPush::Inline { grow, .. } => grow,
   };
   // And grow it as the search result menu's own push does.
   let layouts = [grow, chat_grow].map(|grow| crate::locate::vec_push::grow_one_layout(ix, grow));
   let layout = match layouts {
      [Some(layout), Some(chat)] if layout == chat && layout.size == push.size() => layout,
      _ => {
         return Err(format!(
            "the search result menu's grow_one {grow:#x} grows by {:?}, the message menu's \
             {chat_grow:#x} by {:?}, its push by {:#x}-byte items",
            layouts[0],
            layouts[1],
            push.size()
         ));
      },
   };

   let steps = func.flat_steps();
   // The fill call writes the whole `Vec`; the builder itself writes none of
   // it, so nothing can replace a word of it afterwards.
   if let Some(write) = slot_stores(ix, &steps, out).first() {
      return Err(format!(
         "the search result menu {build:#x} stores {} bytes at {:+#x} of its return slot itself",
         write.len, write.offset
      ));
   }
   if let Some(at) = unknown_slot_write(ix, &steps, out) {
      return Err(format!(
         "the search result menu {build:#x} can write its return slot at {at:#x} itself"
      ));
   }
   // A fill can inline the push the builder calls, as a call of its grow.
   let mut appends = vec![push.callee()];
   if grow != push.callee() {
      appends.push(grow);
   }
   menu_vec_fill(ix, &steps, &appends, layout)?;

   let channel_offset = chat.message_channel_offset;
   // Read off Discord's own serializer, so neither is guessed from where the
   // builder loads.
   let ids = crate::locate::message::message_ids(ix)?;
   if ids.channel_id != channel_offset {
      return Err(format!(
         "Message serializes channel_id at +{:#x}, the message menu reads +{channel_offset:#x}",
         ids.channel_id
      ));
   }
   let message_id_offset = ids.id;
   let head = &steps[..steps.len().min(SEARCH_HEAD)];
   let mut read = HashSet::new();
   flow::follow(ix.isa, head, message, |step, holds| {
      if let Op::Load {
         base,
         offset,
         size: 8,
         ..
      } = step.op
         && holds(base)
         && let Ok(offset) = usize::try_from(offset)
      {
         read.insert(offset);
      }
   });
   for (name, at) in [("channel id", channel_offset), ("id", message_id_offset)] {
      if !read.contains(&at) {
         return Err(format!(
            "the search result menu {build:#x} reads no message {name} at +{at:#x}"
         ));
      }
   }
   Ok(SearchResultMenu {
      build,
      message_id_offset,
      channel_id_offset: channel_offset,
      item_align: layout.align,
   })
}

/// The alignment of the items each target menu's own push appends.
///
/// `None` for the menus that push the message menu's `MenuItem` rather than
/// items of their own ([`TargetMenu::items`]). A menu's error leaves the
/// others theirs.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TargetAligns {
   pub user:     Found<Option<usize>>,
   pub channel:  Found<Option<usize>>,
   pub group_dm: Found<Option<usize>>,
   pub guild:    Found<Option<usize>>,
}

/// [`TargetAligns`] for `menus`. A menu with items of its own whose push
/// doesn't decode is an error, so the runtime never guesses its alignment.
#[cfg(desktop_locators)]
#[must_use]
pub fn target_aligns(ix: &Index<'_>, menus: &TargetMenus) -> TargetAligns {
   let align = |what: &str, menu: &Found<TargetMenu>| {
      let Some(items) = menu.as_ref().ok().and_then(|menu| menu.items) else {
         return Ok(None);
      };
      push_align(ix, items.push)
         .map(Some)
         .map_err(|err| format!("the {what} menu's items: {err}"))
   };
   TargetAligns {
      user:     align("person", &menus.user),
      channel:  align("channel", &menus.channel),
      group_dm: align("group dm", &menus.group_dm),
      guild:    align("server", &menus.guild),
   }
}

/// The alignment of the items `push` appends: the one its `grow_one` grows
/// the `Vec` with, for items of the push's size.
#[cfg(desktop_locators)]
pub fn push_align(ix: &Index<'_>, push: VecPush) -> Found<usize> {
   let grows = match push {
      VecPush::Inline { grow, .. } => vec![grow],
      VecPush::Function { push, .. } => ix.func(push)?.calls(),
   };
   let mut aligns = grows
      .into_iter()
      .filter_map(|grow| crate::locate::vec_push::grow_one_layout(ix, grow))
      .filter(|layout| layout.size == push.size())
      .map(|layout| layout.align)
      .collect::<Vec<_>>();
   aligns.sort_unstable();
   aligns.dedup();
   let what = format!("the alignment push {:#x} grows by", push.callee());
   one(&what, &aligns)
}

/// Mana's icon names in id order: a `MenuItem`'s icon is the index of its
/// name in this list.
///
/// The icon table pairs each name with `icons/<Name>.svg`, and the ids are
/// the names sorted, which Discord's own menu icons (`Copy` 0x99, `Id` 0x15b,
/// `Link` 0x177, `Trash` 0x280 on 2026-11 builds) confirm. Linux builds share
/// 46 of the paths with other strings outside the table's run, so every path
/// in the image counts.
#[cfg(desktop_locators)]
pub fn icon_names(image: &Image<'_>) -> Found<Vec<String>> {
   /// The longest name read.
   const NAME: usize = 128;
   let mut names = image
      .find_bytes_iter(b"icons/")
      .filter_map(|at| {
         let rest = image.read(at + 6, NAME)?;
         let end = rest.iter().position(|byte| !byte.is_ascii_alphanumeric())?;
         // `Name.secondary.svg` is a second layer of `Name`, with no id.
         (end > 0 && rest[end..].starts_with(b".svg"))
            .then(|| String::from_utf8_lossy(&rest[..end]).into_owned())
      })
      .collect::<Vec<_>>();
   names.sort_unstable();
   names.dedup();
   let has = |name: &str| {
      names
         .binary_search_by(|probe| probe.as_str().cmp(name))
         .is_ok()
   };
   if names.len() < 100 || !["Copy", "Id", "Link", "Trash"].into_iter().all(has) {
      return Err(format!("icon table holds {} names", names.len()));
   }
   Ok(names)
}

/// Where `MessageContextMenu`'s input says what inside the message the menu
/// opened on: a link, a piece of media, an attachment.
///
/// Discord builds the
/// image and link rows ("Copy Image", "Copy Link") from these in the same
/// builder as the message rows, so the image and link menus are the message
/// menu with one of them set.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageExtras {
   /// `Option` of a link: the word here is `u64::MAX` for none, else the
   /// link's `&str` (pointer, length) sits 8 bytes on and its kind byte
   /// 0x18 bytes on.
   pub link:               isize,
   /// `Option` of the media under the pointer, `u64::MAX - 1` for none.
   pub media:              isize,
   /// `Option<&Attachment>`, null for none.
   pub attachment:         isize,
   /// In the attachment, its URL `String`'s length, with the pointer 8
   /// bytes before it.
   pub attachment_url_len: isize,
   /// In the attachment, its `u32` kind; Discord offers no URL for kinds 2
   /// and 3.
   pub attachment_kind:    isize,
}

/// The one offset `found` holds, or why there is not exactly one.
#[cfg(desktop_locators)]
fn single(mut found: Vec<isize>, what: &str) -> Found<isize> {
   found.sort_unstable();
   found.dedup();
   match found[..] {
      [offset] => Ok(offset),
      [] => Err(format!("no {what}")),
      _ => Err(format!("{} candidates for {what}: {found:x?}", found.len())),
   }
}

/// How many integer arguments the ISA passes in registers, the index of the
/// first one on the stack.
#[cfg(desktop_locators)]
fn first_stack_arg(ix: &Index<'_>) -> usize {
   (0..16).take_while(|&n| ix.isa.arg(n).is_some()).count()
}

/// [`MessageExtras`] in the message menu builder `build`, from the `Option`
/// tests it runs on its input:
///
/// the link's against `u64::MAX` right before it
/// reads the link's kind byte, the media's against `u64::MAX - 1`, and the
/// attachment pointer handed with the link to the callee that turns either
/// into the URL "Copy Link" copies.
#[cfg(desktop_locators)]
pub fn message_extras(ix: &Index<'_>, build: usize) -> Found<MessageExtras> {
   const NEAR: usize = 16;
   const FIELDS: std::ops::Range<isize> = 0..0x400;
   if !matches!(ix.isa, crate::index::Isa::X86_64 { win64: true }) {
      return Err("message menu extras are Windows x86-64 only".to_owned());
   }
   let input = ix.isa.slot_arg(0).ok_or("ISA has no input register")?;
   let sp = ix.isa.sp();
   let steps = ix.func(build)?.flat_steps();
   let mut cmps = Vec::new();
   let mut loads = Vec::new();
   let mut index = 0;
   flow::follow(ix.isa, &steps, input, |step, holds| {
      let at = index;
      index += 1;
      match step.op {
         Op::CmpMem {
            base,
            offset,
            size: 8,
            value,
         } if holds(base) && FIELDS.contains(&offset) => cmps.push((at, offset, value)),
         Op::Load {
            reg,
            base,
            offset,
            size,
         } if holds(base) && FIELDS.contains(&offset) => loads.push((at, reg, offset, size)),
         _ => {},
      }
   });

   let media = single(
      cmps
         .iter()
         .filter(|&&(_, _, value)| value == u64::MAX - 1)
         .map(|&(_, offset, _)| offset)
         .collect(),
      "media option test",
   )?;
   let links: Vec<(usize, isize)> = cmps
      .iter()
      .filter(|&&(_, _, value)| value == u64::MAX)
      .filter(|&&(at, offset, _)| {
         loads.iter().any(|&(load, _, field, size)| {
            size == 1 && field == offset + 0x18 && load > at && load <= at + NEAR
         })
      })
      .map(|&(at, offset, _)| (at, offset))
      .collect();
   let link = single(links.iter().map(|&(_, offset)| offset).collect(), "link option test")?;

   let mut attachments = Vec::new();
   for &(at, offset) in links.iter().filter(|&&(_, offset)| offset == link) {
      for &(load, reg, field, size) in &loads {
         if size != 8 || load <= at || load > at + NEAR || (offset..offset + 0x20).contains(&field) {
            continue;
         }
         let after = &steps[load + 1..steps.len().min(load + 1 + NEAR)];
         let Some(store) = after.iter().position(|step| {
            matches!(step.op, Op::Store { value: Value::Reg(value), base, .. } if value == reg && base == sp)
         }) else {
            continue;
         };
         let Some(callee) = after[store..].iter().find_map(|step| {
            match step.op {
               Op::Call(callee) => Some(callee),
               _ => None,
            }
         }) else {
            continue;
         };
         if let Some((kind, len)) = attachment_url(ix, callee) {
            attachments.push((field, kind, len));
         }
      }
   }
   attachments.sort_unstable();
   attachments.dedup();
   let [(attachment, attachment_kind, attachment_url_len)] = attachments[..] else {
      return Err(format!(
         "{} candidates for the attachment beside the link",
         attachments.len()
      ));
   };
   Ok(MessageExtras {
      link,
      media,
      attachment,
      attachment_url_len,
      attachment_kind,
   })
}

/// `(kind, url_len)` in the attachment the link callee `func` takes as its
/// first stack argument: it reads the `u32` kind, then tests the URL's length
/// against zero and takes the `String`'s address 0x10 bytes before it to
/// clone it.
#[cfg(desktop_locators)]
fn attachment_url(ix: &Index<'_>, func: usize) -> Option<(isize, isize)> {
   const HEAD: usize = 48;
   let func = ix.func(func).ok()?;
   let steps = crate::locate::framed_steps(&func);
   let steps = &steps[..steps.len().min(HEAD)];
   let first = first_stack_arg(ix);
   let mut arg = None;
   flow::walk(ix.isa, steps, |at, step, vals| {
      if arg.is_none()
         && let Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } = step.op
         && let Val::Stack(slot) = vals[usize::from(base)]
         && crate::locate::stack_arg(ix, slot + offset) == Some(first)
      {
         arg = Some((at, reg));
      }
   });
   let (at, reg) = arg?;
   let mut kinds = Vec::new();
   let mut tested = Vec::new();
   let mut addressed = Vec::new();
   flow::follow(ix.isa, &steps[at + 1..], reg, |step, holds| {
      match step.op {
         Op::Load {
            base,
            offset,
            size: 4,
            ..
         } if holds(base) => kinds.push(offset),
         Op::CmpMem {
            base,
            offset,
            size: 8,
            value: 0,
         } if holds(base) => tested.push(offset),
         Op::Offset { base, offset, .. } if holds(base) => addressed.push(offset),
         _ => {},
      }
   });
   let len = single(
      tested
         .into_iter()
         .filter(|&len| addressed.contains(&(len - 0x10)))
         .collect(),
      "attachment url",
   )
   .ok()?;
   let kind = single(kinds, "attachment kind").ok()?;
   Some((kind, len))
}

/// Where the user menu's options say which list it opened from, the
/// analytics location (`GuildVoiceUserContextMenu`, `GroupDMUserContextMenu`
/// ...) its caller passes as an `Option<&str>`.
#[cfg(desktop_locators)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserLocation {
   /// Which integer argument points to the options.
   pub arg:    usize,
   /// The location's pointer in the options, null for none, with its length
   /// 8 bytes on.
   pub offset: isize,
}

/// The analytics locations the user menu names itself after.
#[cfg(desktop_locators)]
pub const USER_LOCATIONS: [&str; 7] = [
   "GuildUserContextMenu",
   "GuildChannelUserContextMenu",
   "GroupDMUserContextMenu",
   "GuildVoiceUserContextMenu",
   "ThreadUserContextMenu",
   "DMUserContextMenu",
   "ContextMenu",
];

/// [`UserLocation`] in the user menu builder `build`.
///
/// The options field whose word lands in the frame slot the builder fills with
/// one of [`USER_LOCATIONS`] when the caller left it out. 101966 keeps the name
/// in a register until the paths meet, so the slot of its length tells there.
#[cfg(desktop_locators)]
#[expect(clippy::too_many_lines, reason = "one pass over each instruction kind")]
pub fn user_location(ix: &Index<'_>, build: usize) -> Found<UserLocation> {
   if !matches!(ix.isa, crate::index::Isa::X86_64 { win64: true }) {
      return Err("the user menu location is Windows x86-64 only".to_owned());
   }
   let literals: HashSet<usize> = USER_LOCATIONS[..USER_LOCATIONS.len() - 1]
      .iter()
      .flat_map(|name| ix.text(name.as_bytes()))
      .collect();
   if literals.is_empty() {
      return Err("no user menu location names".to_owned());
   }
   let func = ix.func(build)?;
   let steps = crate::locate::framed_steps(&func);
   let first = first_stack_arg(ix);
   let mut options = 0_u32;
   let mut field = [None::<isize>; 32];
   let mut addr = [None::<usize>; 32];
   let mut read = HashSet::new();
   let mut slot_fields = HashMap::<(Reg, isize), HashSet<isize>>::new();
   let mut slot_names = HashMap::<(Reg, isize), HashSet<usize>>::new();
   let mut length = [None::<u64>; 32];
   let mut slot_lengths = HashMap::<(Reg, isize), HashSet<u64>>::new();
   flow::walk(ix.isa, &steps, |_, step, vals| {
      let (from_options, from_arg) = match step.op {
         Op::Load {
            base,
            offset,
            size: 8,
            ..
         } => {
            let arg = match vals[usize::from(base)] {
               Val::Stack(slot) => crate::locate::stack_arg(ix, slot + offset),
               _ => None,
            };
            (options & 1 << base != 0, arg == Some(first))
         },
         _ => (false, false),
      };
      let moved = match step.op {
         Op::Move { src, .. } => {
            Some((options & 1 << src != 0, field[usize::from(src)], addr[usize::from(src)]))
         },
         _ => None,
      };
      if let Op::Store {
         value: Value::Reg(value),
         base,
         offset,
         size: 8,
      } = step.op
      {
         if let Some(at) = field[usize::from(value)] {
            slot_fields.entry((base, offset)).or_default().insert(at);
         }
         if let Some(target) = addr[usize::from(value)]
            && literals.contains(&target)
         {
            slot_names.entry((base, offset)).or_default().insert(target);
         }
         if let Some(len) = length[usize::from(value)] {
            slot_lengths.entry((base, offset)).or_default().insert(len);
         }
      }
      for reg in 0..32_u8 {
         if step.writes & 1 << reg != 0 {
            options &= !(1 << reg);
            field[usize::from(reg)] = None;
            addr[usize::from(reg)] = None;
            length[usize::from(reg)] = None;
         }
      }
      match step.op {
         Op::Load { reg, offset, .. } if from_options => {
            read.insert(offset);
            field[usize::from(reg)] = Some(offset);
         },
         Op::Load { reg, .. } if from_arg => options |= 1 << reg,
         Op::Move { dst, .. } => {
            if let Some((held, at, target)) = moved {
               if held {
                  options |= 1 << dst;
               }
               field[usize::from(dst)] = at;
               addr[usize::from(dst)] = target;
            }
         },
         Op::Addr { reg, target } => addr[usize::from(reg)] = Some(target),
         Op::Imm { reg, value } => {
            length[usize::from(reg)] =
               USER_LOCATIONS.iter().any(|name| name.len() as u64 == value).then_some(value);
         },
         _ => {},
      }
   });
   let by_name = single(
      slot_fields
         .iter()
         .filter(|(slot, _)| slot_names.get(slot).is_some_and(|names| names.len() >= 2))
         .flat_map(|(_, fields)| fields.iter().copied())
         .filter(|at| read.contains(&(at + 8)))
         .collect(),
      "user menu location field",
   );
   let offset = by_name.or_else(|err| {
      single(
         slot_fields
            .iter()
            .filter(|(slot, _)| slot_lengths.get(slot).is_some_and(|lengths| lengths.len() >= 3))
            .flat_map(|(_, fields)| fields.iter().map(|at| at - 8))
            .filter(|at| read.contains(at))
            .collect(),
         "user menu location length",
      )
      .map_err(|other| format!("{err}; {other}"))
   })?;
   Ok(UserLocation { arg: first, offset })
}

#[cfg(all(test, desktop_locators))]
mod tests {
   use phoenix_hook::image::{
      Format,
      FunctionStarts,
   };

   use super::{
      SlotWrite,
      agreed,
      every_return_runs,
      extends_vec,
      menu_vec_fill,
      past_vec,
      push_align,
      push_layout,
      returns_pushed_local,
      rewrites_local,
      slot_stores,
      store_span,
      stores_indexed,
      unknown_slot_write,
      writes_vec,
   };
   use crate::{
      index::{
         Index,
         Isa,
         Op,
         flow::Val,
         op,
         test_image::{
            BASE,
            image,
         },
      },
      locate::{
         regs_of,
         vec_push::{
            self,
            VecPush,
         },
      },
   };

   const SYSV: Isa = Isa::X86_64 { win64: false };
   /// `lea rdi, [rsp + 0x20]`, the local `Vec` the push gets.
   const LEA_LOCAL: [u8; 5] = [0x48, 0x8D, 0x7C, 0x24, 0x20];
   /// `call` the next instruction, standing in for the push.
   const CALL_NEXT: [u8; 5] = [0xE8, 0, 0, 0, 0];
   /// The item size the fixtures' `Vec`s hold.
   const ITEM: usize = 0x210;
   /// How the fixtures' `grow_one` and `reserve` grow their `Vec`s.
   const LAYOUT: vec_push::GrowLayout = vec_push::GrowLayout {
      size:  ITEM,
      align: 8,
   };
   /// Bytes between the functions [`functions`] lays out.
   const STRIDE: usize = 0x40;

   /// `call` from `at` to `target`.
   fn call(at: usize, target: usize) -> Vec<u8> {
      let rel = i32::try_from(target.cast_signed() - (at + 5).cast_signed()).expect("a near call");
      [&[0xE8][..], &rel.to_le_bytes()].concat()
   }

   /// An image of one function per part, each [`STRIDE`] bytes past the last,
   /// with their starts listed. A part gets its own address.
   fn functions(parts: &[&dyn Fn(usize) -> Vec<u8>]) -> phoenix_hook::image::Image<'static> {
      let mut code = Vec::new();
      for (index, part) in parts.iter().enumerate() {
         let mut bytes = part(BASE + index * STRIDE);
         assert!(bytes.len() <= STRIDE, "part {index} is too long");
         bytes.resize(STRIDE, 0xCC);
         code.extend(bytes);
      }
      let starts = code.len();
      code.push(1);
      code.extend(std::iter::repeat_n(
         u8::try_from(STRIDE).expect("a small stride"),
         parts.len() - 1,
      ));
      code.push(0);
      let mut image = image(Format::MachO, code);
      image.function_starts = Some(FunctionStarts::new(
         BASE + starts,
         parts.len() + 1,
         BASE - 1,
      ));
      image
   }

   /// Whether `steps`, after a push of the local at `rsp + 0x20`, rewrite it.
   fn rewrites_in(ix: &Index<'_>, steps: &[crate::index::Step]) -> bool {
      let states = regs_of(ix, steps);
      let push = steps
         .iter()
         .find_map(|step| {
            match step.op {
               Op::Call(target) => Some(target),
               _ => None,
            }
         })
         .expect("a push");
      let Val::Stack(local) = states[1][7] else {
         panic!("rdi holds no frame address at the push");
      };
      rewrites_local(ix, steps, &states, steps.len(), &[push], local, LAYOUT)
   }

   /// Whether `tail`, after a push of the local at `rsp + 0x20`, rewrites it.
   fn rewrites(tail: &[u8]) -> bool {
      let code = [&LEA_LOCAL[..], &CALL_NEXT, tail].concat();
      let image = image(Format::Elf, code);
      let end = BASE + image.segments[0].bytes.len();
      let ix = Index::new(&image, SYSV);
      rewrites_in(&ix, &op::decode(&image, SYSV, BASE, end))
   }

   /// `mov rdx, rsi; mov rsi, [rdi + 0x10]; mov ecx, 8; mov r8d, ITEM`:
   /// `Vec::reserve`'s arguments to `grow(vec, len, additional, 8, ITEM)`.
   const RESERVE_HEAD: [u8; 18] = [
      0x48, 0x89, 0xF2, 0x48, 0x8B, 0x77, 0x10, 0xB9, 8, 0, 0, 0, 0x41, 0xB8, 0x10, 0x02, 0, 0,
   ];

   /// `Vec::reserve` of [`ITEM`]-byte items, calling the grow at `grow_at`.
   fn reserve(grow_at: usize) -> impl Fn(usize) -> Vec<u8> {
      move |at| {
         [
            &RESERVE_HEAD[..],
            &call(at + RESERVE_HEAD.len(), grow_at),
            &[0xC3],
         ]
         .concat()
      }
   }

   /// `RawVec::grow_one` of [`ITEM`]-byte items: `grow(vec, cap, 1, 8,
   /// ITEM)`, the grow at `grow_at`.
   fn grow_one(grow_at: usize) -> impl Fn(usize) -> Vec<u8> {
      move |at| {
         // mov rsi, [rdi]; mov edx, 1; mov ecx, 8; mov r8d, ITEM
         let head = [
            0x48, 0x8B, 0x37, 0xBA, 1, 0, 0, 0, 0xB9, 8, 0, 0, 0, 0x41, 0xB8, 0x10, 0x02, 0, 0,
         ];
         [&head[..], &call(at + head.len(), grow_at), &[0xC3]].concat()
      }
   }

   fn ret(_: usize) -> Vec<u8> {
      vec![0xC3]
   }

   /// The generic grow, which goes on to allocate: `call` itself; `ret`.
   fn grow(at: usize) -> Vec<u8> {
      [&call(at, at)[..], &[0xC3]].concat()
   }

   /// Whether a fill whose last call after the push hands the local to an
   /// `extend` that reserves, then stores `len + 1` at `+stored`, rewrites it.
   fn rewrites_by_extend(stored: u8) -> bool {
      let ext = BASE + STRIDE;
      let fill = |at: usize| {
         [
            &LEA_LOCAL[..],
            &CALL_NEXT,
            &LEA_LOCAL,
            &call(at + 15, ext),
            &[0xC3],
         ]
         .concat()
      };
      let image = functions(&[
         &fill,
         &extend(stored, BASE + 2 * STRIDE),
         &reserve(BASE + 3 * STRIDE),
         &grow,
      ]);
      let ix = Index::new(&image, SYSV);
      rewrites_in(&ix, &op::decode(&image, SYSV, BASE, BASE + 21))
   }

   /// An `extend` that reserves through `reserve`, then stores `len + 1` at
   /// `+stored`.
   fn extend(stored: u8, reserve: usize) -> impl Fn(usize) -> Vec<u8> {
      move |at| {
         // push rbx; mov rbx, rdi; mov esi, 1
         let head = [0x53, 0x48, 0x89, 0xFB, 0xBE, 1, 0, 0, 0];
         // mov rax, [rbx + 0x10]; add rax, 1; mov [rbx + stored], rax; pop rbx;
         // ret
         let tail = [
            0x48, 0x8B, 0x43, 0x10, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x89, 0x43, stored, 0x5B, 0xC3,
         ];
         [&head[..], &call(at + head.len(), reserve), &tail].concat()
      }
   }

   /// `mov [rbx + 0x10], rax`, a fill copying len to its return slot.
   const STORE_LEN: [u8; 4] = [0x48, 0x89, 0x43, 0x10];

   /// Whether a fill that pushes the local at `rsp + 0x20`, extends it, and
   /// copies cap and ptr to its return slot `before` the extend or after it,
   /// then len after it with `store_len`, returns the pushed local.
   fn returns_across_extend(before: bool, store_len: &[u8]) -> bool {
      // mov rax, [rsp + 0x20]; mov [rbx], rax; mov rax, [rsp + 0x28];
      // mov [rbx + 8], rax
      let head = [
         0x48, 0x8B, 0x44, 0x24, 0x20, 0x48, 0x89, 0x03, 0x48, 0x8B, 0x44, 0x24, 0x28, 0x48, 0x89,
         0x43, 0x08,
      ];
      let fill = |at: usize| {
         // push rbx; mov rbx, rdi; lea rdi, [rsp + 0x20]; call the push
         let start = [&[0x53, 0x48, 0x89, 0xFB][..], &LEA_LOCAL].concat();
         let pushed = [&start[..], &call(at + start.len(), BASE + 2 * STRIDE)].concat();
         let early = if before { &head[..] } else { &[] };
         let extended = [&pushed[..], early, &LEA_LOCAL].concat();
         let late = if before { &[][..] } else { &head[..] };
         // mov rax, [rsp + 0x30]; store_len; mov rax, rbx; pop rbx; ret
         let tail = [
            &[0x48, 0x8B, 0x44, 0x24, 0x30][..],
            store_len,
            &[0x48, 0x89, 0xD8, 0x5B, 0xC3],
         ]
         .concat();
         [
            &extended[..],
            &call(at + extended.len(), BASE + STRIDE),
            late,
            &tail,
         ]
         .concat()
      };
      let image = functions(&[
         &fill,
         &extend(0x10, BASE + 3 * STRIDE),
         &ret,
         &reserve(BASE + 4 * STRIDE),
         &grow,
      ]);
      let ix = Index::new(&image, SYSV);
      let func = ix.func(BASE).expect("a function");
      returns_pushed_local(&ix, &func, &[BASE + 2 * STRIDE], LAYOUT)
   }

   #[test]
   fn a_separators_tag_outweighs_a_stray_one() {
      let mut tags = vec![4; 20];
      assert_eq!(agreed(&tags), Some(4));
      tags.push(6);
      assert_eq!(agreed(&tags), Some(4));
      tags.push(6);
      assert_eq!(agreed(&tags), None);
      assert_eq!(agreed(&[4; 3]), None);
      assert_eq!(agreed(&[]), None);
   }

   #[test]
   fn words_copied_before_an_extend_are_not_its_vec() {
      assert!(returns_across_extend(false, &STORE_LEN));
      assert!(!returns_across_extend(true, &STORE_LEN));
   }

   #[test]
   fn an_indexed_store_is_no_copy_of_len() {
      // mov [rbx + rcx + 0x10], rax: the index moves it off `+0x10`.
      assert!(!returns_across_extend(false, &[0x48, 0x89, 0x44, 0x0B, 0x10]));
      // mov [rdi + rcx*8 + 0x10], rax; ret: a builder's write at no known
      // offset of its slot.
      let image = image(Format::Elf, vec![0x48, 0x89, 0x44, 0xCF, 0x10, 0xC3]);
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, BASE + 6);
      assert_eq!(slot_stores(&ix, &steps, 7), []);
      assert_eq!(unknown_slot_write(&ix, &steps, 7), Some(BASE));
   }

   /// Whether a fill whose first arm runs `arm` and jumps past the push of
   /// the local at `rsp + 0x20` rewrites the local.
   fn rewrites_past(arm: &[u8]) -> bool {
      // test al, al; jne push; arm; jmp past; push: lea rdi, [rsp + 0x20];
      // call push; past: nop
      let skip = u8::try_from(arm.len() + 2).expect("a short arm");
      let code = [
         &[0x84, 0xC0, 0x75, skip][..],
         arm,
         &[0xEB, 0x0A],
         &LEA_LOCAL,
         &CALL_NEXT,
         &[0x90],
      ]
      .concat();
      let image = image(Format::Elf, code);
      let end = BASE + image.segments[0].bytes.len();
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, end);
      let states = regs_of(&ix, &steps);
      let at = steps.len() - 3;
      let Val::Stack(local) = states[at + 1][7] else {
         panic!("rdi holds no frame address at the push");
      };
      let Op::Call(push) = steps[at + 1].op else {
         panic!("no push after the lea");
      };
      rewrites_local(&ix, &steps, &states, steps.len(), &[push], local, LAYOUT)
   }

   /// Whether what follows a push of the local at `rsp + 0x20` rewrites it by
   /// handing a helper `rbx`, `lea rbx, [rsp + taken]` on one path and
   /// `lea rbx, [rsp + 0x60]` on the other.
   fn rewrites_by_merged(taken: u8) -> bool {
      let tail = [
         // test al, al; jne other; lea rbx, [rsp + taken]; jmp both
         &[0x84, 0xC0, 0x75, 0x07, 0x48, 0x8D, 0x5C, 0x24, taken, 0xEB, 0x05][..],
         // other: lea rbx, [rsp + 0x60]; both: mov rdi, rbx; call helper
         &[0x48, 0x8D, 0x5C, 0x24, 0x60, 0x48, 0x89, 0xDF],
         &CALL_NEXT,
      ]
      .concat();
      rewrites(&tail)
   }

   #[test]
   fn a_register_that_may_hold_the_vec_can_rewrite_it() {
      assert!(rewrites_by_merged(0x20));
      assert!(!rewrites_by_merged(0x40));
      // The same store through rbx: mov qword ptr [rbx + 0x10], 0.
      let store = |taken: u8| {
         rewrites(&[
            0x84, 0xC0, 0x75, 0x07, 0x48, 0x8D, 0x5C, 0x24, taken, 0xEB, 0x05, 0x48, 0x8D, 0x5C,
            0x24, 0x60, 0x48, 0xC7, 0x43, 0x10, 0, 0, 0, 0,
         ])
      };
      assert!(store(0x20));
      assert!(!store(0x40));
   }

   #[test]
   fn an_address_moved_into_the_vec_after_a_join_can_rewrite_it() {
      // test al, al; jne other; lea rbx, [rsp + one]; jmp both; other: lea
      // rbx, [rsp + other]; both: add rbx, moved; mov qword ptr [rbx], 0
      let store = |one: u8, other: u8, moved: u8| {
         rewrites(&[
            0x84, 0xC0, 0x75, 0x07, 0x48, 0x8D, 0x5C, 0x24, one, 0xEB, 0x05, 0x48, 0x8D, 0x5C,
            0x24, other, 0x48, 0x83, 0xC3, moved, 0x48, 0xC7, 0x03, 0, 0, 0, 0,
         ])
      };
      assert!(store(0x10, 0x18, 0x10));
      // From either arm alone.
      assert!(store(0x10, 0x60, 0x10));
      assert!(store(0x60, 0x10, 0x10));
      assert!(!store(0x10, 0x18, 0x40));
   }

   #[test]
   fn an_extend_hands_no_helper_what_may_be_its_vec() {
      // push rbx; mov rbx, rdi; mov esi, 1; call reserve; test al, al;
      // jne both; mov rcx, rbx; both: mov rdi, rcx; call helper; the len step
      let extends = |moved: [u8; 3]| {
         let extend = |at: usize| {
            let head = [0x53, 0x48, 0x89, 0xFB, 0xBE, 1, 0, 0, 0];
            let merge = [&[0x84, 0xC0, 0x75, 0x03][..], &moved, &[0x48, 0x89, 0xCF]].concat();
            let helper = at + head.len() + 5 + merge.len();
            [
               &head[..],
               &call(at + head.len(), BASE + STRIDE),
               &merge,
               &call(helper, BASE + 3 * STRIDE),
               &[
                  0x48, 0x8B, 0x43, 0x10, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x89, 0x43, 0x10, 0x5B,
                  0xC3,
               ],
            ]
            .concat()
         };
         let image = functions(&[&extend, &reserve(BASE + 2 * STRIDE), &grow, &ret]);
         extends_vec(&Index::new(&image, SYSV), BASE, LAYOUT)
      };
      // mov rcx, rbx
      assert!(!extends([0x48, 0x89, 0xD9]));
      // mov rcx, rax
      assert!(extends([0x48, 0x89, 0xC1]));
   }

   #[test]
   fn a_drop_of_the_vec_is_no_push() {
      // mov rax, [rdi + 0x10]; add rax, 1; mov [rdi + 0x10], rax; ret
      let push = |_: usize| {
         vec![
            0x48, 0x8B, 0x47, 0x10, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x89, 0x47, 0x10, 0xC3,
         ]
      };
      // mov esi, 8; mov edx, ITEM; jmp free
      let drop = |at: usize| {
         [
            &[0xBE, 8, 0, 0, 0, 0xBA, 0x10, 0x02, 0, 0][..],
            &jump(at + 10, BASE + 2 * STRIDE),
         ]
         .concat()
      };
      let image = functions(&[&push, &drop, &ret]);
      let ix = Index::new(&image, SYSV);
      assert!(writes_vec(&ix, BASE));
      assert!(!writes_vec(&ix, BASE + STRIDE));
   }

   #[test]
   fn an_arm_filling_the_local_past_the_push_returns_another_vec() {
      // mov qword ptr [rsp + 0x30], 0: another Vec's length.
      assert!(rewrites_past(&[0x48, 0xC7, 0x44, 0x24, 0x30, 0, 0, 0, 0]));
      // mov rcx, rdi: a skip that leaves the local as it was.
      assert!(!rewrites_past(&[0x48, 0x89, 0xF9]));
   }

   /// Whether an inlined push's `grow_one` of the local at `rsp + 0x20`,
   /// followed by `tail`, rewrites the local.
   fn rewrites_inline(tail: &[u8]) -> bool {
      let fill = |at: usize| {
         let grow = [&LEA_LOCAL[..], &call(at + LEA_LOCAL.len(), BASE + STRIDE)].concat();
         [&grow[..], tail, &[0xC3]].concat()
      };
      let image = functions(&[&fill, &grow_one(BASE + 2 * STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      let end = BASE + 2 * LEA_LOCAL.len() + tail.len() + 1;
      rewrites_in(&ix, &op::decode(&image, SYSV, BASE, end))
   }

   #[test]
   fn an_inlined_push_stepping_len_keeps_the_local() {
      // mov rax, [rsp + 0x30]; add rax, 1; mov [rsp + 0x30], rax
      assert!(!rewrites_inline(&[
         0x48, 0x8B, 0x44, 0x24, 0x30, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x89, 0x44, 0x24, 0x30,
      ]));
      // mov qword ptr [rsp + 0x30], 0
      let zero = [0x48, 0xC7, 0x44, 0x24, 0x30, 0, 0, 0, 0];
      assert!(rewrites_inline(&zero));
   }

   /// `jmp` from `at` to `target`.
   fn jump(at: usize, target: usize) -> Vec<u8> {
      let rel = i32::try_from(target.cast_signed() - (at + 5).cast_signed()).expect("a near jump");
      [&[0xE9][..], &rel.to_le_bytes()].concat()
   }

   #[test]
   fn a_reserve_may_tail_jump_to_its_grow() {
      let reserve = |at: usize| {
         [
            &RESERVE_HEAD[..],
            &jump(at + RESERVE_HEAD.len(), BASE + STRIDE),
         ]
         .concat()
      };
      let image = functions(&[&reserve, &grow]);
      let ix = Index::new(&image, SYSV);
      assert_eq!(vec_push::reserve(&ix, BASE), Some(LAYOUT));
   }

   #[test]
   fn a_fill_may_inline_the_push_through_its_grow() {
      let push = BASE + STRIDE;
      let grow_at = BASE + 2 * STRIDE;
      let fill = |at: usize| {
         // push rbx; mov rbx, rdi; lea rdi, [rsp + 0x20]; call the grow
         let start = [&[0x53, 0x48, 0x89, 0xFB][..], &LEA_LOCAL].concat();
         let grown = [&start[..], &call(at + start.len(), grow_at)].concat();
         // mov rax, [rsp + 0x30]; add rax, 1; mov [rsp + 0x30], rax;
         // mov rax, [rsp + 0x20]; mov [rbx], rax; mov rax, [rsp + 0x28];
         // mov [rbx + 8], rax; mov rax, [rsp + 0x30]; mov [rbx + 0x10], rax;
         // mov rax, rbx; pop rbx; ret
         let tail = [
            0x48, 0x8B, 0x44, 0x24, 0x30, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x89, 0x44, 0x24, 0x30,
            0x48, 0x8B, 0x44, 0x24, 0x20, 0x48, 0x89, 0x03, 0x48, 0x8B, 0x44, 0x24, 0x28, 0x48,
            0x89, 0x43, 0x08, 0x48, 0x8B, 0x44, 0x24, 0x30, 0x48, 0x89, 0x43, 0x10, 0x48, 0x89,
            0xD8, 0x5B, 0xC3,
         ];
         [&grown[..], &tail].concat()
      };
      // push rbx; mov rbx, rdi; call the grow; pop rbx; ret
      let pusher = |at: usize| {
         [&[0x53, 0x48, 0x89, 0xFB][..], &call(at + 4, grow_at), &[
            0x5B, 0xC3,
         ]]
         .concat()
      };
      let image = functions(&[&fill, &pusher, &grow_one(BASE + 3 * STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      let func = ix.func(BASE).expect("a function");
      assert!(returns_pushed_local(&ix, &func, &[push, grow_at], LAYOUT));
      assert!(!returns_pushed_local(&ix, &func, &[push], LAYOUT));
   }

   /// Whether a fill that saves its return slot at `rsp - 0x10`, pushes the
   /// local, runs `between`, then reloads the slot and copies the local to
   /// it, returns the pushed local.
   fn returns_through_saved_slot(between: &[u8]) -> bool {
      returns_through_saved_slot_then(between, &[])
   }

   /// [`returns_through_saved_slot`] with `after` between the copy and the
   /// return.
   fn returns_through_saved_slot_then(between: &[u8], after: &[u8]) -> bool {
      let fill = |at: usize| {
         // mov [rsp - 0x10], rdi; lea rdi, [rsp + 0x20]; call the push
         let start = [&[0x48, 0x89, 0x7C, 0x24, 0xF0][..], &LEA_LOCAL].concat();
         let pushed = [&start[..], &call(at + start.len(), BASE + STRIDE)].concat();
         // mov rax, [rsp - 0x10]; mov rcx, [rsp + 0x20]; mov [rax], rcx;
         // mov rcx, [rsp + 0x28]; mov [rax + 8], rcx; mov rcx, [rsp + 0x30];
         // mov [rax + 0x10], rcx; ret
         let copy = [
            0x48, 0x8B, 0x44, 0x24, 0xF0, 0x48, 0x8B, 0x4C, 0x24, 0x20, 0x48, 0x89, 0x08, 0x48,
            0x8B, 0x4C, 0x24, 0x28, 0x48, 0x89, 0x48, 0x08, 0x48, 0x8B, 0x4C, 0x24, 0x30, 0x48,
            0x89, 0x48, 0x10,
         ];
         [&pushed[..], between, &copy, after, &[0xC3]].concat()
      };
      let image = functions(&[&fill, &ret]);
      let ix = Index::new(&image, SYSV);
      let func = ix.func(BASE).expect("a function");
      returns_pushed_local(&ix, &func, &[BASE + STRIDE], LAYOUT)
   }

   #[test]
   fn a_return_slot_reloaded_from_its_save_is_the_slot() {
      assert!(returns_through_saved_slot(&[]));
      // mov [rsp - 0x10], rsi
      assert!(!returns_through_saved_slot(&[0x48, 0x89, 0x74, 0x24, 0xF0]));
      // test esi, esi; je over it; jmp rax: a jump table could land partway
      // into the copy.
      assert!(!returns_through_saved_slot(&[
         0x85, 0xF6, 0x74, 0x02, 0xFF, 0xE0
      ]));
   }

   #[test]
   fn a_slot_handed_on_down_one_arm_is_handed_on() {
      // `reload`; je over the lea; lea rdi, [rsp + `local`]; call
      let merged = |local: u8, reload: &[u8]| {
         let arms = [reload, &[0x74, 0x05, 0x48, 0x8D, 0x7C, 0x24, local]].concat();
         returns_through_saved_slot(&[&arms[..], &[0xE8, 0, 0, 0, 0]].concat())
      };
      // mov rdi, [rsp - 0x10]
      assert!(!merged(0x60, &[0x48, 0x8B, 0x7C, 0x24, 0xF0]));
      // lea rdi, [rsp + 0x50] instead of the slot
      assert!(merged(0x60, &[0x48, 0x8D, 0x7C, 0x24, 0x50]));
   }

   #[test]
   fn a_store_through_what_may_be_the_slot_rewrites_it() {
      // `reload`; je over the lea; lea rdx, [rsp + 0x60]; the copies; mov
      // [rdx + 8], rcx
      let stores = |reload: &[u8]| {
         let arms = [reload, &[0x74, 0x05, 0x48, 0x8D, 0x54, 0x24, 0x60]].concat();
         returns_through_saved_slot_then(&arms, &[0x48, 0x89, 0x4A, 0x08])
      };
      // lea rdx, [rsp + 0x50] on the other arm: never the slot
      assert!(stores(&[0x48, 0x8D, 0x54, 0x24, 0x50]));
      // mov rdx, [rsp - 0x10]
      assert!(!stores(&[0x48, 0x8B, 0x54, 0x24, 0xF0]));
   }

   #[test]
   fn a_branch_straight_to_the_return_skips_the_copies() {
      // test esi, esi; jne to the copies' first step, then past them all to
      // the ret
      assert!(returns_through_saved_slot(&[0x85, 0xF6, 0x75, 0x00]));
      assert!(!returns_through_saved_slot(&[0x85, 0xF6, 0x75, 0x1F]));
   }

   /// What [`push_layout`] makes of a push that loads `len`, grows through
   /// `grow_one` and stores `len + 1` at `+stored`.
   fn push_stores(stored: u8) -> Result<usize, String> {
      push_with(&[], &[], stored)
   }

   /// [`push_stores`] running `before` ahead of the grow and `after` past it,
   /// with the `Vec` in rbx.
   fn push_with(before: &[u8], after: &[u8], stored: u8) -> Result<usize, String> {
      push_sized(before, after, stored, ITEM)
   }

   /// [`push_with`] for a push decoded as moving `size`-byte items.
   fn push_sized(before: &[u8], after: &[u8], stored: u8, size: usize) -> Result<usize, String> {
      let image = push_image(before, after, stored);
      let ix = Index::new(&image, SYSV);
      assert!(matches!(
         VecPush::decode(&ix, BASE + STRIDE),
         Ok(VecPush::Inline { size: ITEM, .. })
      ));
      let build = ix.func(BASE).expect("a function");
      push_layout(&ix, &build, VecPush::Function { push: BASE, size })
   }

   /// The push [`push_with`] checks, at `BASE`, its `grow_one` and grow.
   fn push_image(before: &[u8], after: &[u8], stored: u8) -> phoenix_hook::image::Image<'static> {
      let push = |at: usize| {
         // push rbx; push r12; mov rbx, rdi; mov r12, [rdi + 0x10]
         let head = [
            &[0x53, 0x41, 0x54, 0x48, 0x89, 0xFB, 0x4C, 0x8B, 0x67, 0x10][..],
            before,
         ]
         .concat();
         // inc r12; mov [rbx + stored], r12; pop r12; pop rbx; ret
         let tail = [
            0x49, 0xFF, 0xC4, 0x4C, 0x89, 0x63, stored, 0x41, 0x5C, 0x5B, 0xC3,
         ];
         [
            &head[..],
            &call(at + head.len(), BASE + STRIDE),
            after,
            &tail,
         ]
         .concat()
      };
      functions(&[&push, &grow_one(BASE + 2 * STRIDE), &grow])
   }

   #[test]
   fn a_rep_movs_writes_rcx_elements_or_an_unknown_length() {
      // mov ecx, 3; rep movsq; rep movsb; movsd xmm0, [rax]
      let code = vec![
         0xB9, 3, 0, 0, 0, 0xF3, 0x48, 0xA5, 0xF3, 0xA4, 0xF2, 0x0F, 0x10, 0x00,
      ];
      let image = image(Format::Elf, code);
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, BASE + 14);
      let states = regs_of(&ix, &steps);
      let len = |at: usize, known: bool| {
         store_span(&ix, &steps[at], known.then(|| &states[at])).map(|span| (span.base, span.len))
      };
      assert_eq!(len(1, true), Some((7, 24)));
      assert_eq!(len(1, false), Some((7, usize::MAX)));
      assert_eq!(len(2, false), Some((7, usize::MAX)));
      assert_eq!(len(3, true), None);
   }

   #[test]
   fn a_block_copy_into_the_return_slot_is_a_store() {
      // mov ecx, 8; rep movsb; ret
      let code = vec![0xB9, 8, 0, 0, 0, 0xF3, 0xA4, 0xC3];
      let image = image(Format::Elf, code);
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, BASE + 8);
      assert_eq!(slot_stores(&ix, &steps, 7), [SlotWrite {
         offset: 0,
         len:    8,
      }]);
      assert_eq!(past_vec(&slot_stores(&ix, &steps, 7)), None);
   }

   #[test]
   fn the_local_is_rewritten_by_a_copy_or_call_after_the_last_push() {
      // lea rdi, [rsp + 0x20]; mov ecx, 0x18; rep movsb; ret
      assert!(rewrites(&[
         0x48, 0x8D, 0x7C, 0x24, 0x20, 0xB9, 0x18, 0, 0, 0, 0xF3, 0xA4, 0xC3,
      ]));
      // lea rdi, [rsp + 0x20]; call next; ret
      assert!(rewrites(&[
         0x48, 0x8D, 0x7C, 0x24, 0x20, 0xE8, 0, 0, 0, 0, 0xC3,
      ]));
      // lea rdi, [rsp + 0x40]; mov ecx, 8; rep movsb; ret: past the local
      assert!(!rewrites(&[
         0x48, 0x8D, 0x7C, 0x24, 0x40, 0xB9, 8, 0, 0, 0, 0xF3, 0xA4, 0xC3,
      ]));
   }

   #[test]
   fn a_call_the_loop_could_jump_back_from_still_rewrites_the_local() {
      // lea rdi, [rsp + 0x20]; call next; test eax, eax; jne back to the
      // first push at 5; ret: the branch can fall through to the return.
      let tail = [
         0x48, 0x8D, 0x7C, 0x24, 0x20, 0xE8, 0, 0, 0, 0, 0x85, 0xC0, 0x75, 0xED, 0xC3,
      ];
      let code = [&LEA_LOCAL[..], &CALL_NEXT, &tail].concat();
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, end);
      assert!(steps.iter().any(|step| step.op == Op::Branch(BASE + 5)));
      assert!(rewrites_in(&ix, &steps));
   }

   #[test]
   fn a_branch_that_replaces_the_local_between_pushes_rewrites_it() {
      // test eax, eax; je over the first arm; first arm: mov qword
      // [rsp + `at`], 0; jmp to the ret; second arm: lea rdi, [rsp + 0x20];
      // call the push at 10 again; ret.
      let arms = |at: u8| {
         let tail = [
            0x85, 0xC0, 0x74, 0x0B, 0x48, 0xC7, 0x44, 0x24, at, 0, 0, 0, 0, 0xEB, 0x0A, 0x48, 0x8D,
            0x7C, 0x24, 0x20, 0xE8, 0xE7, 0xFF, 0xFF, 0xFF, 0xC3,
         ];
         rewrites(&tail)
      };
      assert!(arms(0x20));
      assert!(!arms(0x40));
   }

   #[test]
   fn a_loop_that_replaces_the_local_before_its_push_rewrites_it() {
      // mov qword [rsp + `at`], 0; lea rdi, [rsp + 0x20]; call next, the
      // push; test eax, eax; jne back to the start; ret.
      let looped = |at: u8| {
         let code = vec![
            0x48, 0xC7, 0x44, 0x24, at, 0, 0, 0, 0, 0x48, 0x8D, 0x7C, 0x24, 0x20, 0xE8, 0, 0, 0, 0,
            0x85, 0xC0, 0x75, 0xE9, 0xC3,
         ];
         let end = BASE + code.len();
         let image = image(Format::Elf, code);
         let ix = Index::new(&image, SYSV);
         let steps = op::decode(&image, SYSV, BASE, end);
         assert!(steps.iter().any(|step| step.op == Op::Branch(BASE)));
         let states = regs_of(&ix, &steps);
         let Val::Stack(local) = states[2][7] else {
            panic!("rdi holds no frame address at the push");
         };
         rewrites_local(
            &ix,
            &steps,
            &states,
            steps.len(),
            &[BASE + 19],
            local,
            LAYOUT,
         )
      };
      assert!(looped(0x20));
      assert!(!looped(0x40));
   }

   #[test]
   fn a_tail_jump_with_the_local_rewrites_it() {
      // lea rdi, [rsp + 0x20]; jmp out of the function
      assert!(rewrites(&[
         0x48, 0x8D, 0x7C, 0x24, 0x20, 0xE9, 0, 0x10, 0, 0,
      ]));
   }

   /// What [`menu_vec_fill`] makes of a builder made of `code`, with a `ret`
   /// right after it.
   fn fill(code: &[u8]) -> Result<usize, String> {
      let len = code.len();
      let build = |_: usize| code.to_vec();
      let image = functions(&[&build, &ret]);
      let ix = Index::new(&image, SYSV);
      menu_vec_fill(
         &ix,
         &op::decode(&image, SYSV, BASE, BASE + len),
         &[BASE],
         LAYOUT,
      )
   }

   #[test]
   fn a_fill_handed_the_slot_twice_is_no_fill() {
      let called = |head: &[u8]| {
         let code = [head, &call(BASE + head.len(), BASE + STRIDE), &[0xC3]].concat();
         fill(&code).expect_err("no fill")
      };
      let error = called(&[]);
      assert!(error.contains("does not fill"), "{error}");
      // mov rsi, rdi: the callee could write it through its second argument.
      let error = called(&[0x48, 0x89, 0xFE]);
      assert!(error.contains("another register than its own return slot"), "{error}");
      // test al, al; jz L; mov rsi, rdi; jmp J; L: lea rsi, [rsp + 0x20]; J:
      // it could on one of the paths only.
      let error = called(&[
         0x84, 0xC0, 0x74, 0x05, 0x48, 0x89, 0xFE, 0xEB, 0x05, 0x48, 0x8D, 0x74, 0x24, 0x20,
      ]);
      assert!(error.contains("another register than its own return slot"), "{error}");
   }

   #[test]
   fn a_return_slot_tail_jumped_with_is_no_fill() {
      // mov rsi, rdi; xor edi, edi; jmp to the next function
      let head = [0x48, 0x89, 0xFE, 0x31, 0xFF];
      let code = [&head[..], &jump(BASE + head.len(), BASE + STRIDE)].concat();
      let error = fill(&code).expect_err("a tail jump");
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
   }

   #[test]
   fn an_extend_that_only_steps_len_keeps_the_local() {
      assert!(!rewrites_by_extend(0x10));
      // The same extend storing over `ptr` instead.
      assert!(rewrites_by_extend(0x08));
   }

   #[test]
   fn a_push_proves_the_vec_layout_by_stepping_len_alone() {
      assert_eq!(push_stores(0x10), Ok(BASE + STRIDE));
      assert!(push_stores(0x08).is_err());
      assert!(push_sized(&[], &[], 0x10, 2 * ITEM).is_err());
   }

   #[test]
   fn a_push_grows_through_the_grow_one_it_hands_the_vec() {
      // xor edi, edi; call ret, a call that gets no Vec; mov rdi, rbx. The
      // push's head is 10 bytes from its start.
      let before = [&[0x31, 0xFF][..], &call(BASE + 12, BASE + 2 * STRIDE), &[
         0x48, 0x89, 0xDF,
      ]]
      .concat();
      assert_eq!(push_with(&before, &[], 0x10), Ok(BASE + STRIDE));
      // Its size comes from that grow_one, as the builder's push is found.
      let image = push_image(&before, &[], 0x10);
      let ix = Index::new(&image, SYSV);
      let push = VecPush::Function {
         push: BASE,
         size: ITEM,
      };
      assert_eq!(VecPush::decode(&ix, BASE), Ok(push));
      // mov rdi, rbx; call ret: a second callee with the Vec leaves no size.
      let both = [&[0x48, 0x89, 0xDF][..], &call(BASE + 13, BASE + 2 * STRIDE)].concat();
      let image = push_image(&both, &[], 0x10);
      assert!(VecPush::decode(&Index::new(&image, SYSV), BASE).is_err());
      let image = functions(&[&grow_one(BASE + STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      assert_eq!(vec_push::grow_one_layout(&ix, BASE), Some(LAYOUT));
      // A grow that only returns allocates nothing.
      let image = functions(&[&grow_one(BASE + STRIDE), &ret]);
      let ix = Index::new(&image, SYSV);
      assert_eq!(vec_push::grow_one_layout(&ix, BASE), None);
   }

   #[test]
   fn a_push_aligns_its_items_as_its_grow_one_does() {
      // mov rbx, rdi; call grow_one; ret
      const MOV: [u8; 3] = [0x48, 0x89, 0xFB];
      let push = |at: usize| [&MOV[..], &call(at + 3, BASE + STRIDE), &[0xC3]].concat();
      let image = functions(&[&push, &grow_one(BASE + 2 * STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      let function = |size| VecPush::Function { push: BASE, size };
      assert_eq!(push_align(&ix, function(ITEM)), Ok(LAYOUT.align));
      let inline = VecPush::Inline {
         grow: BASE + STRIDE,
         size: ITEM,
      };
      assert_eq!(push_align(&ix, inline), Ok(LAYOUT.align));
      // A grow_one for items of another size says nothing about these.
      assert!(push_align(&ix, function(2 * ITEM)).is_err());
      // Nor does a push that calls no grow_one.
      let image = functions(&[&ret, &grow_one(BASE + 2 * STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      assert!(push_align(&ix, function(ITEM)).is_err());
   }

   #[test]
   fn one_target_menu_s_alignment_failing_keeps_the_others() {
      // mov rbx, rdi; call grow_one; ret
      let push = |at: usize| {
         [&[0x48, 0x89, 0xFB][..], &call(at + 3, BASE + STRIDE), &[0xC3]].concat()
      };
      let image = functions(&[&push, &grow_one(BASE + 2 * STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      let menu = |size: Option<usize>| {
         Ok(super::TargetMenu {
            build:  0,
            rows:   0,
            id_arg: 0,
            items:  size.map(|size| {
               super::ItemMenu {
                  size,
                  push: VecPush::Function { push: BASE, size },
                  new: 0,
                  text: 0,
                  select: 0,
                  action_tag: 0,
                  style: super::ItemStyle::default(),
               }
            }),
            model:  None,
         })
      };
      let menus = super::TargetMenus {
         user:     menu(Some(2 * ITEM)),
         channel:  menu(None),
         group_dm: Err("not found".to_owned()),
         guild:    menu(Some(ITEM)),
         folder:   Ok(None),
      };
      let aligns = super::target_aligns(&ix, &menus);
      assert!(aligns.user.is_err());
      assert_eq!(aligns.channel, Ok(None));
      assert_eq!(aligns.group_dm, Ok(None));
      assert_eq!(aligns.guild, Ok(Some(LAYOUT.align)));
   }

   #[test]
   fn a_return_slot_copy_on_one_arm_still_reaches_the_join() {
      // test al, al; jz L; mov rax, rdi; jmp J; L: lea rax, [rsp - 0x20];
      // J: mov [rax + 8], rcx; ret
      let code = [
         0x84, 0xC0, 0x74, 0x05, 0x48, 0x89, 0xF8, 0xEB, 0x05, 0x48, 0x8D, 0x44, 0x24, 0xE0, 0x48,
         0x89, 0x48, 0x08, 0xC3,
      ];
      let image = image(Format::Elf, code.to_vec());
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, BASE + code.len());
      assert_eq!(slot_stores(&ix, &steps, 7), [SlotWrite { offset: 8, len: 8 }]);
   }

   #[test]
   fn a_return_slot_copy_on_an_arm_that_returned_is_gone_after_it() {
      // test al, al; jz L; mov rax, rdi; ret; `padding`; L: mov [rax + 8],
      // rcx; ret
      for padding in [&[][..], &[0x90], &[0x90, 0x90]] {
         let skip = u8::try_from(4 + padding.len()).expect("a short arm");
         let code = [
            &[0x84, 0xC0, 0x74, skip, 0x48, 0x89, 0xF8, 0xC3][..],
            padding,
            &[0x48, 0x89, 0x48, 0x08, 0xC3],
         ]
         .concat();
         let end = BASE + code.len();
         let image = image(Format::Elf, code);
         let ix = Index::new(&image, SYSV);
         let steps = op::decode(&image, SYSV, BASE, end);
         assert_eq!(slot_stores(&ix, &steps, 7), []);
      }
   }

   #[test]
   fn a_jump_nothing_reaches_carries_no_return_slot_copy() {
      // test al, al; jz L; mov rax, rdi; ret; jmp L; L: mov [rax + 8], rcx;
      // ret
      let code = [
         0x84, 0xC0, 0x74, 0x06, 0x48, 0x89, 0xF8, 0xC3, 0xEB, 0x00, 0x48, 0x89, 0x48, 0x08, 0xC3,
      ];
      let image = image(Format::Elf, code.to_vec());
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, BASE + code.len());
      assert_eq!(slot_stores(&ix, &steps, 7), []);
   }

   #[test]
   fn a_loop_body_reached_from_below_still_has_the_return_slot() {
      // mov rax, rdi; jmp C; B: mov [rax + 8], rcx; C: test cl, cl; jnz B; ret
      let code = [
         0x48, 0x89, 0xF8, 0xEB, 0x04, 0x48, 0x89, 0x48, 0x08, 0x84, 0xC9, 0x75, 0xF8, 0xC3,
      ];
      let image = image(Format::Elf, code.to_vec());
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, BASE + code.len());
      assert_eq!(slot_stores(&ix, &steps, 7), [SlotWrite {
         offset: 8,
         len:    8,
      }]);
   }

   /// `mov rax, rdi; jmp` to the last of `blocks` blocks that each jump to
   /// the one laid out before them, the first storing `rcx` at `rax + 8`.
   fn stores_after_jumps_back(blocks: usize) -> (Vec<SlotWrite>, bool) {
      let store = [0x48, 0x89, 0x48, 0x08, 0xC3];
      let first = BASE + 8;
      let mut code = vec![0x48, 0x89, 0xF8];
      code.extend(jump(BASE + 3, first + store.len() + (blocks - 1) * 5));
      code.extend(store);
      for block in 0..blocks {
         let at = first + store.len() + block * 5;
         let to = if block == 0 { first } else { at - 5 };
         code.extend(jump(at, to));
      }
      let end = BASE + code.len();
      let image = image(Format::Elf, code);
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, end);
      (
         slot_stores(&ix, &steps, 7),
         unknown_slot_write(&ix, &steps, 7).is_some(),
      )
   }

   #[test]
   fn a_slot_carried_back_over_many_jumps_is_followed_or_refused() {
      let store = SlotWrite { offset: 8, len: 8 };
      assert_eq!(stores_after_jumps_back(6), (vec![store], false));
      let (stores, unknown) = stores_after_jumps_back(40);
      assert!(past_vec(&stores).is_some() && unknown);
   }

   #[test]
   fn a_jump_table_arm_after_a_return_still_has_the_return_slot() {
      // mov rax, rdi; jmp rdx; ret; mov [rax + 8], rcx; ret
      let code = [0x48, 0x89, 0xF8, 0xFF, 0xE2, 0xC3, 0x48, 0x89, 0x48, 0x08, 0xC3];
      let image = image(Format::Elf, code.to_vec());
      let ix = Index::new(&image, SYSV);
      let steps = op::decode(&image, SYSV, BASE, BASE + code.len());
      assert_eq!(slot_stores(&ix, &steps, 7), [SlotWrite {
         offset: 8,
         len:    8,
      }]);
   }

   #[test]
   fn an_address_in_the_return_slot_on_one_arm_still_reaches_the_join() {
      // test al, al; jz L; lea rax, [first + 8]; jmp J; L: lea rax, [rsp -
      // 0x20]; J: `store`; ret
      let joined = |first: &[u8], store: &[u8]| {
         let skip = u8::try_from(first.len() + 2).expect("a short arm");
         let code = [
            &[0x84, 0xC0, 0x74, skip][..],
            first,
            &[0xEB, 0x05, 0x48, 0x8D, 0x44, 0x24, 0xE0],
            store,
            &[0xC3],
         ]
         .concat();
         let end = BASE + code.len();
         let image = image(Format::Elf, code);
         let ix = Index::new(&image, SYSV);
         let steps = op::decode(&image, SYSV, BASE, end);
         (
            slot_stores(&ix, &steps, 7),
            unknown_slot_write(&ix, &steps, 7).is_some(),
         )
      };
      let derived = [0x48, 0x8D, 0x47, 0x08];
      let local = [0x48, 0x8D, 0x44, 0x24, 0x08];
      // mov [rax], rcx
      let store = [0x48, 0x89, 0x08];
      assert_eq!(
         joined(&derived, &store),
         (vec![SlotWrite { offset: 8, len: 8 }], false)
      );
      assert_eq!(joined(&local, &store), (vec![], false));
      // add qword ptr [rax], 1
      let add = [0x48, 0x83, 0x00, 0x01];
      assert_eq!(joined(&derived, &add), (vec![], true));
      assert_eq!(joined(&local, &add), (vec![], false));
   }

   #[test]
   fn a_push_that_jumps_through_a_register_with_its_vec_is_none() {
      assert_eq!(push_with(&[], &[], 0x10), Ok(BASE + STRIDE));
      // mov rdi, rbx; jmp rax, after the grow
      let error = push_with(&[], &[0x48, 0x89, 0xDF, 0xFF, 0xE0], 0x10).expect_err("a hand-off");
      assert!(error.contains("hands its Vec"), "{error}");
   }

   #[test]
   fn a_win64_grow_one_passes_its_size_on_the_stack_by_call_or_tail_jump() {
      const WIN64: Isa = Isa::X86_64 { win64: true };
      // mov rdx, [rcx]; mov r8d, 1; mov r9d, 8
      const ARGS: [u8; 15] = [
         0x48, 0x8B, 0x11, 0x41, 0xB8, 1, 0, 0, 0, 0x41, 0xB9, 8, 0, 0, 0,
      ];
      // `mov qword [rsp + slot], size`
      let store = |slot: u8, size: u16| {
         let [lo, hi] = size.to_le_bytes();
         [0x48, 0xC7, 0x44, 0x24, slot, lo, hi, 0, 0]
      };
      let item = u16::try_from(ITEM).expect("a small item");
      // sub rsp, 0x38; the size at [rsp + 0x20]; call; add rsp, 0x38; ret
      let called = |at: usize| {
         let head = [&[0x48, 0x83, 0xEC, 0x38][..], &ARGS, &store(0x20, item)].concat();
         let grow = call(at + head.len(), BASE + STRIDE);
         [&head[..], &grow, &[0x48, 0x83, 0xC4, 0x38, 0xC3]].concat()
      };
      // The size at [rsp + 0x28] past the return address the jump keeps, and
      // something else in the shadow slot under it; jmp.
      let jumped = |at: usize| {
         let head = [&ARGS[..], &store(0x20, 0x18), &store(0x28, item)].concat();
         [&head[..], &jump(at + head.len(), BASE + STRIDE)].concat()
      };
      for part in [&called as &dyn Fn(usize) -> Vec<u8>, &jumped] {
         let image = functions(&[part, &grow]);
         let ix = Index::new(&image, WIN64);
         assert_eq!(
            vec_push::grow_one_layout(&ix, BASE),
            Some(vec_push::GrowLayout {
               size:  ITEM,
               align: 8,
            })
         );
      }
   }

   #[test]
   fn a_win64_size_an_unresolved_write_may_replace_is_unknown() {
      // mov rdx, [rcx]; mov r8d, 1; mov r9d, 8; mov qword [rsp + 0x28], ITEM;
      // `after`; jmp
      let size = |after: &[u8]| {
         let part = |at: usize| {
            let [lo, hi] = u16::try_from(ITEM).expect("a small item").to_le_bytes();
            let head = [
               &[
                  0x48, 0x8B, 0x11, 0x41, 0xB8, 1, 0, 0, 0, 0x41, 0xB9, 8, 0, 0, 0, 0x48, 0xC7,
                  0x44, 0x24, 0x28, lo, hi, 0, 0,
               ][..],
               after,
            ]
            .concat();
            [&head[..], &jump(at + head.len(), BASE + STRIDE)].concat()
         };
         let image = functions(&[&part, &grow]);
         let ix = Index::new(&image, Isa::X86_64 { win64: true });
         vec_push::grow_one_layout(&ix, BASE).map(|layout| layout.size)
      };
      assert_eq!(size(&[]), Some(ITEM));
      // mov [rsp + rax + 0x28], r10
      assert_eq!(size(&[0x4C, 0x89, 0x54, 0x04, 0x28]), None);
      // mov [r11], r10, at no known address
      assert_eq!(size(&[0x4D, 0x89, 0x13]), None);
      // add qword ptr [rsp + 0x28], 1, then the word under it
      assert_eq!(size(&[0x48, 0x83, 0x44, 0x24, 0x28, 0x01]), None);
      assert_eq!(size(&[0x48, 0x83, 0x44, 0x24, 0x20, 0x01]), Some(ITEM));
      // test al, al; je over mov qword [rsp + 0x28], 0x18, which only one arm
      // stores
      assert_eq!(
         size(&[0x84, 0xC0, 0x74, 0x09, 0x48, 0xC7, 0x44, 0x24, 0x28, 0x18, 0, 0, 0]),
         None
      );
      // The store itself, then a branch both ways of which it reaches.
      assert_eq!(size(&[0x84, 0xC0, 0x74, 0x01, 0x90]), Some(ITEM));
   }

   #[test]
   fn an_undecoded_write_through_the_return_slot_is_found() {
      let at = |code: Vec<u8>| {
         let end = BASE + code.len();
         let image = image(Format::Elf, code);
         let ix = Index::new(&image, SYSV);
         unknown_slot_write(&ix, &op::decode(&image, SYSV, BASE, end), 7)
      };
      // add qword ptr [rdi], 1; ret
      assert_eq!(at(vec![0x48, 0x83, 0x07, 0x01, 0xC3]), Some(BASE));
      // mov rax, rdi; add qword ptr [rax + 8], 1; ret
      assert_eq!(
         at(vec![0x48, 0x89, 0xF8, 0x48, 0x83, 0x40, 0x08, 0x01, 0xC3]),
         Some(BASE + 3)
      );
      // add qword ptr [rsp + 8], 1; ret
      assert_eq!(at(vec![0x48, 0x83, 0x44, 0x24, 0x08, 0x01, 0xC3]), None);
   }

   /// `mov rdi, rbx; jmp` out of the function, tail jumping with it.
   const JUMP_RBX: [u8; 8] = [0x48, 0x89, 0xDF, 0xE9, 0, 0x10, 0, 0];

   /// The item layout [`vec_push::reserve`] finds in a reserve that keeps the
   /// `Vec` in rbx and runs `tail` with it after the grow.
   fn reserve_then(tail: &[u8]) -> Option<vec_push::GrowLayout> {
      let reserve = |at: usize| {
         // push rbx; mov rbx, rdi
         let head = [&[0x53, 0x48, 0x89, 0xFB][..], &RESERVE_HEAD].concat();
         // pop rbx; ret
         [&head[..], &call(at + head.len(), BASE + STRIDE), tail, &[
            0x5B, 0xC3,
         ]]
         .concat()
      };
      let image = functions(&[&reserve, &grow]);
      let ix = Index::new(&image, SYSV);
      vec_push::reserve(&ix, BASE)
   }

   #[test]
   fn a_reserve_that_tail_jumps_with_the_vec_is_none() {
      assert_eq!(reserve_then(&[]), Some(LAYOUT));
      assert_eq!(reserve_then(&JUMP_RBX), None);
      // mov rdi, rbx; jmp rax
      assert_eq!(reserve_then(&[0x48, 0x89, 0xDF, 0xFF, 0xE0]), None);
   }

   #[test]
   fn a_reserve_that_may_write_the_vec_on_one_path_is_none() {
      // mov rax, rbx; test r12b, r12b; je over the lea; lea rax, [rsp - 8];
      // mov qword [rax], 0
      let write = |first: [u8; 3]| {
         reserve_then(
            &[&first[..], &[
               0x45, 0x84, 0xE4, 0x74, 0x05, 0x48, 0x8D, 0x44, 0x24, 0xF8, 0x48, 0xC7, 0, 0, 0, 0, 0,
            ]]
            .concat(),
         )
      };
      assert_eq!(write([0x48, 0x89, 0xD8]), None);
      // mov rax, r12 first: r12 is no Vec either.
      assert_eq!(write([0x4C, 0x89, 0xE0]), Some(LAYOUT));
   }

   #[test]
   fn a_grow_one_that_can_jump_through_a_register_first_is_none() {
      let image = functions(&[&grow_one(BASE + STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      assert_eq!(
         vec_push::grow_one_layout(&ix, BASE),
         Some(vec_push::GrowLayout {
            size:  ITEM,
            align: 8,
         })
      );
      // test edi, edi; je over it; jmp rax: a path that may never reach the
      // grow call whose arguments are read.
      let jumping = |at: usize| {
         [
            &[0x85, 0xFF, 0x74, 0x02, 0xFF, 0xE0][..],
            &grow_one(BASE + STRIDE)(at + 6),
         ]
         .concat()
      };
      let image = functions(&[&jumping, &grow]);
      let ix = Index::new(&image, SYSV);
      assert_eq!(vec_push::grow_one_layout(&ix, BASE), None);
   }

   /// Whether an `extend` that reserves, runs `tail` with the `Vec` in rbx
   /// and steps `len` is an [`extends_vec`].
   fn extends_then(tail: &[u8]) -> bool {
      let extend = |at: usize| {
         // push rbx; mov rbx, rdi; mov esi, 1
         let head = [0x53, 0x48, 0x89, 0xFB, 0xBE, 1, 0, 0, 0];
         // mov rax, [rbx + 0x10]; add rax, 1; mov [rbx + 0x10], rax; pop rbx;
         // ret
         let step = [
            0x48, 0x8B, 0x43, 0x10, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x89, 0x43, 0x10, 0x5B, 0xC3,
         ];
         [
            &head[..],
            &call(at + head.len(), BASE + STRIDE),
            tail,
            &step,
         ]
         .concat()
      };
      let image = functions(&[&extend, &reserve(BASE + 2 * STRIDE), &grow]);
      let ix = Index::new(&image, SYSV);
      extends_vec(&ix, BASE, LAYOUT)
   }

   #[test]
   fn an_extend_that_tail_jumps_with_the_vec_is_none() {
      assert!(extends_then(&[]));
      assert!(!extends_then(&JUMP_RBX));
      // mov rdi, rbx; jmp rax: through a register, to code not decoded.
      assert!(!extends_then(&[0x48, 0x89, 0xDF, 0xFF, 0xE0]));
   }

   /// Whether an `extend` that hands the generic grow `(vec, [vec + current],
   /// 1, 8, size)` itself, then steps `len`, is an [`extends_vec`].
   fn extends_inlining_reserve(current: u8, size: usize) -> bool {
      let extend = |at: usize| {
         let size = u32::try_from(size).expect("a small item").to_le_bytes();
         // push rbx; mov rbx, rdi; mov rsi, [rdi + current]; mov edx, 1;
         // mov ecx, 8; mov r8d, size
         let head = [
            &[0x53, 0x48, 0x89, 0xFB, 0x48, 0x8B, 0x77, current][..],
            &[0xBA, 1, 0, 0, 0, 0xB9, 8, 0, 0, 0, 0x41, 0xB8],
            &size,
         ]
         .concat();
         // mov rax, [rbx + 0x10]; add rax, 1; mov [rbx + 0x10], rax; pop rbx;
         // ret
         let tail = [
            0x48, 0x8B, 0x43, 0x10, 0x48, 0x83, 0xC0, 0x01, 0x48, 0x89, 0x43, 0x10, 0x5B, 0xC3,
         ];
         [&head[..], &call(at + head.len(), BASE + STRIDE), &tail].concat()
      };
      let image = functions(&[&extend, &grow]);
      let ix = Index::new(&image, SYSV);
      extends_vec(&ix, BASE, LAYOUT)
   }

   #[test]
   fn an_extend_can_inline_its_reserve() {
      assert!(extends_inlining_reserve(0x10, ITEM));
      // Growing from `cap` instead of `len`, or by another item.
      assert!(!extends_inlining_reserve(0, ITEM));
      assert!(!extends_inlining_reserve(0x10, ITEM + 8));
   }

   #[test]
   fn an_icon_or_color_can_be_stored_through_an_index() {
      let stores = |code: &[u8], value: u8, bytes: u8| {
         let image = image(Format::Elf, [code, &[0xC3]].concat());
         let ix = Index::new(&image, SYSV);
         let steps = op::decode(&image, SYSV, BASE, BASE + code.len() + 1);
         stores_indexed(&ix, &steps[0], value, bytes)
      };
      // mov [rax + rcx * 2], dx
      assert!(stores(&[0x66, 0x89, 0x14, 0x48], 2, 2));
      assert!(!stores(&[0x66, 0x89, 0x14, 0x48], 1, 2));
      assert!(!stores(&[0x66, 0x89, 0x14, 0x48], 2, 1));
      // mov [rax + rcx * 2], edx
      assert!(!stores(&[0x89, 0x14, 0x48], 2, 2));
      // mov [rdx + rax + 0x20], r8b
      assert!(stores(&[0x44, 0x88, 0x44, 0x02, 0x20], 8, 1));
      // mov [rax + rcx], dl, then dh
      assert!(stores(&[0x88, 0x14, 0x08], 2, 1));
      assert!(!stores(&[0x88, 0x34, 0x08], 2, 1));
      assert!(!stores(&[0x88, 0x34, 0x08], 6, 1));
   }

   #[test]
   fn an_extend_that_resets_len_is_none() {
      // mov qword ptr [rbx + 0x10], 0
      assert!(!extends_then(&[0x48, 0xC7, 0x43, 0x10, 0, 0, 0, 0]));
      // mov rax, [rbx + 0x10]; lea rax, [rax - 1]; mov [rbx + 0x10], rax
      assert!(!extends_then(&[
         0x48, 0x8B, 0x43, 0x10, 0x48, 0x8D, 0x40, 0xFF, 0x48, 0x89, 0x43, 0x10,
      ]));
      // lock sub qword ptr [rbx + 0x10], 1
      assert!(!extends_then(&[0xF0, 0x48, 0x83, 0x6B, 0x10, 0x01]));
      // sub qword ptr [rbx + 0x10], 1
      assert!(!extends_then(&[0x48, 0x83, 0x6B, 0x10, 0x01]));
   }

   #[test]
   fn an_extend_that_stores_another_vec_word_as_len_is_none() {
      // mov rax, [rbx + 8]; mov [rbx + 0x10], rax: the pointer as `len`
      assert!(!extends_then(&[
         0x48, 0x8B, 0x43, 0x08, 0x48, 0x89, 0x43, 0x10,
      ]));
   }

   #[test]
   fn an_extend_may_grow_len_in_any_unproven_way() {
      // mov rax, [rbx + 0x10]; add rax, rcx; mov [rbx + 0x10], rax
      assert!(extends_then(&[
         0x48, 0x8B, 0x43, 0x10, 0x48, 0x01, 0xC8, 0x48, 0x89, 0x43, 0x10,
      ]));
      // add rdi, [rbx + 0x10]; mov [rbx + 0x10], rdi
      assert!(extends_then(&[
         0x48, 0x03, 0x7B, 0x10, 0x48, 0x89, 0x7B, 0x10,
      ]));
      // mov rax, [rbx + 0x10]; lea rax, [rax + rcx]; mov [rbx + 0x10], rax
      assert!(extends_then(&[
         0x48, 0x8B, 0x43, 0x10, 0x48, 0x8D, 0x04, 0x08, 0x48, 0x89, 0x43, 0x10,
      ]));
      // mov rax, [rbx + 0x10]; add rax, rcx; mov rdx, rax;
      // mov [rbx + 0x10], rdx
      assert!(extends_then(&[
         0x48, 0x8B, 0x43, 0x10, 0x48, 0x01, 0xC8, 0x48, 0x89, 0xC2, 0x48, 0x89, 0x53, 0x10,
      ]));
   }

   #[test]
   fn pushing_a_vec_word_only_reads_it() {
      // push qword ptr [rbx + 0x10]; pop rax
      assert!(extends_then(&[0xFF, 0x73, 0x10, 0x58]));
   }

   #[test]
   fn a_push_that_tail_jumps_or_grows_another_vec_proves_nothing() {
      let error = push_with(&[], &JUMP_RBX, 0x10).expect_err("a tail jump");
      assert!(error.contains("not to a grow_one"), "{error}");
      // mov rdi, rax: the grow_one gets another Vec.
      let error = push_with(&[0x48, 0x89, 0xC7], &[], 0x10).expect_err("another Vec");
      assert!(error.contains("to no grow_one"), "{error}");
   }

   #[test]
   fn a_grow_one_growing_another_vec_is_none() {
      let other = |at: usize| {
         // mov rsi, [rdi]; mov rdi, rax; mov edx, 1; mov ecx, 8; mov r8d, ITEM
         let head = [
            0x48, 0x8B, 0x37, 0x48, 0x89, 0xC7, 0xBA, 1, 0, 0, 0, 0xB9, 8, 0, 0, 0, 0x41, 0xB8,
            0x10, 0x02, 0, 0,
         ];
         [&head[..], &call(at + head.len(), BASE + 2 * STRIDE), &[
            0xC3,
         ]]
         .concat()
      };
      let image = functions(&[&grow_one(BASE + 2 * STRIDE), &other, &grow]);
      let ix = Index::new(&image, SYSV);
      assert!(matches!(
         VecPush::decode(&ix, BASE),
         Ok(VecPush::Inline { size: ITEM, .. })
      ));
      assert!(!matches!(
         VecPush::decode(&ix, BASE + STRIDE),
         Ok(VecPush::Inline { .. })
      ));
   }

   #[test]
   fn an_undecoded_write_over_the_local_rewrites_it() {
      // add qword ptr [rsp + 0x28], 1; ret
      assert!(rewrites(&[0x48, 0x83, 0x44, 0x24, 0x28, 0x01, 0xC3]));
      // add qword ptr [rsp + 0x40], 1; ret: past the local
      assert!(!rewrites(&[0x48, 0x83, 0x44, 0x24, 0x40, 0x01, 0xC3]));
   }

   #[test]
   fn a_fill_a_return_can_skip_is_no_fill() {
      // test esi, esi; je over the call; call next; ret
      let code = [0x85, 0xF6, 0x74, 0x05, 0xE8, 0, 0, 0, 0, 0xC3];
      let error = fill(&code).expect_err("a skipped fill");
      assert!(error.contains("can return without its fill"), "{error}");
      let branched = image(Format::Elf, code.to_vec());
      let steps = op::decode(&branched, SYSV, BASE, BASE + code.len());
      assert!(!every_return_runs(&steps, BASE + 4));
      // call next; ret: no way around it.
      let code = [0xE8, 0, 0, 0, 0, 0xC3];
      let plain = image(Format::Elf, code.to_vec());
      let steps = op::decode(&plain, SYSV, BASE, BASE + code.len());
      assert!(every_return_runs(&steps, BASE));
   }

   #[test]
   fn a_jump_through_a_register_before_the_fill_is_no_fill() {
      // test esi, esi; je to the jmp; call next; ret; jmp rax
      let code = [0x85, 0xF6, 0x74, 0x06, 0xE8, 0, 0, 0, 0, 0xC3, 0xFF, 0xE0];
      let branched = image(Format::Elf, code.to_vec());
      let steps = op::decode(&branched, SYSV, BASE, BASE + code.len());
      assert!(!every_return_runs(&steps, BASE + 4));
      // call next; jmp rax: past the fill, where the jump lands is left to
      // the hand-off check.
      let code = [0xE8, 0, 0, 0, 0, 0xFF, 0xE0];
      let plain = image(Format::Elf, code.to_vec());
      let steps = op::decode(&plain, SYSV, BASE, BASE + code.len());
      assert!(every_return_runs(&steps, BASE));
   }

   #[test]
   fn a_jump_through_a_register_with_the_slot_is_a_hand_off() {
      // mov rbx, rdi; call next; mov rdi, rbx; then `jump`, the return slot
      // back in rdi.
      let handed = |jump: &[u8]| {
         let code = [
            &[0x48, 0x89, 0xFB, 0xE8, 0, 0, 0, 0, 0x48, 0x89, 0xDF][..],
            jump,
         ]
         .concat();
         fill(&code).expect_err("a second hand-off")
      };
      // jmp rax
      let error = handed(&[0xFF, 0xE0]);
      assert!(error.contains("reaches 2 calls or tail jumps"), "{error}");
      // jmp [rip]
      let error = handed(&[0xFF, 0x25, 0, 0, 0, 0]);
      assert!(error.contains("reaches 2 calls or tail jumps"), "{error}");
   }

   /// How many calls or tail jumps [`menu_vec_fill`] finds the slot reaching
   /// in a builder of `head`, a call or jump to the next function, then
   /// `tail`, where the functions after it are `next` and `last`.
   fn reaches_on(head: &[u8], jumps: bool, tail: &[u8], next: &[u8], last: &[u8]) -> String {
      let build = |at: usize| {
         let leave = if jumps { jump } else { call };
         let leave = leave(at + head.len(), BASE + STRIDE);
         [head, &leave, tail].concat()
      };
      let len = build(BASE).len();
      let next = |_: usize| next.to_vec();
      let last = |_: usize| last.to_vec();
      let image = functions(&[&build, &next, &last]);
      let ix = Index::new(&image, SYSV);
      menu_vec_fill(
         &ix,
         &op::decode(&image, SYSV, BASE, BASE + len),
         &[BASE],
         LAYOUT,
      )
      .expect_err("no fill")
   }

   /// [`reaches_on`] with a `ret` last.
   fn reaches(head: &[u8], jump: bool, tail: &[u8], next: &[u8]) -> String {
      reaches_on(head, jump, tail, next, &[0xC3])
   }

   #[test]
   fn a_call_reading_the_slot_from_its_stack_arguments_is_a_hand_off() {
      // sub rsp, 0x18; mov [rsp], rdi; xor edi, edi; call; add rsp, 0x18;
      // ret: the slot only in the seventh System V argument.
      let head = [0x48, 0x83, 0xEC, 0x18, 0x48, 0x89, 0x3C, 0x24, 0x31, 0xFF];
      let tail = [0x48, 0x83, 0xC4, 0x18, 0xC3];
      // mov rax, [rsp + 8]; ret
      let reads = [0x48, 0x8B, 0x44, 0x24, 0x08, 0xC3];
      let error = reaches(&head, false, &tail, &reads);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // push qword [rsp + 8]; pop rax; ret: a read that isn't a load.
      let error = reaches(&head, false, &tail, &[0xFF, 0x74, 0x24, 0x08, 0x58, 0xC3]);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // cmp byte [rsp + 0xC], 0; ret: part of it.
      let error = reaches(&head, false, &tail, &[0x80, 0x7C, 0x24, 0x0C, 0x00, 0xC3]);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // mov eax, [rsp + 0xC]; ret: a load of part of it.
      let error = reaches(&head, false, &tail, &[0x8B, 0x44, 0x24, 0x0C, 0xC3]);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // mov rax, [rsp + rcx*8]; ret: an index can reach any argument.
      let error = reaches(&head, false, &tail, &[0x48, 0x8B, 0x04, 0xCC, 0xC3]);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // A callee that reads no stack argument isn't handed it.
      let error = reaches(&head, false, &tail, &[0xC3]);
      assert!(error.contains("reaches 0 calls or tail jumps"), "{error}");
      // Unless it jumps on, here through rax, and can hand its own on.
      let error = reaches(&head, false, &tail, &[0xFF, 0xE0]);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // Or jumps on to one that reads it.
      let jump = [0xE9, 0x3B, 0, 0, 0];
      let error = reaches_on(&head, false, &tail, &jump, &reads);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      let error = reaches_on(&head, false, &tail, &jump, &[0xC3]);
      assert!(error.contains("reaches 0 calls or tail jumps"), "{error}");
      // push rdi; xor edi, edi; call; pop rcx; ret: rcx may hold it after.
      let error = reaches(&[0x57, 0x31, 0xFF], false, &[0x59, 0xC3], &reads);
      assert!(error.contains("can't be followed"), "{error}");
      // A call that leaves it doesn't hide it from the next that reads it.
      let tail = [&call(BASE + head.len() + 5, BASE + 2 * STRIDE)[..], &[
         0x48, 0x83, 0xC4, 0x18, 0xC3,
      ]]
      .concat();
      let error = reaches_on(&head, false, &tail, &[0xC3], &reads);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // sub rsp, 0x18; test al, al; jz L2; mov [rsp], rdi; jmp L3;
      // L2: mov qword [rsp], 0; L3: xor edi, edi: the other arm's write
      // doesn't take the slot back from the arm that stored it.
      let one_arm = [
         0x48, 0x83, 0xEC, 0x18, 0x84, 0xC0, 0x74, 0x06, 0x48, 0x89, 0x3C, 0x24, 0xEB, 0x08, 0x48,
         0xC7, 0x04, 0x24, 0, 0, 0, 0, 0x31, 0xFF,
      ];
      let error = reaches(&one_arm, false, &[0x48, 0x83, 0xC4, 0x18, 0xC3], &reads);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
      // push di; xor edi, edi; call; pop cx; ret: a push of any other width
      // may hold part of the slot, so the call that reads it counts.
      let error = reaches(
         &[0x66, 0x57, 0x31, 0xFF],
         false,
         &[0x66, 0x59, 0xC3],
         &reads,
      );
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
   }

   #[test]
   fn a_slot_saved_below_a_call_a_jump_goes_back_to_reaches_it() {
      // sub rsp, 0x18; mov rbx, rdi; xor edi, edi; jmp over the call block;
      // the call; add rsp, 0x18; ret; mov [rsp], `saved`; jmp back to the call
      let error = |saved: u8, reads: &[u8]| {
         let head = [
            0x48, 0x83, 0xEC, 0x18, 0x48, 0x89, 0xFB, 0x31, 0xFF, 0xEB, 0x0A,
         ];
         let tail = [
            0x48, 0x83, 0xC4, 0x18, 0xC3, 0x48, 0x89, saved, 0x24, 0xEB, 0xF0,
         ];
         reaches(&head, false, &tail, reads)
      };
      // mov rax, [rsp + 8]; ret
      let reads = [0x48, 0x8B, 0x44, 0x24, 0x08, 0xC3];
      // rbx, the slot
      let found = error(0x1C, &reads);
      assert!(found.contains("reaches 1 calls or tail jumps"), "{found}");
      let found = error(0x1C, &[0xC3]);
      assert!(found.contains("reaches 0 calls or tail jumps"), "{found}");
      // rdx
      let found = error(0x14, &reads);
      assert!(found.contains("reaches 0 calls or tail jumps"), "{found}");
   }

   #[test]
   fn an_indexed_write_reads_no_stack_argument() {
      let reads = |code: &[u8]| {
         let build = |_: usize| code.to_vec();
         let image = functions(&[&build]);
         let ix = Index::new(&image, SYSV);
         super::stack_reads_in_place(&ix, &ix.func(BASE).expect("a function"))
      };
      // sub rsp, 0x40; xor eax, eax; `access`; add rsp, 0x40; ret
      let framed = |access: &[u8]| {
         reads(&[&[0x48, 0x83, 0xEC, 0x40, 0x31, 0xC0][..], access, &[
            0x48, 0x83, 0xC4, 0x40, 0xC3,
         ]]
         .concat())
      };
      // mov [rsp + rax*8], rcx
      assert_eq!(framed(&[0x48, 0x89, 0x0C, 0xC4]), Some(0));
      // mov rcx, [rsp + rax*8]
      assert_eq!(framed(&[0x48, 0x8B, 0x0C, 0xC4]), None);
      // add [rsp + rax*8], rcx
      assert_eq!(framed(&[0x48, 0x01, 0x0C, 0xC4]), None);
      // lea rcx, [rsp + 0x18]; ret: the ninth's address, which counts as it.
      assert_eq!(reads(&[0x48, 0x8D, 0x4C, 0x24, 0x18, 0xC3]), Some(9));
      // lea rcx, [rsp + 0x8]: a local's address reads nothing.
      assert_eq!(framed(&[0x48, 0x8D, 0x4C, 0x24, 0x08]), Some(0));
      // mov rax, [rsp + 0x18]; ret
      assert_eq!(reads(&[0x48, 0x8B, 0x44, 0x24, 0x18, 0xC3]), Some(9));
   }

   #[test]
   fn a_tail_jump_reading_the_slot_from_its_stack_arguments_is_a_hand_off() {
      // mov [rsp + 8], rdi; xor edi, edi; jmp: the seventh argument of a
      // tail call sits right above the caller's own return address.
      let head = [0x48, 0x89, 0x7C, 0x24, 0x08, 0x31, 0xFF];
      let error = reaches(&head, true, &[], &[0x48, 0x8B, 0x44, 0x24, 0x08, 0xC3]);
      assert!(error.contains("reaches 1 calls or tail jumps"), "{error}");
   }

   #[test]
   fn the_local_s_address_stored_anywhere_rewrites_it() {
      // lea rax, [rsp + 0x20]; mov [rsp], rax; ret
      assert!(rewrites(&[
         0x48, 0x8D, 0x44, 0x24, 0x20, 0x48, 0x89, 0x04, 0x24, 0xC3,
      ]));
      // lea rax, [rsp + 0x40]; mov [rsp], rax; ret: past the local
      assert!(!rewrites(&[
         0x48, 0x8D, 0x44, 0x24, 0x40, 0x48, 0x89, 0x04, 0x24, 0xC3,
      ]));
   }
}

#[cfg(all(test, feature = "file", desktop_locators))]
mod build_tests {
   use crate::{
      file::BinaryFile,
      index::{
         Index,
         Isa,
      },
   };

   #[test]
   fn single_wants_exactly_one() {
      assert_eq!(super::single(vec![0x30, 0x30], "x"), Ok(0x30));
      assert!(super::single(vec![], "x").is_err());
      assert!(super::single(vec![0x30, 0x50], "x").is_err());
   }

   #[test]
   fn user_locations_are_distinct() {
      let mut names = super::USER_LOCATIONS.to_vec();
      names.sort_unstable();
      names.dedup();
      assert_eq!(names.len(), super::USER_LOCATIONS.len());
   }

   /// Runs the menu locators on the build `SUNBIRD_DISCORD_EXE` names.
   #[test]
   #[ignore = "needs SUNBIRD_DISCORD_EXE"]
   fn locates_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let menu = super::message_context_menu(&ix).unwrap();
      let extras = super::message_extras(&ix, menu.build_fn).unwrap();
      println!("message extras {extras:x?}");
      let targets = super::target_menus(&ix, menu.layout.size).unwrap();
      let guild = targets.guild.unwrap();
      let items = guild.items.unwrap();
      let dropdown = super::server_dropdown(&ix, items.new).unwrap();
      println!("server dropdown {dropdown:x?}");
      let location = super::user_location(&ix, targets.user.unwrap().named()).unwrap();
      println!("user location {location:x?}");
      assert_ne!(extras.link, extras.media);
      assert_eq!(location.arg, 4);
   }
}
