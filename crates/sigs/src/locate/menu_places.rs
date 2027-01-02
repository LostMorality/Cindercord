//! The menus of the message box, a stream, a mention and the open picture.
//!
//! They hold the message menu's item type, as the ones on a person, a channel
//! or a server do.
//!
//! The two of the message box are filled inside large functions, which share
//! the small one that moves a finished `Vec<MenuItem>` into an `Rc`, so its
//! calls there are where a whole menu passes. The larger of the two has the
//! chat pane, and calls the other with it. The other three have builders
//! that return their `Vec<MenuItem>`. The media viewer opens the last one,
//! web's `image-context`: one function makes its two groups of rows from the
//! picture's address, another joins them, and that `Vec` moves into its `Rc` as
//! well.
//!
//! ```text
//! mov  [rbp-30h], 1       ; strong
//! mov  [rbp-28h], 1       ; weak
//! movups [rbp-20h], xmm0  ; the Vec
//! mov  ecx, 28h           ; the Rc's size
//! mov  edx, 8             ; and alignment
//! call alloc
//! ```

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
      Value,
      flow::Val,
   },
   locate::{
      hookable,
      menu,
      passes_on,
      regs_of,
      vec_push::VecPush,
   },
};

/// Calls that move a finished menu into its `Rc`,
/// `fn(&mut Vec<MenuItem>) -> Rc<Vec<MenuItem>>`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BoxMenus {
   /// Of the menu a right click in the message box opens.
   pub textarea: Vec<usize>,
   /// Of the menu the message box's plus button opens.
   pub attach:   Vec<usize>,
   /// `fn(out, pane, ..)`, which builds whichever menu a chat pane has open,
   /// these two among them.
   pub pane:     usize,
}

/// A builder that returns its `Vec<MenuItem>`, by its address.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReturnedMenus {
   /// `fn(out, key: &str, viewer: u64, ..)`, `key` a stream's.
   pub stream:          Found<usize>,
   /// `fn(out, channel: u64, ..)`.
   pub channel_mention: Found<usize>,
   /// `fn(out, guild: Option<u64>, role: u64, ..)`, whose `Vec` can be `None`.
   pub role_mention:    Found<usize>,
}

/// Calls of the function that opens the menu on the picture in the media
/// viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewerMenu {
   /// `fn(out, groups, viewer, url: &String) -> out`, `url`'s words its
   /// capacity, pointer and length.
   pub groups: usize,
   /// `fn(&mut Vec<MenuItem>) -> Rc<Vec<MenuItem>>` of the whole menu.
   pub whole:  usize,
}

/// How many arguments the runtime's detour passes on, the return slot
/// included.
const LAST_ARG: usize = 8;
/// As [`LAST_ARG`], of the maker of the media viewer's rows.
const VIEWER_ARGS: usize = 4;
/// Bytes of the function that moves a menu into its `Rc` at most.
const SMALL: usize = 0x100;
/// An `Rc<Vec<_>>`'s allocation: two counts and the `Vec`'s three words.
const RC: u64 = 0x28;

fn x86(ix: &Index<'_>) -> Found<()> {
   matches!(ix.isa, Isa::X86_64 { .. })
      .then_some(())
      .ok_or_else(|| "these menus are only located on x86-64".to_owned())
}

/// Whether `ops` allocate an [`RC`] and fill it with two counts of one, and
/// call little else.
pub(crate) fn boxes(ops: &[Op], size: Reg, align: Reg) -> bool {
   let sets = |want: Reg, value: u64| {
      ops.iter()
         .any(|op| matches!(*op, Op::Imm { reg, value: held } if reg == want && held == value))
   };
   let calls = ops.iter().filter(|op| matches!(op, Op::Call(_))).count();
   let one = ops.iter().any(|op| matches!(op, Op::Imm { value: 1, .. }));
   sets(size, RC) && sets(align, 8) && one && calls <= 4
}

/// Whether `func` handles items of the message menu, whose `Vec`s grow by
/// `push`: it grows one or moves an item of that size, or a function it calls
/// does, as where groups of rows are made apart and then joined.
fn makes_items(ix: &Index<'_>, func: &Func<'_>, push: VecPush) -> bool {
   /// A jump to the joining function.
   const THUNK: usize = 0x10;
   let here = |func: &Func<'_>| {
      func.calls().contains(&push.callee())
         || ops(func)
            .iter()
            .any(|op| matches!(*op, Op::Imm { value, .. } if value == push.size() as u64))
   };
   here(func)
      || func
         .calls()
         .into_iter()
         .filter_map(|callee| ix.func(callee).ok())
         .any(|callee| {
            here(&callee)
               || callee.end - callee.start <= THUNK
                  && callee
                     .calls()
                     .into_iter()
                     .any(|behind| ix.func(behind).is_ok_and(|behind| here(&behind)))
         })
}

