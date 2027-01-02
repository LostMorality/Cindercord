//! The view of one badge in Discord's badge window.
//!
//! The view gets a `Badge` of its own by address and asks one small function
//! which of the badge's tiers to show: the current one of a badge you have,
//! else the next one, else the first. The art, the name and the rarity are of
//! that tier. The line under the name is text another function answers from
//! the badge, and a third collects the tiers for the grid below:
//!
//! ```text
//! Badge   Vec<Tier>, "owned: bool"
//! Tier    +00h key: String, "owned: bool"
//! ```

use iced_x86::{
   Decoder,
   DecoderOptions,
   Mnemonic,
   OpKind,
   Register,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
      op,
   },
   locate::{
      abi::{
         Abi,
         Arg::{
            Ptr,
            Scalar,
         },
      },
      hookable,
      passes_on,
   },
   only,
};

/// The parts of the badge window that say which tier it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BadgeWindow {
   /// `fn(out, view, badge, ..) -> out` with [`VIEW_ARGS`] arguments.
   pub view:   usize,
   /// `fn(&Badge) -> Option<&Tier>`.
   pub shown:  usize,
   /// `fn(out: &mut SharedString, &Badge, ..) -> out` with four arguments.
   pub status: usize,
   /// `fn(out, &Badge, bool, bool) -> out`.
   pub grid:   usize,
   /// Where a badge keeps the address and the length of its tiers, and whether
   /// it is owned.
   pub tiers:  [usize; 2],
   pub owned:  usize,
   /// Where it has the name of whose it is, `None` on one of your own.
   pub whose:  usize,
   /// The size of a tier, where it keeps the address and the length of its key,
   /// and whether it is owned.
   pub tier:   usize,
   pub key:    [usize; 2],
   pub got:    usize,
}

/// How many arguments the runtime's detour on the view passes on, `out`
/// included.
pub const VIEW_ARGS: usize = 12;
/// As [`VIEW_ARGS`], of the line under the name and of the grid.
const PART_ARGS: usize = 4;
/// Bytes of the small functions at most.
const SMALL: usize = 0x100;
/// As [`SMALL`], of those that collect the grid's tiles.
const COLLECTS: usize = 0x400;
/// The largest offset or size any of these fields has in a record of Discord's.
const MOST: isize = 0x800;

fn offset(at: isize, what: &str) -> Found<usize> {
   usize::try_from(at)
      .ok()
      .filter(|_| at < MOST)
      .ok_or_else(|| format!("no {what}: {at:#x}"))
}

/// What the look-up of a tier by its key reads.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Lookup {
   tiers: [isize; 2],
   key:   [isize; 2],
   size:  isize,
}

/// `find` as `fn(&Badge, key, len) -> Option<&Tier>`, which walks the tiers.
fn lookup(ix: &Index<'_>, find: &Func<'_>) -> Option<Lookup> {
   if find.size() > SMALL || find.calls().len() != 1 {
      return None;
   }
   let steps = find.flat_steps();
   let badge = ix.isa.arg(0)?;
   let mut tiers = Vec::new();
   let mut size = None;
   let mut walks = None;
   for step in &steps {
      match step.op {
         Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } if base == badge && tiers.len() < 2 => tiers.push((reg, offset)),
         Op::Offset { reg, base, offset } if reg == base && offset > 0x40 => {
            size = Some(offset);
            walks = Some(reg);
         },
         _ => {},
      }
   }
   let [(_, len), (first, at)] = tiers[..] else {
      return None;
   };
   let (size, walks) = (size?, walks?);
   // The pointer walks on from the first tier, and the length is behind it.
   if walks != first || len != at + 8 {
      return None;
   }
   Some(Lookup {
      tiers: [at, len],
      key: key(ix.image.read(find.start, find.size())?, walks)?,
      size,
   })
}

