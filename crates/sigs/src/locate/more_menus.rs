//! The menus of a role in the server's settings, an emoji in the emoji picker
//! and a game in the list of registered games.
//!
//! The first is filled inside the function that answers what happens on the
//! Roles page, from the server menu's items, and boxed there as the message
//! box's menus are. Its clicks go to one `Fn` for the whole menu, which gets
//! the row's id.
//!
//! Discord has two emoji pickers. The older one's menu is a `Vec` of the same
//! items, the newer one's a hosted `ContextMenu` as the GIF picker's is. Both
//! are built from one description of the emoji:
//!
//! ```text
//! +00h  Option<String>   what it is written as, of one without an id
//! +18h  Option<String>   the id
//! +30h  Option<String>   <a:name:id>
//! +60h  u8               1 on a sticker
//! +61h  u8               whether it is a favorite, 2 where it can't be one
//! ```
//!
//! The registered game's is a hosted `ContextMenu` too, built from
//!
//! ```text
//! +00h  Option<u64>      the application
//! +10h  String           its name
//! +28h  String           its program
//! +40h  Vec<String>      every program it has
//! +a8h  bool             has the Report row
//! +a9h  bool             has the Remove row
//! ```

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
      abi::{
         Abi,
         Arg::Ptr,
      },
      arg_offset,
      gif_menu::GifMenu,
      hookable,
      menu::{
         self,
         ItemMenu,
      },
      menu_places::boxes,
      passes_on,
      regs_of,
      seeded_steps,
   },
   one,
   only,
};

/// The menu on a role in the server's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoleMenu {
   /// The call `fn(out, page, role: u64)` that looks the role up right before
   /// its menu is filled.
   pub role:  usize,
   /// The call `fn(&mut Vec<Item>) -> Rc<Vec<Item>>` of the whole menu.
   pub whole: usize,
   /// `fn(&self, id: &Text, cx)`, the `call` every click goes to.
   pub click: usize,
}

/// The older emoji picker's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EmojiItems {
   /// `fn(out: &mut Vec<Item>, emoji, has_picture: bool) -> out`.
   pub build: usize,
   /// As [`RoleMenu::click`].
   pub click: usize,
}

/// The hosted menus. Each `build` returns its menu through its first argument.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HostedMenus {
   /// `fn(out, emoji, picture, ..)`.
   pub emoji: Found<usize>,
   /// `fn(out, game, ..)`.
   pub game:  Found<usize>,
   /// `fn(out, entry, kind: u8, checked: bool) -> out`, which draws a checkbox
   /// on an item's entry for a `kind` of [`CHECKBOX`].
   pub check: Found<usize>,
}

/// [`HostedMenus::check`]'s kind of a checkbox.
pub const CHECKBOX: u8 = 1;

/// Where a description of an emoji keeps its three texts.
const EMOJI_TEXTS: [isize; 3] = [0, 0x18, 0x30];
/// Where it says what it is of, before whether that is a favorite.
const EMOJI_KIND: isize = 0x60;
/// Where a game keeps its name and its program.
const GAME_TEXTS: [isize; 2] = [0x10, 0x28];
/// Where it keeps the address and the length of its programs.
const GAME_PROGRAMS: [isize; 2] = [0x48, 0x50];

/// How many arguments the runtime's detours pass on, the return slot included.
const LAST_ARG: usize = 8;
/// As [`LAST_ARG`], of the look-up of a role.
const ROLE_ARGS: usize = 4;
/// Bytes of the function that moves a menu into its `Rc` at most.
const SMALL: usize = 0x100;
/// Steps after a menu is boxed in which its handlers are.
const HANDLERS: usize = 260;

fn x86(ix: &Index<'_>) -> Found<()> {
   matches!(ix.isa, Isa::X86_64 { .. })
      .then_some(())
      .ok_or_else(|| "these menus are only located on x86-64".to_owned())
}

fn arg(ix: &Index<'_>, at: usize) -> Found<Reg> {
   ix.isa.arg(at).ok_or_else(|| format!("no argument register {at}"))
}

/// The one call in `steps` that boxes a menu, by its place among them.
fn boxed(ix: &Index<'_>, func: &Func<'_>, steps: &[Step]) -> Found<usize> {
   let (size, align) = (arg(ix, 0)?, arg(ix, 1)?);
   let found = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| {
         func
            .callee(step)
            .and_then(|callee| ix.func(callee).ok())
            .is_some_and(|callee| {
               let ops = callee
                  .flat_steps()
                  .iter()
                  .map(|step| step.op)
                  .collect::<Vec<_>>();
               callee.size() <= SMALL && boxes(&ops, size, align)
            })
      })
      .map(|(at, _)| at)
      .collect::<Vec<_>>();
   only(found, "a menu's box")
}