/// Where the message box's two menus are whole.
pub fn box_menus(ix: &Index<'_>, push: VecPush) -> Found<BoxMenus> {
   x86(ix)?;
   let (Some(size), Some(align)) = (ix.isa.arg(0), ix.isa.arg(1)) else {
      return Err("no argument registers".to_owned());
   };
   let textarea = ix.literal(b"TEXTAREA_ACTIONS_MENU_LABEL");
   let attach = ix.literal(b"CHAT_ATTACH_UPLOAD_A_FILE");
   let mut found = Vec::new();
   for text in textarea.iter() {
      let calls = text.calls_at();
      for plus in attach.iter() {
         if !calls.iter().any(|&(_, callee)| callee == plus.start)
            || !makes_items(ix, text, push)
            || !makes_items(ix, plus, push)
         {
            continue;
         }
         let others = plus.calls_at();
         let mut shared = calls
            .iter()
            .map(|&(_, callee)| callee)
            .filter(|callee| others.iter().any(|(_, other)| other == callee))
            .collect::<Vec<_>>();
         shared.sort_unstable();
         shared.dedup();
         shared.retain(|&callee| {
            ix.func(callee).is_ok_and(|func| {
               func.end - func.start <= SMALL
                  && boxes(
                     &func
                        .flat_steps()
                        .iter()
                        .map(|step| step.op)
                        .collect::<Vec<_>>(),
                     size,
                     align,
                  )
            })
         });
         let sites = |calls: &[(usize, usize)], boxes: usize| {
            calls
               .iter()
               .filter(|&&(_, callee)| callee == boxes)
               .map(|&(site, _)| site)
               .collect::<Vec<_>>()
         };
         found.extend(shared.iter().map(|&boxes| {
            BoxMenus {
               textarea: sites(&calls, boxes),
               attach:   sites(&others, boxes),
               pane:     text.start,
            }
         }));
      }
   }
   if found.len() != 1 {
      return Err(format!(
         "the message box's menus matched {} times",
         found.len()
      ));
   }
   let menus = found.remove(0);
   fits(ix, &ix.func(menus.pane)?)?;
   Ok(menus)
}

/// Where the media viewer's menu gets its rows and where it is whole.
pub fn viewer_menu(ix: &Index<'_>, push: VecPush) -> Found<ViewerMenu> {
   /// Calls between the maker of the groups and the function with a row's id.
   const DEEP: usize = 2;
   x86(ix)?;
   let arg = |at| ix.isa.arg(at).ok_or("no such argument register");
   let (size, align) = (arg(0)?, arg(1)?);
   let func = ix
      .literal(b"image-context")
      .one("the media viewer's menu")?;
   let steps = func.flat_steps();
   let regs = regs_of(ix, &steps);
   let calls = steps
      .iter()
      .zip(&regs)
      .filter_map(|(step, regs)| Some((step.at, func.callee(step)?, regs)))
      .collect::<Vec<_>>();
   let boxed = calls
      .iter()
      .filter(|&&(_, callee, _)| {
         ix.func(callee)
            .is_ok_and(|called| called.end - called.start <= SMALL && boxes(&ops(&called), size, align))
      })
      .map(|&(site, ..)| site)
      .collect::<Vec<_>>();
   let &[whole] = boxed.as_slice() else {
      return Err(format!(
         "the media viewer's menu is boxed {} times",
         boxed.len()
      ));
   };
   let rows = ix
      .literal(b"copy-native-link")
      .iter()
      .map(|func| func.start)
      .collect::<Vec<_>>();
   let makers = calls
      .iter()
      .filter(|&&(site, callee, _)| site < whole && reaches(ix, callee, &rows, DEEP))
      .collect::<Vec<_>>();
   let &[&(groups, callee, regs_there)] = makers.as_slice() else {
      return Err(format!(
         "the media viewer's rows are made {} times",
         makers.len()
      ));
   };
   if !makes_items(ix, &func, push) {
      return Err("the media viewer's menu has other items".to_owned());
   }
   let url = regs_there[usize::from(arg(3)?)];
   // The text goes to an earlier call as its address and length.
   let reads = |reg: Reg, at: isize| {
      steps.iter().zip(&regs).any(|(step, regs)| {
         step.at < groups
            && matches!(step.op, Op::Load { reg: to, base, offset, size: 8 }
               if to == reg
                  && matches!((regs[usize::from(base)], url), (Val::Stack(base), Val::Stack(url))
                     if base + offset == url + at))
      })
   };
   if !(reads(arg(1)?, 8) && reads(arg(2)?, 0x10)) {
      return Err("the media viewer's rows take no address".to_owned());
   }
   passes_on(ix, &ix.func(callee)?, VIEWER_ARGS)?;
   Ok(ViewerMenu { groups, whole })
}

