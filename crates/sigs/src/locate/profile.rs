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
      Step,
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
/// The render of a profile with a theme of its own swaps the theme around that.
const MAX_THEMED: usize = 0x400;
/// Where a win64 call's sixth argument sits on the caller's stack: past the
/// 32-byte home space and the fifth argument.
const SIXTH_ARG: isize = 0x28;
/// Fields of `ProfileView` sit past its header and theme state, well into the
/// struct.
const MIN_FIELD: isize = 0x100;
/// How many calls up from the body's caller its render is looked for: the
/// text style's helper, then the render.
const MAX_WRAPPERS: usize = 4;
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
/// The one small caller of the one function loading `QUICK_DM`, or, where the
/// body takes `self` first, the function up its callers that reads the
/// profile itself; and the user id field, the first field of `self` the body
/// hands a lookup.
pub fn profile(ix: &Index<'_>) -> Found<Profile> {
   let body = profile_body(ix)?;
   let wrapper = render_of(&body)?;
   if !wrapper.calls().contains(&body.start) {
      return Err(format!(
         "{:#x} reaches the profile body only through a jump",
         wrapper.start
      ));
   }
   let (render, this) = if own_self(ix, &body).is_some() {
      (outer_render(ix, wrapper)?, 0)
   } else {
      let this = this_argument(ix, &wrapper)?;
      (wrapper, this)
   };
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

/// What names the element for `body`: its one caller, or since 101966, where a
/// themed profile wraps that caller, the one its other callers call as well.
fn render_of<'a>(body: &Func<'a>) -> Found<Func<'a>> {
   body.callers().one("the profile body's caller").or_else(|err| {
      let callers = body.callers();
      callers
         .iter()
         .find(|render| {
            render.size() <= MAX_RENDER
               && callers.iter().all(|caller| {
                  caller.start == render.start
                     || caller.size() <= MAX_THEMED && caller.calls().contains(&render.start)
               })
         })
         .cloned()
         .ok_or(err)
   })
}

/// The profile's body: the one function loading `QUICK_DM` with one small
/// caller, the render.
pub(super) fn profile_body<'a>(ix: &'a Index<'_>) -> Found<Func<'a>> {
   let bodies = ix
      .text(QUICK_DM)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| ix.function(site))
      .filter(|body| {
         render_of(body).is_ok_and(|render| render.size() <= MAX_RENDER)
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

/// `ProfileView`'s render above `wrapper`, which names the element and calls
/// the body: the nearest function up the callers that reads fields of its
/// first argument after `out`, the text style and window helpers between them
/// only passing `self` on.
fn outer_render<'a>(ix: &'a Index<'_>, wrapper: Func<'a>) -> Found<Func<'a>> {
   let mut passed = std::collections::BTreeSet::from([wrapper.start]);
   let mut level = vec![wrapper];
   for _ in 0..MAX_WRAPPERS {
      let mut above = std::collections::BTreeSet::new();
      for func in &level {
         above.extend(func.callers().iter().map(|caller| caller.start));
      }
      level = above
         .into_iter()
         .filter(|start| passed.insert(*start))
         .map(|start| ix.func(start))
         .collect::<Found<Vec<_>>>()?;
      let renders = level
         .iter()
         .filter(|func| reads_self(ix, func))
         .map(|func| func.start)
         .collect::<Vec<_>>();
      if !renders.is_empty() {
         return ix.func(crate::one("the profile's render", &renders)?);
      }
   }
   Err("no caller of the profile body reads the profile".to_owned())
}

/// Whether `func` loads a field of its first argument after `out`, as far in
/// as `ProfileView`'s own fields sit.
fn reads_self(ix: &Index<'_>, func: &Func<'_>) -> bool {
   let Some(first) = ix.isa.slot_arg(0) else {
      return false;
   };
   let mut reads = false;
   flow::follow(ix.isa, &func.flat_steps(), first, |step, holds| {
      reads |= matches!(
         step.op,
         Op::Load { base, offset, .. } if offset >= MIN_FIELD && holds(base)
      );
   });
   reads
}