/// Whether `handler` is `fn(&self, id: &Text, cx)`: it reads what its second
/// argument points at, or first hands that on.
fn takes_id(ix: &Index<'_>, handler: &Func<'_>) -> bool {
   let (Some(first), Some(id)) = (ix.isa.arg(0), ix.isa.arg(1)) else {
      return false;
   };
   let mut calls = 0;
   let mut takes = false;
   let mut passed = false;
   flow::follow(ix.isa, &handler.flat_steps(), id, |step, holds| match step.op {
      Op::Load { base, .. } if holds(base) => takes = true,
      Op::Move { dst, src } if dst == first && holds(src) => passed = calls == 0,
      Op::Call(_) => {
         takes |= passed && calls == 0;
         calls += 1;
      },
      _ => {},
   });
   takes
}

/// The handler of the clicks in the menu boxed at `whole`, from the vtables
/// loaded after it. A handler with no more than one word of its own is the one
/// that hands the rows out.
fn click(ix: &Index<'_>, steps: &[Step], whole: usize) -> Found<usize> {
   const WORD: usize = 8;
   let mut found = steps[whole..]
      .iter()
      .take(HANDLERS)
      .filter_map(|step| {
         let Op::Addr { target, .. } = step.op else {
            return None;
         };
         let word = |slot: usize| ix.image.read_usize(target + slot * 8);
         if !(WORD + 1..=0x100).contains(&word(1)?) || word(2)? != 8 {
            return None;
         }
         let handler = ix.func(word(5)?).ok()?;
         takes_id(ix, &handler).then_some(handler.start)
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   let click = only(found, "a menu's click handler")?;
   hookable(ix, click)?;
   Abi::plain(&[Ptr, Ptr, Ptr]).check(ix, "a menu's click handler", click)?;
   Ok(click)
}

/// The menu on a role in the server's settings, made of `items`.
pub fn role_menu(ix: &Index<'_>, items: &ItemMenu) -> Found<RoleMenu> {
   const ROW: &[u8] = b"DUPLICATE_ROLE";
   x86(ix)?;
   let fills = ix
      .literal(ROW)
      .and(&ix.literal(b"COPY_ID_ROLE"))
      .filter(|func| func.calls().contains(&items.new))
      .one("the role menu")?;
   if !fills.calls().contains(&items.push.callee()) {
      return Err("the role menu has other items".to_owned());
   }
   // Since 102220 a function of their own fills the rows.
   let steps = fills.flat_steps();
   let (func, steps) = if boxed(ix, &fills, &steps).is_ok() {
      (fills, steps)
   } else {
      let func = fills.callers().one("the role menu's caller")?;
      let steps = func.flat_steps();
      (func, steps)
   };
   let whole = boxed(ix, &func, &steps)?;
   let label = steps
      .iter()
      .position(|step| {
         func.start != fills.start && step.op == Op::Call(fills.start)
            || matches!(step.op, Op::Addr { target, .. } if ix.image.read(target, ROW.len()) == Some(ROW))
      })
      .filter(|&label| label < whole)
      .ok_or("the role menu starts nowhere")?;
   // The rows are filled where the role's look-up branches to.
   let (from, into) = steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         let Op::Branch(target) = step.op else {
            return None;
         };
         (step.at < target && target <= steps[label].at).then_some((at, target))
      })
      .max_by_key(|&(_, target)| target)
      .ok_or("no role is looked up for its menu")?;
   let alone = steps
      .iter()
      .filter(|step| matches!(step.op, Op::Branch(target) | Op::Jump(target) if target == into))
      .count()
      == 1;
   let straight = steps[..label]
      .iter()
      .filter(|step| step.at >= into)
      .all(|step| !matches!(step.op, Op::Call(_)));
   if !alone || !straight {
      return Err("the role menu is filled for more than one role".to_owned());
   }
   let role = arg(ix, 2)?;
   let arm = steps[..from]
      .iter()
      .rposition(|step| matches!(step.op, Op::Jump(_) | Op::Ret))
      .ok_or("the role menu has no case of its own")?
      + 1;
   let look = steps[arm..from]
      .iter()
      .position(|step| matches!(step.op, Op::Call(_)))
      .ok_or("no role is looked up for its menu")?
      + arm;
   // The role is still where every case finds it.
   if steps[arm..look].iter().any(|step| step.writes & 1 << role != 0) {
      return Err("the role's look-up takes no role".to_owned());
   }
   let event = arg(ix, 1)?;
   if !steps[..arm].iter().any(|step| {
      matches!(step.op, Op::Load { reg, base, offset: 0x10, size: 8 } if reg == role && base == event)
   }) {
      return Err("the Roles page is told of no role".to_owned());
   }
   let callee = func.callee(&steps[look]).ok_or("no role is looked up")?;
   passes_on(ix, &ix.func(callee)?, ROLE_ARGS)?;
   Ok(RoleMenu {
      role: steps[look].at,
      whole: steps[whole].at,
      click: click(ix, &steps, whole)?,
   })
}

