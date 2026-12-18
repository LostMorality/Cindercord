//! The profile surfaces wave 2 hooks (B4): what draws a user's profile, in
//! the popout, the full profile modal and the DM sidebar.
//!
//! `ProfileView`'s render is a small function that calls the profile's body
//! (`nav/profile/render.rs`) with the element id `"profile"` and turns what it
//! builds into an `AnyElement`. Hooking that small function puts the plugins'
//! sections, buttons and nickname icons under the whole profile card.

use std::collections::HashMap;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
      Reg,
      Value,
      flow,
   },
};

/// A line the profile's body loads itself, for its "Message @name" box.
const QUICK_DM: &[u8] = b"QUICK_DM_USER";
/// The body's inner builder is far larger than any helper around it.
const MIN_BUILDER: usize = 0x2000;
/// The render only forwards its arguments to the body.
const MAX_RENDER: usize = 0x100;
/// Where a win64 call's sixth argument sits on the caller's stack: past the
/// 32-byte home space and the fifth argument.
const SIXTH_ARG: isize = 0x28;
/// Fields of `ProfileView` sit past its header and theme state, well into the
/// struct.
const MIN_FIELD: isize = 0x100;
/// The body picks its layout and parts of it on the view byte many times.
const MIN_VIEW_TESTS: usize = 4;

/// What draws a user's profile.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Profile {
   /// `fn(out: &mut AnyElement, a, b, c) -> out`, `ProfileView`'s render:
   /// the profile card, header to footer.
   pub render: usize,
   /// Which of the render's three arguments after `out` is `&ProfileView`,
   /// from 0.
   pub this:   usize,
   /// Where `ProfileView` keeps the shown user's id.
   pub user:   isize,
   /// Where `ProfileView` keeps which profile it draws, one byte: the body
   /// lays out [`FULL_PROFILE`] as the full profile modal, with Discord's own
   /// sections inside its card, and the popout and DM sidebar apart.
   pub view:   isize,
}

/// The `view` byte of the full profile modal.
pub const FULL_PROFILE: u8 = 1;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let found = profile(ix)?;
   Ok(format!(
      "render {:#x}, self is argument {}, user id at self+{:#x}, view at self+{:#x}",
      found.render, found.this, found.user, found.view
   ))
}

/// The profile's render.
///
/// The one small caller of the one function loading
/// `QUICK_DM`, and the user id field, the one field of `self` the body hands
/// a lookup right after its builder, which the builder also passes on.
pub fn profile(ix: &Index<'_>) -> Found<Profile> {
   let body = profile_body(ix)?;
   let render = body.callers().one("the profile body's caller")?;
   if !render.calls().contains(&body.start) {
      return Err(format!(
         "{:#x} reaches the profile body only through a jump",
         render.start
      ));
   }
   let this = this_argument(ix, &render)?;
   let (user, this_reg) = user_field(ix, &body)?;
   let view = view_field(&body, this_reg, user)?;
   crate::locate::entry_hookable(ix, render.start)?;
   Ok(Profile {
      render: render.start,
      this,
      user,
      view,
   })
}

/// The profile's body: the one function loading `QUICK_DM` with one small
/// caller, the render.
fn profile_body<'a>(ix: &'a Index<'_>) -> Found<Func<'a>> {
   let bodies = ix
      .text(QUICK_DM)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| ix.function(site))
      .filter(|body| {
         body
            .callers()
            .one("")
            .is_ok_and(|render| render.size() <= MAX_RENDER)
      })
      .map(|body| body.start)
      .collect::<Vec<_>>();
   ix.func(crate::one("the profile body", &bodies)?)
}

/// Which argument of `render` it hands the body as its sixth, `&self`.
fn this_argument(ix: &Index<'_>, render: &Func<'_>) -> Found<usize> {
   let steps = render.flat_steps();
   let stack = stack_pointer(ix)?;
   let stored = (0..3)
      .filter(|&index| {
         let Some(reg) = ix.isa.slot_arg(index) else {
            return false;
         };
         let mut stores = false;
         flow::follow(ix.isa, &steps, reg, |step, holds| {
            stores |= matches!(
               step.op,
               Op::Store {
                  value: Value::Reg(value),
                  base,
                  offset: SIXTH_ARG,
                  size: 8,
               } if base == stack && holds(value)
            );
         });
         stores
      })
      .collect::<Vec<_>>();
   crate::one("the render argument passed as self", &stored)
}

