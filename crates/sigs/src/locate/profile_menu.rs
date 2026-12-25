//! The More menu of a profile, behind the dots over its banner.
//!
//! One function turns the menu's model into items of the server menu's type,
//! and the functions around it draw them: as the menu Discord opens in its own
//! window, and since 101966 as the one of the rebuilt profile. Each of those
//! also makes the handler its rows' clicks go to, which reads the row's id.
//!
//! ```text
//! wrapper -> build -> item ids, new
//! wrapper: Rc<dyn Fn> -> matcher (item ids, no new)
//! ```

use super::{
   abi::{
      Abi,
      Arg::Ptr,
   },
   hookable,
   menu::item_answer,
   passes_on_beside_locals,
};
use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      flow,
   },
   only,
};

/// Rows the menu has on every build: the first on everybody's profile, the
/// second at its end.
const VIEW_PROFILE: &[u8] = b"user-profile-overflow-view-profile";
const COPY_USER_ID: &[u8] = b"user-profile-overflow-copy-user-id";

/// How a wrapper is handed whose profile it draws the menu of, in its second
/// argument after the return slot.
#[derive(
   Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ProfileUser {
   /// The user's id, then the server's as an `Option<u64>` by value.
   Value,
   /// A pointer to the server's `Option<u64>` and the user's id after it.
   Behind,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProfileMenu {
   /// `fn(out: &mut Vec<Item>, model, ..) -> out`.
   pub build:      usize,
   /// The functions that call `build` for a menu they draw, with one slot
   /// free where a build has a single one.
   pub wraps:      Vec<usize>,
   pub user:       ProfileUser,
   /// `fn(out, handler, id: &Text) -> out`, like
   /// [`super::menu::ItemMenu::select`], with the tag it answers with.
   pub select:     usize,
   pub action_tag: u64,
   /// `fn(handler, id: &Text, cx)`, the rebuilt profile's.
   pub click:      Option<usize>,
}

/// The most arguments a detour passes on, the return slot included where it
/// is one of them.
const fn most_args(isa: Isa) -> usize {
   match isa {
      Isa::X86_64 { .. } => 12,
      _ => 7,
   }
}

/// Finds [`ProfileMenu`], whose items `new` makes, as
/// [`super::menu::ItemMenu::new`] does the server menu's.
pub fn profile_menu(ix: &Index<'_>, new: usize) -> Found<ProfileMenu> {
   let loaders = |id: &[u8]| {
      ix.text(id)
         .into_iter()
         .flat_map(|hit| ix.loads_of(hit..hit + 1))
         .filter_map(|(site, _)| ix.function(site))
         .map(|func| func.start)
         .collect::<Vec<_>>()
   };
   let (first, last) = (loaders(VIEW_PROFILE), loaders(COPY_USER_ID));
   let makes = |start: usize| {
      ix.func(start)
         .is_ok_and(|func| func.calls().contains(&new))
   };
   let sorted = |mut found: Vec<usize>| {
      found.sort_unstable();
      found.dedup();
      found
   };
   let that_make = |ids: &[usize]| {
      sorted(ids.iter().copied().filter(|&start| makes(start)).collect())
   };
   let shared = |first: Vec<usize>, last: &[usize]| {
      first
         .into_iter()
         .filter(|start| last.contains(start))
         .collect::<Vec<_>>()
   };
   let (firsts, lasts) = (that_make(&first), that_make(&last));
   // One function makes every row, or calls one for each group of them.
   let mut builds = shared(firsts.clone(), &lasts);
   if builds.is_empty() {
      let callers = |ids: &[usize]| {
         let mut found = Vec::new();
         for &start in ids {
            if let Ok(func) = ix.func(start) {
               found.extend(func.callers().iter().map(|caller| caller.start));
            }
         }
         sorted(found)
      };
      builds = shared(callers(&firsts), &callers(&lasts));
   }
   let build = only(builds, "the profile menu's builder")?;
   let matchers = sorted(
      first
         .iter()
         .copied()
         .filter(|start| last.contains(start) && !makes(*start))
         .collect(),
   );
   let matcher = only(matchers, "the profile menu's row ids")?;

   let mut wraps = Vec::new();
   let mut handlers = Vec::new();
   for caller in ix.func(build)?.callers().iter() {
      let made = click_handlers(ix, caller, matcher);
      if !made.is_empty() {
         wraps.push(caller.start);
         handlers.extend(made);
      }
   }
   wraps = sorted(wraps);
   handlers = sorted(handlers);
   if wraps.is_empty() || wraps.len() > 2 {
      return Err(format!("{} functions draw the profile menu", wraps.len()));
   }
   let mut selects = Vec::new();
   let mut clicks = Vec::new();
   for start in handlers {
      match item_answer(ix, &ix.func(start)?, usize::MAX)? {
         Some(tag) => selects.push((start, tag)),
         None => clicks.push(start),
      }
   }
   let (select, action_tag) = only(selects, "the profile menu's click handler")?;
   if clicks.len() > 1 {
      return Err("the profile menu has several click handlers".to_owned());
   }
   let click = clicks.pop();

   let mut users = wraps
      .iter()
      .map(|&wrap| user_arg(ix, wrap))
      .collect::<Found<Vec<_>>>()?;
   users.dedup();
   let user = only(users, "the profile menu's user")?;

   Abi::sret(&[Ptr]).check(ix, "profile menu builder", build)?;
   Abi::sret(&[Ptr, Ptr]).check(ix, "profile menu click", select)?;
   if let Some(click) = click {
      Abi::plain(&[Ptr, Ptr, Ptr]).check(ix, "rebuilt profile menu click", click)?;
   }
   for &start in wraps.iter().chain([&build, &select]).chain(&click) {
      hookable(ix, start)?;
      passes_on_beside_locals(ix, &ix.func(start)?, most_args(ix.isa))?;
   }
   Ok(ProfileMenu {
      build,
      wraps,
      user,
      select,
      action_tag,
      click,
   })
}

/// The `call` of every `Fn` vtable `wrap` loads that asks `matcher` which row
/// an id is.
fn click_handlers(ix: &Index<'_>, wrap: &Func<'_>, matcher: usize) -> Vec<usize> {
   wrap
      .flat_steps()
      .into_iter()
      .filter_map(|step| {
         let Op::Addr { target, .. } = step.op else {
            return None;
         };
         let word = |slot: usize| ix.image.read_usize(target + slot * 8);
         if word(1)? > 0x400 || !word(2)?.is_power_of_two() {
            return None;
         }
         let call = ix.func(word(5)?).ok()?;
         call.calls().contains(&matcher).then_some(call.start)
      })
      .collect()
}

/// Which form of the user `wrap` takes, by whether it reads an id behind its
/// second argument.
fn user_arg(ix: &Index<'_>, wrap: usize) -> Found<ProfileUser> {
   let arg = ix.isa.slot_arg(1).ok_or("ISA has no argument registers")?;
   let mut read = Vec::new();
   let mut kept = false;
   flow::follow(ix.isa, &ix.func(wrap)?.flat_steps(), arg, |step, holds| {
      match step.op {
         Op::Load { base, offset, .. } if holds(base) => read.push(offset),
         Op::LoadPair {
            base, offset, size, ..
         } if holds(base) => read.extend([offset, offset + isize::from(size)]),
         Op::Move { src, .. } if holds(src) => kept = true,
         _ => {},
      }
   });
   match (read.contains(&0x10), read.is_empty()) {
      (true, _) => Ok(ProfileUser::Behind),
      (false, true) if kept => Ok(ProfileUser::Value),
      _ => Err(format!("{wrap:#x} draws a profile menu for nobody it names")),
   }
}

/// [`profile_menu`] for the locator scan.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let item = super::menu::message_context_menu(ix)?.layout.size;
   let Some(items) = super::menu::target_menus(ix, item)?.guild?.items else {
      return Ok("legacy server menu items".to_owned());
   };
   profile_menu(ix, items.new).map(|found| format!("{found:x?}"))
}