/// Offsets of texts, and of numbers with their sizes.
type Reads = (Vec<isize>, Vec<(isize, u8)>);

/// The offsets into its argument `from` at which `func` hands a text on to be
/// copied, and those of the numbers it loads, by their sizes.
fn reads(ix: &Index<'_>, func: &Func<'_>, from: usize) -> Found<Reads> {
   let text = arg(ix, 1)?;
   let steps = seeded_steps(ix, func.flat_steps(), &[(arg(ix, from)?, 0)]);
   let regs = regs_of(ix, &steps);
   let mut texts = Vec::new();
   let mut loads = Vec::new();
   for (step, regs) in steps.iter().zip(&regs) {
      match step.op {
         Op::Call(callee) => {
            if let Some(at) = arg_offset(regs[usize::from(text)]) {
               texts.push((callee, at));
            }
         },
         Op::Load {
            base, offset, size, ..
         } => {
            if let Some(at) = arg_offset(regs[usize::from(base)]) {
               loads.push((at + offset, size));
            }
         },
         _ => {},
      }
   }
   // Every text is copied by the same function.
   let mut best = Vec::new();
   for &(copy, _) in &texts {
      let mut at = texts
         .iter()
         .filter(|&&(callee, _)| callee == copy)
         .map(|&(_, at)| at)
         .collect::<Vec<_>>();
      at.sort_unstable();
      at.dedup();
      if at.len() > best.len() {
         best = at;
      }
   }
   loads.sort_unstable();
   loads.dedup();
   Ok((best, loads))
}

/// The older emoji picker's menu, made of `items`.
pub fn emoji_items(ix: &Index<'_>, items: &ItemMenu) -> Found<EmojiItems> {
   x86(ix)?;
   let build = ix
      .literal(b"COPY_EMOJI_IMAGE_LINK")
      .and(&ix.literal(b"UNFAVORITE_EMOJI"))
      .filter(|func| {
         let calls = func.calls();
         calls.contains(&items.new) && calls.contains(&items.push.callee())
      })
      .one("the older emoji picker's menu")?;
   let (_, loads) = reads(ix, &build, 1)?;
   if ![EMOJI_KIND, EMOJI_KIND + 1]
      .iter()
      .all(|&at| loads.contains(&(at, 1)))
   {
      return Err("the older emoji picker's menu is told otherwise what it is on".to_owned());
   }
   passes_on(ix, &build, LAST_ARG)?;
   hookable(ix, build.start)?;
   // The sticker picker's has the same rows, but describes a sticker.
   let describes = ix
      .source("ops-expressions/src/emoji_picker.rs")
      .iter()
      .map(|func| func.start)
      .collect::<Vec<_>>();
   let opens = build
      .callers()
      .filter(|func| {
         let calls = func.calls();
         calls.iter().any(|callee| describes.contains(callee))
      })
      .one("what opens the older emoji picker's menu")?;
   let labelled = ix.literal(b"EXPRESSION_PICKER_ACTIONS_MENU_LABEL");
   let shown = opens
      .calls()
      .into_iter()
      .filter_map(|callee| labelled.iter().find(|func| func.start == callee))
      .collect::<Vec<_>>();
   let shown = one("what shows the older emoji picker's menu", &shown)?;
   let steps = shown.flat_steps();
   let whole = boxed(ix, shown, &steps)?;
   Ok(EmojiItems {
      build: build.start,
      click: click(ix, &steps, whole)?,
   })
}

/// The function with every one of `texts` that builds a hosted menu.
fn hosted<'ix>(
   ix: &'ix Index<'_>,
   menu: &GifMenu,
   texts: &[&[u8]],
   what: &str,
) -> Found<Func<'ix>> {
   let (first, rest) = texts.split_first().ok_or("no texts to look for")?;
   let build = rest
      .iter()
      .fold(ix.literal(first), |found, text| found.and(&ix.literal(text)))
      .filter(|func| {
         let calls = func.calls();
         calls.contains(&menu.item_new) && calls.contains(&menu.push)
      })
      .one(what)?;
   passes_on(ix, &build, LAST_ARG)?;
   hookable(ix, build.start)?;
   Ok(build)
}

