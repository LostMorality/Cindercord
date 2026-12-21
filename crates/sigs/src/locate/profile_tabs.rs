//! The full profile's tabs and the rows of its "Mutual Servers" tab.

use std::ops::Range;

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
      Step,
      Value,
      flow,
   },
   locate::{
      gpui::gpui,
      mouse_input,
      profile::profile_body,
   },
};

/// The most steps between a value and its use here.
const NEAR: usize = 8;
/// The choice of a tab is a lookup and little else.
const CHOOSE_MAX: usize = 0x80;
/// The least code drawing every kind of tab takes.
const CONTENT_MIN: usize = 0x1000;
/// The smallest field offset which can be the view's own, far past anything a
/// small component keeps.
const FAR_FIELD: isize = 0x1000;

/// How the full profile lists, picks and fills its tabs.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Tabs {
   /// `(out: &mut Vec<{kind: u8, label: SharedString}>, iter) -> out`.
   pub collect: usize,
   /// How the open tab is picked.
   pub choose:  Choose,
   /// The call in the tab's press which follows the store of its kind.
   pub press:   usize,
   /// The stored kind, off the view.
   pub stored:  isize,
   /// The call building the empty `Div` a kind with no content draws.
   pub content: usize,
}

/// Where the open tab's kind is picked out of the listed ones.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum Choose {
   /// `(&self, kinds: *const u8, len) -> kind`, a function of its own.
   Function(usize),
   /// In the render itself, which calls `(&stored, kinds: *const u8, len) ->
   /// bool` here for whether the stored kind is listed, then takes that kind
   /// from its field, or else the first one listed.
   Listed(usize),
}

/// Two calls of the profile's render which lay its tab bar out.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct TabBar {
   /// `() -> f32`, the gap between two tabs in pixels, or `(&zoom) -> f32`,
   /// what that gap is multiplied by.
   pub gap:  usize,
   /// `(out: &mut Div, parent: &mut Div, &mut TabBar) -> out`, which adds the
   /// bar to the profile.
   pub push: usize,
}

/// One row of the "Mutual Servers" tab.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct ServerRow {
   /// `(out, iter) -> out`, the next row.
   pub next:   usize,
   /// `(out: &mut Div, ..) -> out`, the column with the server's name.
   pub column: usize,
   /// Where `iter` keeps its current item.
   pub cursor: isize,
   /// The server's id in an item.
   pub guild:  isize,
}

/// The full profile's render. Since 101966 the binary has a second profile,
/// not shown yet, with tabs of its own.
fn tabs_render<'a>(ix: &'a Index<'_>) -> Found<Func<'a>> {
   let named = ix.literal(b"UserProfileModalV2Tabs");
   named.one("profile tabs").or_else(|err| {
      let calls = profile_body(ix)?.calls();
      let shown = named.iter().map(|func| func.start);
      one("profile tabs", shown.filter(|start| calls.contains(start)))
         .and_then(|start| ix.func(start))
         .map_err(|other| format!("{err}; {other}"))
   })
}

pub fn tabs(ix: &Index<'_>) -> Found<Tabs> {
   let render = tabs_render(ix)?;
   let labels = ix.literal(b"BOTS_DATA_ACCESS_TAB");
   if labels.is_empty() {
      return Err("no profile tab labels".into());
   }
   let (press, stored) = press(ix)?;
   let listers = labels.callers();
   let callees = render.calls();
   let collect = one(
      "profile tab list",
      callees.iter().copied().filter(|&callee| {
         ix.function(callee).is_some_and(|func| {
            let calls = func.calls();
            listers.iter().any(|lister| calls.contains(&lister.start))
         })
      }),
   )?;
   let mut chosen = callees
      .iter()
      .copied()
      .filter(|&callee| {
         ix.function(callee).is_some_and(|func| {
            func.size() < CHOOSE_MAX
               && func
                  .steps()
                  .iter()
                  .any(|step| matches!(step.op, Op::Offset { offset, .. } if offset == stored))
         })
      })
      .peekable();
   let choose = if chosen.peek().is_some() {
      Choose::Function(one("open profile tab", chosen)?)
   } else {
      Choose::Listed(listed(ix, &render, stored)?)
   };
   Ok(Tabs {
      collect,
      choose,
      press,
      stored,
      content: content(ix, &render)?,
   })
}