/// Whether the function at `from` is one of `to` or calls one, `deep` calls
/// down at most.
fn reaches(ix: &Index<'_>, from: usize, to: &[usize], deep: usize) -> bool {
   to.contains(&from)
      || deep > 0
         && ix.func(from).is_ok_and(|func| {
            func
               .calls()
               .into_iter()
               .any(|callee| reaches(ix, callee, to, deep - 1))
         })
}

/// Whether `ops` hand arguments `from` on, unchanged, as arguments `to` of a
/// call to one of `callees`, or of any without.
fn hands_on(isa: Isa, ops: &[Op], from: &[usize], to: &[usize], callees: Option<&[usize]>) -> bool {
   /// The steps that set a call's arguments.
   const SETUP: usize = 8;
   let kept = |arg: usize| {
      let arg = isa.arg(arg)?;
      ops.iter().take(40).find_map(|op| {
         match *op {
            Op::Move { dst, src } if src == arg => Some(dst),
            _ => None,
         }
      })
   };
   let Some(kept) = from
      .iter()
      .map(|&arg| kept(arg))
      .collect::<Option<Vec<_>>>()
   else {
      return false;
   };
   ops.iter().enumerate().any(|(at, op)| {
      let Op::Call(target) = *op else {
         return false;
      };
      callees.is_none_or(|callees| callees.contains(&target))
         && kept.iter().zip(to).all(|(&held, &arg)| {
            ops[at.saturating_sub(SETUP)..at]
               .iter()
               .any(|op| matches!(*op, Op::Move { dst, src } if src == held && Some(dst) == isa.arg(arg)))
         })
   })
}

fn ops(func: &Func<'_>) -> Vec<Op> {
   func.flat_steps().iter().map(|step| step.op).collect()
}

/// `func`'s address, once it makes the message menu's items and a detour can
/// stand in for it.
fn builder(ix: &Index<'_>, func: &Func<'_>, push: VecPush) -> Found<usize> {
   if !makes_items(ix, func, push) {
      return Err(format!("{func:?} makes no menu items"));
   }
   fits(ix, func)
}

/// `func`'s address, once a detour can stand in for it.
fn fits(ix: &Index<'_>, func: &Func<'_>) -> Found<usize> {
   passes_on(ix, func, LAST_ARG)?;
   hookable(ix, func.start)?;
   Ok(func.start)
}

/// The stream menu's builder, which reads its key before anything else.
fn stream(ix: &Index<'_>, push: VecPush) -> Found<usize> {
   let func = ix
      .literal(b"CALL_TILE_POPOUT_STREAM")
      .one("the stream menu's builder")?;
   if !hands_on(ix.isa, &ops(&func), &[1, 2], &[1, 2], None) {
      return Err("the stream menu takes no key".to_owned());
   }
   builder(ix, &func, push)
}

/// The channel mention menu's builder: the first call of the function that
/// opens the menu under its label, with the channel's id still in place.
fn channel_mention(ix: &Index<'_>, push: VecPush) -> Found<usize> {
   let opens = ix
      .literal(b"CHANNEL_MENTION_ACTIONS_MENU_LABEL")
      .one("the channel mention menu")?;
   let ops = ops(&opens);
   let channel = ix.isa.arg(1).ok_or("no second argument")?;
   let first = ops
      .iter()
      .position(|op| matches!(op, Op::Call(_)))
      .ok_or("the channel mention menu calls nothing")?;
   let replaced = ops[..first].iter().any(|op| {
      matches!(*op, Op::Move { dst, .. } | Op::Imm { reg: dst, .. } | Op::Addr { reg: dst, .. }
         | Op::Offset { reg: dst, .. } | Op::Load { reg: dst, .. } if dst == channel)
   });
   let Op::Call(build) = ops[first] else {
      return Err("the channel mention menu calls nothing".to_owned());
   };
   if replaced {
      return Err("the channel mention menu's builder takes no channel".to_owned());
   }
   builder(ix, &ix.func(build)?, push)
}