/// The register the stack pointer lives in.
fn stack_pointer(ix: &Index<'_>) -> Found<u8> {
   match ix.isa {
      crate::index::Isa::X86_64 { win64: true } => Ok(4),
      isa => Err(format!("no profile render layout for {isa:?}")),
   }
}

/// The user id field: the body hands its builder `self` in the builder's
/// first argument after `out`, then loads one field of that register into the
/// first argument of a call, the profile store's lookup. The builder must pass
/// the same field on as well. Also the register the body keeps `self` in.
fn user_field(ix: &Index<'_>, body: &Func<'_>) -> Found<(isize, u8)> {
   let steps = body.flat_steps();
   let first = ix.isa.slot_arg(0).ok_or("no register for self")?;
   let (builder, this) = builder_self(ix, body)?;
   let at = steps
      .iter()
      .position(|step| step.at == builder.0)
      .ok_or("the builder call is not a step")?;
   let after = &steps[at + 1..];
   let user = after
      .iter()
      .enumerate()
      .find_map(|(index, step)| {
         let Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } = step.op
         else {
            return None;
         };
         let called = after[index + 1..]
            .iter()
            .take(3)
            .any(|next| matches!(next.op, Op::Call(_)));
         (reg == first && base == this && offset >= MIN_FIELD && called).then_some(offset)
      })
      .ok_or_else(|| format!("{:#x} looks up no field of self", body.start))?;
   let passed = passed_fields(ix, &ix.func(builder.1)?)?;
   if !passed.contains(&user) {
      return Err(format!(
         "the body looks up self+{user:#x}, its builder passes {passed:#x?}"
      ));
   }
   Ok((user, this))
}

/// The view byte: the one-byte field of `self` the body tests most, read or
/// compared in place, which it also tests against [`FULL_PROFILE`] to pick
/// the full profile's layout.
fn view_field(body: &Func<'_>, this: u8, user: isize) -> Found<isize> {
   let steps = body.flat_steps();
   let mut tested: HashMap<isize, (usize, bool)> = HashMap::new();
   for (index, step) in steps.iter().enumerate() {
      let (offset, full) = match step.op {
         Op::CmpMem {
            base,
            offset,
            size: 1,
            value,
         } if base == this => (offset, value == u64::from(FULL_PROFILE)),
         Op::Load {
            reg,
            base,
            offset,
            size: 1,
         } if base == this => {
            let full = steps[index + 1..].iter().take(6).any(|next| {
               matches!(next.op, Op::Cmp { reg: tested, value } if tested == reg
                  && value == u64::from(FULL_PROFILE))
            });
            (offset, full)
         },
         _ => continue,
      };
      if offset < MIN_FIELD || offset == user {
         continue;
      }
      let entry = tested.entry(offset).or_default();
      entry.0 += 1;
      entry.1 |= full;
   }
   let mut ranked = tested
      .into_iter()
      .filter(|&(_, (_, full))| full)
      .map(|(offset, (count, _))| (count, offset))
      .collect::<Vec<_>>();
   ranked.sort_unstable_by(|a, b| b.cmp(a));
   let (count, offset) = *ranked
      .first()
      .ok_or_else(|| format!("{:#x} tests no view byte of self", body.start))?;
   if count < MIN_VIEW_TESTS {
      return Err(format!("{:#x} tests self+{offset:#x} only {count} times", body.start));
   }
   if let Some(&(next, other)) = ranked.get(1)
      && next >= count
   {
      return Err(format!(
         "{:#x} tests self+{offset:#x} {count} times and self+{other:#x} {next}",
         body.start
      ));
   }
   Ok(offset)
}

/// The body's own builder call `(site, builder)` and the register holding
/// `self` that the body hands it as its first argument after `out`.
fn builder_self(ix: &Index<'_>, body: &Func<'_>) -> Found<((usize, usize), Reg)> {
   let steps = body.flat_steps();
   let first = ix.isa.slot_arg(0).ok_or("no register for self")?;
   let builder = body
      .calls_at()
      .into_iter()
      .find(|&(_, callee)| {
         ix.func(callee).is_ok_and(|func| {
            func.size() >= MIN_BUILDER
               && func
                  .callers()
                  .one("")
                  .is_ok_and(|caller| caller.start == body.start)
         })
      })
      .ok_or_else(|| format!("{:#x} calls no builder of its own", body.start))?;
   let at = steps
      .iter()
      .position(|step| step.at == builder.0)
      .ok_or("the builder call is not a step")?;
   let this = steps[..at]
      .iter()
      .rev()
      .find_map(|step| {
         match step.op {
            Op::Move { dst, src } if dst == first => Some(src),
            _ => None,
         }
      })
      .ok_or_else(|| format!("{:#x} hands its builder no register", builder.0))?;
   Ok((builder, this))
}