/// The register the body keeps `self` in, when that is its first argument
/// after `out` or, since 101966, one off its caller's stack: the body reads the
/// profile's one-byte fields off it.
fn own_self(ix: &Index<'_>, body: &Func<'_>) -> Option<Reg> {
   let first = ix.isa.slot_arg(0)?;
   let steps = body.flat_steps();
   let moved = steps.iter().find_map(|step| {
      match step.op {
         Op::Move { dst, src } if src == first => Some(dst),
         _ => None,
      }
   });
   moved
      .filter(|&kept| reads_views(&steps, kept))
      .or_else(|| {
         let mut stacked = steps.iter().filter_map(|step| {
            match step.op {
               Op::Load { reg, base, size: 8, .. } if ix.isa.is_frame(base) => Some(reg),
               _ => None,
            }
         });
         stacked.find(|&kept| reads_views(&steps, kept))
      })
}

/// Whether `steps` read one-byte fields off `kept` as often as the body reads
/// the profile's.
fn reads_views(steps: &[Step], kept: Reg) -> bool {
   let reads = steps
      .iter()
      .filter(|step| {
         matches!(
            step.op,
            Op::CmpMem { base, offset, size: 1, .. } | Op::Load { base, offset, size: 1, .. }
               if base == kept && offset >= MIN_FIELD
         )
      })
      .count();
   reads >= MIN_VIEW_TESTS
}

/// The register the stack pointer lives in.
fn stack_pointer(ix: &Index<'_>) -> Found<u8> {
   match ix.isa {
      crate::index::Isa::X86_64 { win64: true } => Ok(4),
      isa => Err(format!("no profile render layout for {isa:?}")),
   }
}

/// The user id field: the body loads one field of `self` into the first
/// argument of a call, the profile store's lookup. Where the body hands `self`
/// to a builder first, the builder must pass the same field on as well. Also
/// the register the body keeps `self` in.
fn user_field(ix: &Index<'_>, body: &Func<'_>) -> Found<(isize, u8)> {
   let steps = body.flat_steps();
   let first = ix.isa.slot_arg(0).ok_or("no register for self")?;
   let (builder, this) = match own_self(ix, body) {
      Some(this) => (None, this),
      None => builder_self(ix, body).map(|(builder, this)| (Some(builder), this))?,
   };
   let after = match builder {
      Some((site, _)) => {
         let at = steps
            .iter()
            .position(|step| step.at == site)
            .ok_or("the builder call is not a step")?;
         &steps[at + 1..]
      },
      None => &steps[..],
   };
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
   if let Some((_, builder)) = builder {
      let passed = passed_fields(ix, &ix.func(builder)?)?;
      if !passed.contains(&user) {
         return Err(format!(
            "the body looks up self+{user:#x}, its builder passes {passed:#x?}"
         ));
      }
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
            (offset, picks_full(&steps[index + 1..], reg))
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

/// Whether `after` soon compares `reg` with [`FULL_PROFILE`].
fn picks_full(after: &[Step], reg: Reg) -> bool {
   after.iter().take(6).any(|next| {
      matches!(next.op, Op::Cmp { reg: tested, value } if tested == reg
         && value == u64::from(FULL_PROFILE))
   })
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
   // Since 2.0.101966 a second profile, built on Discord's own elements,
   // draws the same button. Only the GPUI row hands it to a child call.
   let rows = ix
      .func(more)?
      .callers()
      .iter()
      .map(|row| action_row(ix, row, more))
      .collect::<Vec<_>>();
   let mut refused = Vec::new();
   let mut found = Vec::new();
   for row in rows {
      match row {
         Ok(row) => found.push(row),
         Err(reason) => refused.push(reason),
      }
   }
   let count = found.len();
   match (found.pop(), count) {
      (Some(row), 1) => Ok(row),
      (None, _) if !refused.is_empty() => Err(refused.join("; ")),
      _ => Err(format!("the action row matched {count} times")),
   }
}

/// The calls in `row` that take the button `more` builds as a child.
fn action_row(ix: &Index<'_>, row: &Func<'_>, more: usize) -> Found<ProfileActions> {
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
/// is picked on (`cmp byte [self+variant], 1`, or a load compared against 1
/// since 101966).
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
   let this = match own_self(ix, &body) {
      Some(this) => this,
      None => builder_self(ix, &body)?.1,
   };
   let mut uses = std::collections::BTreeMap::<isize, (usize, bool)>::new();
   let steps = body.flat_steps();
   for (index, step) in steps.iter().enumerate() {
      let (offset, modal) = match step.op {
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
         } if base == this => (offset, picks_full(&steps[index + 1..], reg)),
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