/// Where a tier has its key's address and length, the only two words `code`
/// reads of the tier in `walks`, in either order.
fn key(code: &[u8], walks: Reg) -> Option<[isize; 2]> {
   let mut words = Decoder::new(64, code, DecoderOptions::NONE)
      .into_iter()
      .filter(|insn| {
         insn.op_kinds().any(|kind| kind == OpKind::Memory)
            && insn.mnemonic() != Mnemonic::Lea
            && op::gpr(insn.memory_base()) == Some(walks)
            && insn.memory_index() == Register::None
            && insn.memory_size().size() == size_of::<u64>()
      })
      .map(|insn| isize::try_from(insn.memory_displacement64().cast_signed()).ok())
      .collect::<Option<Vec<_>>>()?;
   words.sort_unstable();
   words.dedup();
   match words[..] {
      [start, len] if start.checked_add(8) == Some(len) => Some([start, len]),
      _ => None,
   }
}

/// `func` as the function that answers the tier shown, with the look-up it
/// asks and where the badge says it is owned.
fn shown(ix: &Index<'_>, func: &Func<'_>) -> Option<(Lookup, isize)> {
   if func.size() > SMALL {
      return None;
   }
   let [find] = func.calls()[..] else {
      return None;
   };
   let look = lookup(ix, &ix.func(find).ok()?)?;
   let steps = func.flat_steps();
   let mut owned = steps.iter().filter_map(|step| match step.op {
      Op::CmpMem {
         offset,
         size: 1,
         value: 0,
         ..
      } => Some(offset),
      _ => None,
   });
   let (owned, None) = (owned.next()?, owned.next()) else {
      return None;
   };
   // Without any tier there is none, and the first is the last resort.
   let empty = steps.iter().any(|step| {
      matches!(step.op, Op::CmpMem { offset, size: 8, value: 0, .. } if offset == look.tiers[1])
   });
   let first = steps.iter().any(
      |step| matches!(step.op, Op::Load { offset, size: 8, .. } if offset == look.tiers[0]),
   );
   (empty && first).then_some((look, owned))
}

/// Where a tier says it is owned, which the function that collects the grid's
/// tiles copies out of each.
fn got(ix: &Index<'_>, grid: &Func<'_>, size: isize) -> Found<isize> {
   // `collect` allocates, and `extend` inside it reads the tiers.
   let collects = |func: &Func<'_>| {
      func
         .calls()
         .into_iter()
         .filter_map(|callee| ix.func(callee).ok())
         .filter(|callee| callee.size() <= COLLECTS)
         .collect::<Vec<_>>()
   };
   let mut found = Vec::new();
   for collect in collects(grid) {
      for extend in std::iter::once(collect).chain(collects(&collect)) {
         found.extend(extend.flat_steps().iter().find_map(|step| match step.op {
            Op::LoadIndexed {
               offset,
               scale: 1,
               size: 1,
               ..
            } if (0x20..size).contains(&offset) => Some(offset),
            _ => None,
         }));
      }
   }
   only(found, "whether a tier is owned")
}