/// The fields of `self`, `func`'s first argument after `out`, that it passes
/// to calls.
fn passed_fields(ix: &Index<'_>, func: &Func<'_>) -> Found<Vec<isize>> {
   let this = ix.isa.slot_arg(0).ok_or("no register for self")?;
   let steps = func.flat_steps();
   let (mut seen, mut loads) = (0, Vec::new());
   flow::follow(ix.isa, &steps, this, |step, holds| {
      seen += 1;
      if let Op::Load {
         reg,
         base,
         offset: offset @ 1..,
         size: 8,
      } = step.op
         && holds(base)
      {
         loads.push((seen, reg, offset));
      }
   });
   let mut passed = loads
      .into_iter()
      .filter(|&(after, loaded, _)| {
         let mut reaches = false;
         flow::follow(ix.isa, &steps[after..], loaded, |step, holds| {
            reaches |=
               flow::calls(step) && (0..4).any(|index| ix.isa.arg(index).is_some_and(holds));
         });
         reaches
      })
      .map(|(.., offset)| offset)
      .collect::<Vec<_>>();
   passed.sort_unstable();
   passed.dedup();
   Ok(passed)
}

/// The id prefix of the profile's More (`...`) button.
const MORE_TRIGGER: &[u8] = b"prof-more-trigger";
/// Steps between the More button's build and the call taking it as a child.
const MAX_CHILD_GAP: usize = 24;
/// The child call converts the element, pushes it and moves the parent out.
const CHILD_CALLS: usize = 3;
const MAX_CHILD: usize = 0x100;

/// Where the profile's action row (Message, Add Friend, More) takes its More
/// button as a child.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProfileActions {
   /// Each `parent.child(more)` call, hooked to push more children after it.
   pub sites: Vec<usize>,
   /// `fn(out, parent, child) -> out`, moving the parent with `child` added.
   pub child: usize,
   /// `fn(parent, &mut AnyElement)`, pushing an element onto the parent.
   pub push:  usize,
}

pub fn probe_actions(ix: &Index<'_>) -> Found<String> {
   let found = actions(ix)?;
   Ok(format!(
      "child {:#x} at {:#x?}, push {:#x}",
      found.child, found.sites, found.push
   ))
}

pub fn actions(ix: &Index<'_>) -> Found<ProfileActions> {
   if !matches!(ix.isa, crate::index::Isa::X86_64 { win64: true }) {
      return Err(format!("no profile action row layout for {:?}", ix.isa));
   }
   let mut builders = ix
      .text(MORE_TRIGGER)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| ix.function(site))
      .map(|func| func.start)
      .collect::<Vec<_>>();
   builders.sort_unstable();
   builders.dedup();
   let more = crate::one("the More button builder", &builders)?;
   let row = ix.func(more)?.callers().one("the action row")?;
   let (out, third) = (
      ix.isa.arg(0).ok_or("no register for the return slot")?,
      ix.isa.arg(2).ok_or("no third argument register")?,
   );
   let steps = row.steps();
   let mut candidates = Vec::new();
   let mut child = None;
   for (index, step) in steps.iter().enumerate() {
      if step.op != Op::Call(more) {
         continue;
      }
      let Some(slot) = steps[..index].iter().rev().take(8).find_map(|step| {
         match step.op {
            Op::Offset { reg, base, offset } if reg == out => Some((base, offset)),
            _ => None,
         }
      }) else {
         continue;
      };
      let after = &steps[index + 1..];
      let Some(next) = after
         .iter()
         .take(MAX_CHILD_GAP)
         .position(|step| matches!(step.op, Op::Call(_)))
      else {
         continue;
      };
      let Op::Call(target) = after[next].op else {
         continue;
      };
      // The element goes in straight from the builder's slot, or copied to
      // another slot of the same frame when the builder returns an option.
      // Only the straight hand-offs name the child call; the copied ones
      // count when they go to the same call.
      let exact = after[..next].iter().any(|step| {
         matches!(step.op, Op::Offset { reg, base, offset } if reg == third && (base, offset) == slot)
      });
      let copied = after[..next].iter().any(|step| {
         matches!(step.op, Op::Offset { reg, base, .. } if reg == third && base == slot.0)
      });
      if exact {
         if child.is_some_and(|known| known != target) {
            return Err(format!(
               "the More button goes to {target:#x} and {:#x}",
               child.unwrap_or_default()
            ));
         }
         child = Some(target);
      }
      if exact || copied {
         candidates.push((target, after[next].at));
      }
   }
   let sites = candidates
      .into_iter()
      .filter(|&(target, _)| Some(target) == child)
      .map(|(_, at)| at)
      .collect::<Vec<_>>();
   let child = child.ok_or_else(|| format!("{:#x} takes no More button as a child", row.start))?;
   let body = ix.func(child)?;
   if body.size() > MAX_CHILD {
      return Err(format!("{child:#x} is too big for a child call"));
   }
   let calls = body.calls();
   if calls.len() != CHILD_CALLS {
      return Err(format!("{child:#x} makes {} calls, not {CHILD_CALLS}", calls.len()));
   }
   Ok(ProfileActions {
      sites,
      child,
      push: calls[1],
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

   /// Runs the locator on the build `SUNBIRD_DISCORD_EXE` names.
   #[test]
   #[ignore = "needs SUNBIRD_DISCORD_EXE"]
   fn locates_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::profile(&ix).unwrap();
      println!("{}", super::probe(&ix).unwrap());
      assert!(found.this < 3);
      assert!(found.user >= super::MIN_FIELD);
      assert!(found.view >= super::MIN_FIELD);
   }
}