/// The render's call asking whether the kind `stored` off its view is listed:
/// it takes that field's address, which the render then reads the kind from.
fn listed(ix: &Index<'_>, render: &Func<'_>, stored: isize) -> Found<usize> {
   let first = ix.isa.arg(0).ok_or("no first argument register")?;
   let steps = render.steps();
   let found = steps.iter().enumerate().filter_map(|(at, step)| {
      let Op::Offset { reg: field, offset, .. } = step.op else {
         return None;
      };
      if offset != stored {
         return None;
      }
      let near = &steps[at + 1..steps.len().min(at + 1 + 2 * NEAR)];
      let call = near.iter().position(|step| matches!(step.op, Op::Call(_)))?;
      let passed = field == first
         || near[..call]
            .iter()
            .any(|step| matches!(step.op, Op::Move { dst, src } if dst == first && src == field));
      let spilled = near[..call].iter().find_map(|step| {
         match step.op {
            Op::Store {
               value: Value::Reg(value),
               base,
               offset,
               size: 8,
            } if value == field && ix.isa.is_frame(base) => Some((base, offset)),
            _ => None,
         }
      });
      let mut kept = field;
      let read = near[call..].iter().any(|step| {
         match step.op {
            Op::Load {
               reg,
               base,
               offset,
               size: 8,
            } if Some((base, offset)) == spilled => {
               kept = reg;
               false
            },
            Op::Load {
               base,
               offset: 0,
               size: 1,
               ..
            } => base == kept,
            _ => false,
         }
      });
      (passed && read).then_some(near[call].at)
   });
   one("listed profile tab", found)
}

/// Finds the bar and its gap.
///
/// The bar's type name stands in its `into_any_element`, which the push calls
/// before GPUI's own. The gap is the first length after the list of tabs that
/// is asked for without an argument, or the zoom of the first one read out of
/// a table there.
pub fn bar(ix: &Index<'_>) -> Found<TabBar> {
   let render = tabs_render(ix)?;
   let collect = tabs(ix)?.collect;
   let into_any = ix
      .literal(b"leyline::hosted::tabs::TabBar")
      .iter()
      .map(|func| func.start)
      .collect::<Vec<_>>();
   let calls = render.calls_at();
   let listed = one(
      "profile tab listing",
      calls
         .iter()
         .filter_map(|&(site, callee)| (callee == collect).then_some(site)),
   )?;
   let push = one(
      "profile tab bar push",
      calls
         .iter()
         .filter(|&&(site, _)| site > listed)
         .filter_map(|&(site, callee)| {
            let inner = ix.function(callee)?.calls();
            into_any
               .iter()
               .any(|func| inner.contains(func))
               .then_some(site)
         }),
   )?;
   let gap = calls
      .iter()
      .filter(|&&(site, _)| (listed..push).contains(&site))
      .find(|&&(_, callee)| {
         ix.function(callee)
            .is_some_and(|func| takes_nothing(ix, &func))
      })
      .map(|&(site, _)| site)
      .or_else(|| scaled_gap(ix, &render, listed..push))
      .ok_or("the profile's tabs ask for no gap")?;
   Ok(TabBar { gap, push })
}

