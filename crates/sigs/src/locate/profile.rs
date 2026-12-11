//! The profile surfaces wave 2 hooks (B4): what draws a user's profile, in
//! the popout, the full profile modal and the DM sidebar.
//!
//! `ProfileView`'s render is a small function that calls the profile's body
//! (`nav/profile/render.rs`) with the element id `"profile"` and turns what it
//! builds into an `AnyElement`. Hooking that small function puts the plugins'
//! sections, buttons and nickname icons under the whole profile card.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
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
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let found = profile(ix)?;
   Ok(format!(
      "render {:#x}, self is argument {}, user id at self+{:#x}",
      found.render, found.this, found.user
   ))
}

/// The profile's render, the one small caller of the one function loading
/// `QUICK_DM`, and the user id field, the one field of `self` the body hands
/// a lookup right after its builder, which the builder also passes on.
pub fn profile(ix: &Index<'_>) -> Found<Profile> {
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
   let body = ix.func(crate::one("the profile body", &bodies)?)?;
   let render = body.callers().one("the profile body's caller")?;
   if !render.calls().contains(&body.start) {
      return Err(format!(
         "{:#x} reaches the profile body only through a jump",
         render.start
      ));
   }
   let this = this_argument(ix, &render)?;
   let user = user_field(ix, &body)?;
   crate::locate::entry_hookable(ix, render.start)?;
   Ok(Profile {
      render: render.start,
      this,
      user,
   })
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
/// the same field on as well.
fn user_field(ix: &Index<'_>, body: &Func<'_>) -> Found<isize> {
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
   Ok(user)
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
   }
}