/// The element id of the profile's banner.
const BANNER_ID: &[u8] = b"profile-banner";
/// The variant byte picks the card's look in a jump table, then its layout,
/// so the body tests it more than any other byte of `self`.
const MIN_VARIANT_USES: usize = 4;

/// Where the profile's body builds its banner, and which card it draws.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProfileBanner {
   /// The body's call of the banner builder,
   /// `fn(out: &mut Div, &ProfileView, ..) -> out`.
   pub site:    usize,
   /// The banner builder.
   pub builder: usize,
   /// The byte of `ProfileView` saying which card it is: 0 the popout, 1 the
   /// full profile modal, 2 the DM side panel.
   pub variant: isize,
}

/// What `sigscan` prints for the banner locator.
pub fn probe_banner(ix: &Index<'_>) -> Found<String> {
   let found = banner(ix)?;
   Ok(format!(
      "builder {:#x} called at {:#x}, variant at self+{:#x}",
      found.builder, found.site, found.variant
   ))
}

/// The body's one call of the one function loading `"profile-banner"`, and
/// the byte of `self` the body tests most, which the full profile's layout
/// is picked on (`cmp byte [self+variant], 1`).
pub fn banner(ix: &Index<'_>) -> Found<ProfileBanner> {
   let body = profile_body(ix)?;
   let builders = ix
      .text(BANNER_ID)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| ix.function(site))
      .map(|func| func.start)
      .collect::<std::collections::BTreeSet<_>>();
   // The card's layout, which the banner is handed to, loads banner ids of
   // its own, so the banner builder is the first of them the body calls,
   // and only once.
   let mut sites = body
      .calls_at()
      .into_iter()
      .filter(|(_, callee)| builders.contains(callee))
      .collect::<Vec<_>>();
   sites.sort_unstable();
   let &(site, builder) = sites
      .first()
      .ok_or_else(|| format!("{:#x} builds no banner", body.start))?;
   if sites.iter().filter(|&&(_, callee)| callee == builder).count() != 1 {
      return Err(format!("the body calls the banner builder {builder:#x} more than once"));
   }
   let (_, this) = builder_self(ix, &body)?;
   let mut uses = std::collections::BTreeMap::<isize, (usize, bool)>::new();
   for step in body.flat_steps() {
      let (offset, modal) = match step.op {
         Op::CmpMem {
            base,
            offset,
            size: 1,
            value,
         } if base == this => (offset, value == 1),
         Op::Load {
            base,
            offset,
            size: 1,
            ..
         } if base == this => (offset, false),
         _ => continue,
      };
      if offset < MIN_FIELD {
         continue;
      }
      let entry = uses.entry(offset).or_default();
      entry.0 += 1;
      entry.1 |= modal;
   }
   let mut ranked = uses.into_iter().collect::<Vec<_>>();
   ranked.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.1.0));
   let (variant, (count, modal)) = *ranked
      .first()
      .ok_or_else(|| format!("{:#x} tests no byte of self", body.start))?;
   let runner_up = ranked.get(1).map_or(0, |(_, (count, _))| *count);
   if count < MIN_VARIANT_USES || count <= runner_up || !modal {
      return Err(format!(
         "no variant byte: self+{variant:#x} is tested {count} times (next {runner_up}), \
          against 1: {modal}"
      ));
   }
   Ok(ProfileBanner {
      site,
      builder,
      variant,
   })
}