/// The call in `range` for the zoom which a spacing just read out of its
/// table is multiplied by:
///
/// ```text
/// movss xmm7, [rcx + rax*4]
/// lea   rcx, [zoom]
/// call  zoom_of
/// nop
/// mulss xmm7, xmm0
/// ```
fn scaled_gap(ix: &Index<'_>, render: &Func<'_>, range: Range<usize>) -> Option<usize> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return None;
   }
   let code = ix.image.read(range.start, range.end - range.start)?;
   let code = Decoder::with_ip(64, code, range.start as u64, DecoderOptions::NONE)
      .into_iter()
      .filter(|insn| insn.mnemonic() != Mnemonic::Nop)
      .collect::<Vec<_>>();
   let calls = render.calls_at();
   code
      .windows(2)
      .enumerate()
      .filter(|(_, pair)| {
         pair[0].mnemonic() == Mnemonic::Call
            && pair[1].mnemonic() == Mnemonic::Mulss
            && pair[1].op1_kind() == OpKind::Register
            && pair[1].op1_register() == Register::XMM0
      })
      .find(|&(at, pair)| {
         code[at.saturating_sub(NEAR)..at].iter().any(|insn| {
            insn.mnemonic() == Mnemonic::Movss
               && insn.op0_register() == pair[1].op0_register()
               && insn.op1_kind() == OpKind::Memory
               && insn.memory_index() != Register::None
               && insn.memory_index_scale() == 4
         })
      })
      .and_then(|(_, pair)| usize::try_from(pair[0].ip()).ok())
      .filter(|&at| calls.iter().any(|&(site, _)| site == at))
}

/// Whether `func` is short and fills its first argument register itself.
fn takes_nothing(ix: &Index<'_>, func: &Func<'_>) -> bool {
   let Some(first) = ix.isa.arg(0) else {
      return false;
   };
   func.size() < CHOOSE_MAX
      && func.steps().iter().take(NEAR).find_map(|step| {
         match step.op {
            Op::Addr { reg, .. } => Some(reg == first),
            Op::Other => None,
            _ => Some(false),
         }
      }) == Some(true)
}

/// The call after the store of the pressed tab's kind, and that field.
fn press(ix: &Index<'_>) -> Found<(usize, isize)> {
   let presses = ix.literal(b"PRESS_SECTION");
   one("profile tab store", presses.iter().flat_map(stores_kind))
}

/// Each store of a kind far into the view in `func`, with the call after it.
fn stores_kind(func: &Func<'_>) -> Vec<(usize, isize)> {
   let steps = func.steps();
   let found = steps.iter().enumerate().filter_map(|(at, step)| {
      let Op::Store {
         value: Value::Reg(_),
         offset,
         size: 1,
         ..
      } = step.op
      else {
         return None;
      };
      let call = steps[at + 1..]
         .iter()
         .take(NEAR)
         .find(|step| matches!(step.op, Op::Call(_)))?;
      (offset > FAR_FIELD).then_some((call.at, offset))
   });
   found.collect()
}

/// The kinds' jump table starts at the arm right after its jump, which builds
/// an empty `Div` for the kind with no tab. The table is the render's, or since
/// 101966 that of a function of its own.
fn content(ix: &Index<'_>, render: &Func<'_>) -> Found<usize> {
   let div_new = gpui(ix)?.div_new;
   let mut found = empty_arms(ix, render, div_new);
   if found.is_empty() {
      let mut callees = render.calls();
      callees.sort_unstable();
      callees.dedup();
      found = callees
         .into_iter()
         .filter_map(|callee| ix.function(callee))
         .filter(|func| func.size() >= CONTENT_MIN)
         .flat_map(|func| empty_arms(ix, &func, div_new))
         .collect();
   }
   one("empty profile tab", found.into_iter())
}

/// Each call of `div_new` that starts the arm a jump table has for its first
/// value, the arm right after the jump where the table can't be read.
fn empty_arms(ix: &Index<'_>, func: &Func<'_>, div_new: usize) -> Vec<usize> {
   let steps = func.steps();
   steps
      .iter()
      .enumerate()
      .filter(|(_, step)| flow::jumps_away(step))
      .filter_map(|(at, _)| {
         let first = mouse_input::tables(&steps[at.saturating_sub(NEAR)..at])
            .last()
            .and_then(|table| mouse_input::target(ix, func, table, 0))
            .and_then(|arm| steps.iter().position(|step| step.at == arm))
            .unwrap_or(at + 1);
         steps
            .get(first..)?
            .iter()
            .take(2 * NEAR)
            .find(|step| matches!(step.op, Op::Call(_)))
            .filter(|step| step.op == Op::Call(div_new))
            .map(|step| step.at)
      })
      .collect()
}