pub fn badge_window(ix: &Index<'_>) -> Found<BadgeWindow> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the badge window is only located on x86-64".to_owned());
   }
   let view = ix
      .literal(b"badge-tier-timeline")
      .and(&ix.literal(b"badge-detail-scroller"))
      .one("the view of a badge")?;
   let mut callees = view.calls();
   callees.sort_unstable();
   callees.dedup();
   let callees = callees
      .into_iter()
      .filter_map(|callee| ix.func(callee).ok())
      .collect::<Vec<_>>();

   let (tier, (look, owned)) = only(
      callees
         .iter()
         .filter_map(|func| Some((func.start, shown(ix, func)?)))
         .collect(),
      "the tier a badge shows",
   )?;

   let says = ix
      .literal(b"BADGE_DIRECTORY_NOT_UNLOCKED_YET")
      .and(&ix.literal(b"BADGE_DIRECTORY_LEGACY_NO_DATE_IYKYK"));
   let status = only(
      callees
         .iter()
         .map(|func| func.start)
         .filter(|start| says.iter().any(|func| func.start == *start))
         .collect(),
      "the line under a badge's name",
   )?;

   let badge = ix.isa.arg(1).ok_or("no second argument register")?;
   let grid = only(
      callees
         .iter()
         .filter(|func| {
            let steps = func.flat_steps();
            let reads = |at: isize| {
               steps.iter().any(|step| match step.op {
                  Op::Load { base, offset, .. } => base == badge && offset == at,
                  // `imul len, [badge + at], size` has no step of its own.
                  _ => false,
               })
            };
            func.size() <= SMALL
               && func.calls().len() == 1
               && reads(look.tiers[0])
               && got(ix, func, look.size).is_ok()
         })
         .map(|func| func.start)
         .collect(),
      "the grid of tiers",
   )?;

   // Another one's badge is titled with their name.
   let steps = view.flat_steps();
   let titled = ix.text(b"{username}'s Progress");
   let at = steps
      .iter()
      .position(|step| matches!(step.op, Op::Addr { target, .. } if titled.contains(&target)))
      .ok_or("no title of another one's tiers")?;
   let whose = steps[..at]
      .iter()
      .rev()
      .take(6)
      .find_map(|step| match step.op {
         Op::CmpMem {
            offset,
            size: 8,
            value: u64::MAX,
            ..
         } if offset > owned => Some(offset),
         _ => None,
      })
      .ok_or("no name of whose badge it is")?;

   for hooked in [view.start, tier, status, grid] {
      hookable(ix, hooked)?;
   }
   passes_on(ix, &view, VIEW_ARGS)?;
   passes_on(ix, &ix.func(tier)?, 1)?;
   for part in [status, grid] {
      passes_on(ix, &ix.func(part)?, PART_ARGS)?;
   }
   Abi::plain(&[Ptr, Ptr, Ptr, Ptr]).check(ix, "the view of a badge", view.start)?;
   Abi::plain(&[Ptr]).check(ix, "the tier a badge shows", tier)?;
   Abi::plain(&[Ptr, Ptr, Scalar, Ptr]).check(ix, "the line under a badge", status)?;
   Abi::plain(&[Ptr, Ptr, Scalar, Scalar]).check(ix, "the grid of tiers", grid)?;
   let [first, len] = look.tiers;
   let [key, chars] = look.key;
   Ok(BadgeWindow {
      view: view.start,
      shown: tier,
      status,
      grid,
      tiers: [offset(first, "tiers")?, offset(len, "count of tiers")?],
      owned: offset(owned, "owned badge")?,
      whose: offset(whose, "name")?,
      tier: offset(look.size, "size of a tier")?,
      key: [offset(key, "key")?, offset(chars, "length of a key")?],
      got: offset(got(ix, &ix.func(grid)?, look.size)?, "owned tier")?,
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   /// `rsi`.
   const TIER: Reg = 6;

   #[test]
   fn a_key_is_read_in_either_order_but_not_among_others() {
      let read = |code: &[&[u8]]| key(&code.concat(), TIER);
      // cmp [rsi+10h], rdi
      let compared: &[u8] = &[0x48, 0x39, 0x7E, 0x10];
      // mov rcx, [rsi+8]
      let start: &[u8] = &[0x48, 0x8B, 0x4E, 8];
      // mov rax, [rsi+10h]
      let len: &[u8] = &[0x48, 0x8B, 0x46, 0x10];
      // mov rdx, [rsi+20h]
      let other: &[u8] = &[0x48, 0x8B, 0x56, 0x20];
      assert_eq!(read(&[compared, start]), Some([8, 0x10]));
      assert_eq!(read(&[len, start]), Some([8, 0x10]));
      assert_eq!(read(&[start]), None);
      assert_eq!(read(&[compared, start, other]), None);
   }
}
