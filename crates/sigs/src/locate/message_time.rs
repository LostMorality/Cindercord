//! The time in a message's header: the typography of its text, and the list of
//! children the cozy header row adds after the name, the time among them.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
      Step,
      Value,
      flow::{
         self,
         Val,
      },
   },
   locate::{
      Frame,
      gpui::argument_kept,
      header::{
         MessageHeader,
         child_list,
         frame_at,
      },
      regs_of,
   },
   one,
};

/// The children the cozy row adds after the name: the server tag, the app
/// tag, the time and what follows it. The compact row's list has no time.
const COZY: u64 = 4;
/// Where the time sits among them.
const TIME_CHILD: usize = 2;

/// Where the cozy row keeps the address of its list at the call adding the
/// name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RowList {
   /// In a slot this far from the frame.
   Slot(usize),
   /// In a register the callee keeps, as Linux builds do.
   Kept(Frame),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessageTime {
   /// The style the time's text passes to `NameStyle::typography`.
   pub style: u32,
   /// The cozy row's call adding the name.
   pub site:  usize,
   pub list:  RowList,
   /// The time's place in that list.
   pub child: usize,
}

/// Locates [`MessageTime`]. x86-64 only: elsewhere the call shapes differ.
pub fn message_time(
   ix: &Index<'_>,
   header: &MessageHeader,
   typography: usize,
) -> Found<MessageTime> {
   let isa = ix.isa;
   if !matches!(isa, Isa::X86_64 { .. }) {
      return Err("the message time is only read on x86-64".to_owned());
   }
   let cozy = header
      .sites
      .iter()
      .filter_map(|site| {
         let helper = ix.function(site.site)?;
         let steps = helper.flat_steps();
         let at = steps.iter().position(|step| step.at == site.site)?;
         let (list, length) = row_list(ix, &steps, at)?;
         (length == COZY).then_some((site.site, list))
      })
      .collect::<Vec<_>>();
   let (site, list) = one("cozy header child list", &cozy)?;
   let builder = header
      .sites
      .iter()
      .find(|found| found.site == site)
      .ok_or("no cozy header builder")?
      .builder;
   let style = one(
      "message time style",
      &styles(ix, &ix.func(builder)?, typography),
   )?;
   Ok(MessageTime {
      style,
      site,
      list,
      child: TIME_CHILD,
   })
}

/// The list the row's helper adds after the name at `steps[site]`, with its
/// length: its fourth or fifth argument, which it spills, keeps in a register or
/// was given on the stack, and copies whole right after that call.
fn row_list(ix: &Index<'_>, steps: &[Step], site: usize) -> Option<(RowList, u64)> {
   const LENGTHS: std::ops::RangeInclusive<u64> = 2..=8;
   let isa = ix.isa;
   let lists = [3, 4].into_iter().filter_map(|n| isa.arg(n));
   let regs = regs_of(ix, steps);
   if let Some((slot, length)) = lists
      .clone()
      .find_map(|list| child_list(isa, steps, &regs, site, list))
   {
      return Some((RowList::Slot(slot), length));
   }
   let after = steps[site + 1..]
      .iter()
      .take_while(|step| !flow::calls(step))
      .collect::<Vec<_>>();
   let copies = after
      .iter()
      .filter_map(|step| vector_load(ix.image.read(step.at, 5)?))
      .collect::<Vec<_>>();
   let &(from, _) = copies.first()?;
   if ![(from, 0), (from, 0x10)].iter().all(|copy| copies.contains(copy)) {
      return None;
   }
   let length = after.iter().find_map(|step| {
      match step.op {
         Op::Store {
            value: Value::Imm(end),
            size: 8,
            ..
         } if LENGTHS.contains(&end) => Some(end),
         _ => None,
      }
   })?;
   let loaded = after.iter().find_map(|step| {
      match step.op {
         Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } if reg == from => {
            match regs[site][usize::from(base)] {
               Val::Stack(sp) => Some(sp + offset),
               _ => None,
            }
         },
         _ => None,
      }
   });
   let place = if let Some(at) = loaded {
      // Past the return address, and the callee's own room on Win64.
      let first = if matches!(isa, Isa::X86_64 { win64: true }) { 0x28 } else { 8 };
      if at != first {
         return None;
      }
      RowList::Slot(usize::try_from(at - frame_at(isa, &regs[site])?).ok()?)
   } else {
      lists
         .clone()
         .find(|&list| argument_kept(ix, steps, site, list) == Some(from))?;
      let register = iced_x86::Register::values()
         .find(|register| register.is_gpr64() && register.number() == usize::from(from))?;
      RowList::Kept(Frame::Reg(register))
   };
   Some((place, length))
}

/// The base and offset of a `movups xmm, [base + offset]`.
fn vector_load(code: &[u8]) -> Option<(Reg, u8)> {
   let (rex, code) = match code {
      [rex @ 0x40..=0x4F, rest @ ..] => (*rex, rest),
      _ => (0, code),
   };
   let [0x0F, 0x10, modrm, rest @ ..] = code else {
      return None;
   };
   let base = modrm & 7;
   let offset = match modrm >> 6 {
      0 if base != 5 => 0,
      1 => *rest.first()?,
      _ => return None,
   };
   (base != 4).then_some((base | (rex & 1) << 3, offset))
}

/// The styles `func` itself passes to `typography`, each once. The name's is
/// set in a call of its own, which leaves the time's.
fn styles(ix: &Index<'_>, func: &Func<'_>, typography: usize) -> Vec<u32> {
   let Some(arg) = ix.isa.arg(1).map(usize::from) else {
      return Vec::new();
   };
   let steps = func.flat_steps();
   let regs = regs_of(ix, &steps);
   let mut found = Vec::new();
   for (step, held) in steps.iter().zip(&regs) {
      if step.op == Op::Call(typography)
         && let Val::Imm(value) = held[arg]
         && let Ok(style) = u32::try_from(value)
         && !found.contains(&style)
      {
         found.push(style);
      }
   }
   found
}

#[test]
fn vector_loads_name_their_base() {
   // `movups xmm0, [rbx]`, `movups xmm1, [rcx+10h]` and `movups xmm0, [r12+8]`,
   // whose base takes a SIB byte.
   assert_eq!(vector_load(&[0x0F, 0x10, 0x03, 0, 0]), Some((3, 0)));
   assert_eq!(vector_load(&[0x0F, 0x10, 0x49, 0x10, 0]), Some((1, 0x10)));
   assert_eq!(vector_load(&[0x41, 0x0F, 0x10, 0x47, 0x10]), Some((15, 0x10)));
   assert_eq!(vector_load(&[0x41, 0x0F, 0x10, 0x44, 0x24]), None);
   assert_eq!(vector_load(&[0x48, 0x8B, 0x03, 0, 0]), None);
}