pub fn server_row(ix: &Index<'_>) -> Found<ServerRow> {
   let row = ix
      .literal(b"profile-mutual-guild-menu")
      .one("mutual server row")?;
   let steps = row.steps();
   let menu = ix.text(b"profile-mutual-guild-menu");
   let key = steps
      .iter()
      .position(|step| matches!(step.op, Op::Addr { target, .. } if menu.contains(&target)))
      .ok_or("the mutual server row names no menu")?;
   let column = steps[..key]
      .iter()
      .rev()
      .filter_map(|step| {
         match step.op {
            Op::Call(callee) => Some(callee),
            _ => None,
         }
      })
      .find(|&callee| {
         ix.function(callee).is_some_and(|func| {
            let mut callers = func
               .callers()
               .iter()
               .map(|caller| caller.start)
               .collect::<Vec<_>>();
            callers.dedup();
            callers == [row.start]
         })
      })
      .ok_or("the mutual server row builds no name column of its own")?;
   let (cursor, guild) = item(ix, &steps, key)?;
   Ok(ServerRow {
      next: row.start,
      column,
      cursor,
      guild,
   })
}

/// Where the row's iterator keeps its item, and the item the id which the
/// menu's call at `key` takes last.
fn item(ix: &Index<'_>, steps: &[Step], key: usize) -> Found<(isize, isize)> {
   let last = ix.isa.arg(3).ok_or("no fourth argument register")?;
   let id = steps[key..]
      .iter()
      .take(NEAR)
      .find_map(|step| {
         match step.op {
            Op::Move { dst, src } if dst == last => Some(src),
            _ => None,
         }
      })
      .or_else(|| inlined_id(&steps[key..]))
      .ok_or("the mutual server menu takes no id")?;
   let (item, guild) = steps
      .iter()
      .find_map(|step| {
         match step.op {
            Op::Load {
               reg,
               base,
               offset,
               size: 8,
            } if reg == id => Some((base, offset)),
            _ => None,
         }
      })
      .ok_or("the mutual server row loads no id")?;
   let iter = ix.isa.arg(1).ok_or("no second argument register")?;
   let cursor = steps
      .iter()
      .find_map(|step| {
         match step.op {
            Op::Load {
               reg,
               base,
               offset,
               size: 8,
            } if reg == item && base == iter => Some(offset),
            _ => None,
         }
      })
      .ok_or("the mutual server row reads no item")?;
   Ok((cursor, guild))
}

/// Newer builds inline the menu: the key goes into its struct, then its
/// length, then the id, from the register the menu took last before.
fn inlined_id(from_key: &[Step]) -> Option<Reg> {
   let [load, keep, rest @ ..] = from_key else {
      return None;
   };
   let Op::Addr { reg: key, .. } = load.op else {
      return None;
   };
   let Op::Store {
      value: Value::Reg(kept),
      base,
      offset: at,
      size: 8,
   } = keep.op
   else {
      return None;
   };
   if kept != key {
      return None;
   }
   let [len, id, ..] = rest else {
      return None;
   };
   let len_kept = matches!(len.op, Op::Store {
      value: Value::Imm(_),
      base: len_base,
      offset,
      size: 8,
   } if len_base == base && offset == at + 8);
   let Op::Store {
      value: Value::Reg(id),
      base: id_base,
      offset,
      size: 8,
   } = id.op
   else {
      return None;
   };
   (len_kept && id_base == base && offset > at + 8 && id != key).then_some(id)
}

fn one<T: PartialEq + std::fmt::Debug>(what: &str, found: impl Iterator<Item = T>) -> Found<T> {
   let mut all = Vec::new();
   for item in found {
      if !all.contains(&item) {
         all.push(item);
      }
   }
   match all.len() {
      1 => Ok(all.remove(0)),
      _ => Err(format!("{what}: {} candidates, {all:x?}", all.len())),
   }
}