fn emoji(ix: &Index<'_>, menu: &GifMenu) -> Found<usize> {
   let build = hosted(
      ix,
      menu,
      &[b"EXPRESSION_PICKER_ACTIONS_MENU_LABEL", b"COPY_EMOJI_IMAGE_LINK"],
      "the emoji picker's menu",
   )?;
   let (texts, loads) = reads(ix, &build, 1)?;
   let kinds = [EMOJI_KIND, EMOJI_KIND + 1]
      .iter()
      .all(|&at| loads.contains(&(at, 1)));
   if texts != EMOJI_TEXTS || !kinds {
      return Err(format!("the emoji picker's menu is on another thing, {texts:x?}"));
   }
   Ok(build.start)
}

fn game(ix: &Index<'_>, menu: &GifMenu) -> Found<usize> {
   let build = hosted(
      ix,
      menu,
      &[b"registered-game-overflow-menu"],
      "the registered game's menu",
   )?;
   let (texts, loads) = reads(ix, &build, 1)?;
   let programs = GAME_PROGRAMS.iter().all(|&at| loads.contains(&(at, 8)));
   if texts != GAME_TEXTS || !programs {
      return Err(format!("the registered game's menu is on another thing, {texts:x?}"));
   }
   Ok(build.start)
}

/// What draws a checkbox on an entry, from the menu of a game in the library:
/// it writes its two last arguments side by side, and is called with the kind.
fn check(ix: &Index<'_>) -> Found<usize> {
   let (kind, on) = (arg(ix, 2)?, arg(ix, 3)?);
   let writes = |func: &Func<'_>| {
      let ops = func.flat_steps();
      let at = |reg: Reg| {
         ops.iter().find_map(|step| match step.op {
            Op::Store {
               value: Value::Reg(value),
               base,
               offset,
               size: 1,
            } if value == reg => Some((base, offset)),
            _ => None,
         })
      };
      func.calls().is_empty()
         && matches!((at(kind), at(on)), (Some((base, first)), Some((other, second)))
            if base == other && second == first + 1)
   };
   let mut found = ix
      .literal(b"library-row-menu")
      .iter()
      .flat_map(Func::calls)
      .filter_map(|callee| ix.func(callee).ok())
      .filter(|wrap| wrap.size() <= SMALL)
      .filter_map(|wrap| {
         let steps = wrap.flat_steps();
         let regs = regs_of(ix, &steps);
         steps.iter().zip(&regs).find_map(|(step, regs)| {
            let callee = ix.func(wrap.callee(step)?).ok()?;
            (regs[usize::from(kind)] == Val::Imm(u64::from(CHECKBOX)) && writes(&callee))
               .then_some(callee.start)
         })
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   only(found, "a hosted menu item's checkbox")
}

/// The hosted menus, whose items `menu` has the parts of.
pub fn hosted_menus(ix: &Index<'_>, menu: &GifMenu) -> Found<HostedMenus> {
   x86(ix)?;
   Ok(HostedMenus {
      emoji: emoji(ix, menu),
      game:  game(ix, menu),
      check: check(ix),
   })
}

/// The server menu's items, which two of these menus are made of.
fn server_items(ix: &Index<'_>) -> Found<ItemMenu> {
   let item = menu::message_context_menu(ix)?.layout.size;
   menu::target_menus(ix, item)?
      .guild?
      .items
      .ok_or_else(|| "the server menu is made of message menu items".to_owned())
}

/// The role's menu as the locator report prints it.
pub fn probe_role(ix: &Index<'_>) -> Found<String> {
   role_menu(ix, &server_items(ix)?).map(|menu| format!("{menu:x?}"))
}

/// The older emoji picker's menu as the locator report prints it.
pub fn probe_emoji(ix: &Index<'_>) -> Found<String> {
   emoji_items(ix, &server_items(ix)?).map(|menu| format!("{menu:x?}"))
}

/// The hosted menus as the locator report prints them, a miss when one is.
pub fn probe_hosted(ix: &Index<'_>) -> Found<String> {
   let menus = hosted_menus(ix, &crate::locate::gif_menu::gif_menu(ix)?)?;
   let whole = menus.emoji.is_ok() && menus.game.is_ok() && menus.check.is_ok();
   let found = format!("{menus:x?}");
   if whole { Ok(found) } else { Err(found) }
}