/// Whether `func` keeps argument `from` in its frame and hands it on as
/// argument `to` of a call to one of `callees`, as System V builds do, whose
/// other arguments fill the registers calls preserve.
fn hands_on_spilled(
   ix: &Index<'_>,
   func: &Func<'_>,
   from: usize,
   to: usize,
   callees: &[usize],
) -> bool {
   let (Some(from), Some(to)) = (ix.isa.arg(from), ix.isa.arg(to)) else {
      return false;
   };
   let steps = func.flat_steps();
   let regs = regs_of(ix, &steps);
   let Some(slot) = steps.iter().zip(&regs).take(40).find_map(|(step, regs)| {
      match step.op {
         Op::Store {
            value: Value::Reg(reg),
            base,
            offset,
            size: 8,
         } if reg == from => {
            match regs[usize::from(base)] {
               Val::Stack(at) => Some(at + offset),
               _ => None,
            }
         },
         _ => None,
      }
   }) else {
      return false;
   };
   steps.iter().zip(&regs).any(|(step, regs)| {
      func
         .callee(step)
         .is_some_and(|callee| callees.contains(&callee))
         && regs[usize::from(to)] == Val::Spilled { slot, bias: 0 }
   })
}

/// The role mention menu's builder, which hands its role on to the maker of
/// the Copy Role ID row.
fn role_mention(ix: &Index<'_>, push: VecPush) -> Found<usize> {
   let func = ix
      .literal(b"ROLE_MENTION_OPEN_IN_SERVER_SETTINGS")
      .one("the role mention menu's builder")?;
   let copies = ix
      .literal(b"COPY_ID_ROLE")
      .iter()
      .map(|func| func.start)
      .collect::<Vec<_>>();
   if !hands_on(ix.isa, &ops(&func), &[3], &[1], Some(&copies))
      && !hands_on_spilled(ix, &func, 3, 1, &copies)
   {
      return Err("the role mention menu takes no role".to_owned());
   }
   builder(ix, &func, push)
}

/// Each menu whose builder returns it.
pub fn returned_menus(ix: &Index<'_>, push: VecPush) -> Found<ReturnedMenus> {
   x86(ix)?;
   Ok(ReturnedMenus {
      stream:          stream(ix, push),
      channel_mention: channel_mention(ix, push),
      role_mention:    role_mention(ix, push),
   })
}

/// The message box's menus as the locator report prints them.
pub fn probe_box(ix: &Index<'_>) -> Found<String> {
   box_menus(ix, menu::message_context_menu(ix)?.vec_push).map(|menus| format!("{menus:x?}"))
}

/// The media viewer's menu as the locator report prints it.
pub fn probe_viewer(ix: &Index<'_>) -> Found<String> {
   viewer_menu(ix, menu::message_context_menu(ix)?.vec_push).map(|menu| format!("{menu:x?}"))
}

/// The returned menus as the locator report prints them, a miss when one is.
pub fn probe_returned(ix: &Index<'_>) -> Found<String> {
   let menus = returned_menus(ix, menu::message_context_menu(ix)?.vec_push)?;
   let whole = menus.stream.is_ok() && menus.channel_mention.is_ok() && menus.role_mention.is_ok();
   let found = format!("{menus:x?}");
   if whole { Ok(found) } else { Err(found) }
}

#[cfg(test)]
mod tests {
   use super::*;

   const WIN: Isa = Isa::X86_64 { win64: true };

   #[test]
   fn an_rc_of_a_vec_is_told_by_its_allocation() {
      let mut ops = vec![
         Op::Imm { reg: 0, value: 1 },
         Op::Imm {
            reg:   1,
            value: RC,
         },
         Op::Imm { reg: 2, value: 8 },
         Op::Call(1),
      ];
      assert!(boxes(&ops, 1, 2));
      ops[1] = Op::Imm {
         reg:   1,
         value: 0x30,
      };
      assert!(!boxes(&ops, 1, 2));
   }

   #[test]
   fn an_argument_is_followed_to_the_call_it_is_for() {
      let args = [1, 2, 3].map(|arg| WIN.arg(arg).unwrap());
      let ops = [
         Op::Move {
            dst: 14,
            src: args[0],
         },
         Op::Move {
            dst: 7,
            src: args[1],
         },
         Op::Move {
            dst: 5,
            src: args[2],
         },
         Op::Call(9),
         Op::Move {
            dst: args[0],
            src: 14,
         },
         Op::Move {
            dst: args[1],
            src: 7,
         },
         Op::Call(10),
         Op::Move {
            dst: args[0],
            src: 5,
         },
         Op::Call(11),
      ];
      assert!(hands_on(WIN, &ops, &[1, 2], &[1, 2], None));
      assert!(hands_on(WIN, &ops, &[3], &[1], Some(&[11])));
      assert!(!hands_on(WIN, &ops, &[3], &[1], Some(&[10])));
      assert!(!hands_on(WIN, &ops, &[2, 1], &[1, 2], None));
   }
}
