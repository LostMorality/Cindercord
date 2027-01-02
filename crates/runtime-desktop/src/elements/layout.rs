//! Container rules, written into each `Div`'s style as its layout begins,
//! with its place among its parent's children when it is one of them. `svg`
//! rules are written into an `Svg`'s style as its layout begins, and `node`
//! rules into the finished style any other element hands the layout engine,
//! each while a `Div` lays it out inside it. A `::before` and an
//! `::after` are `Div`s of their own, put first and last among a container's
//! children as its layout begins, which GPUI lays out, paints and drops with
//! it.
//!
//! Lengths in `px` are written as rems, a 16th of one at 100% zoom, so they
//! follow Discord's zoom as its own sizes do.

use std::{
   cell::{
      Cell,
      LazyCell,
   },
   ops::Range,
   ptr,
   rc::Rc,
   sync::{
      Once,
      PoisonError,
      atomic::Ordering,
   },
};

use phoenix_sigs::locate::{
   elements::NodeStyle,
   gpui_layout::StyleOffsets,
};
use phoenix_themes::elements::{
   Sheet,
   props::{
      Axis,
      Block,
      Edges,
      Flex,
      Gradient,
      Join,
      Len,
      Overflow,
      Placement,
      Prop,
      Region,
      Sizes,
   },
   rules::Rule,
   selector::{
      Level,
      NameSet,
      Target,
   },
};

use crate::{
   elements::{
      Call,
      FOUND,
      Found,
      Hook,
      InEffect,
      guard,
      image,
      inspecting,
      lays_out,
      letters::{
         self,
         Lettering,
      },
      look::{
         self,
         Look,
      },
      path::{
         self,
         DEEPEST,
         FRAMES,
         Frame,
         Stack,
      },
      region,
      seen,
      sheet,
      tint,
   },
   gpui::{
      self,
      SharedString,
      Style,
   },
   mana_theme::color_to_hsla,
};

pub static DIV: Hook = hook!("div layout", lay_out_div);
pub static NODE: Hook = hook!("layout request", request_layout);
pub static SVG: Hook = hook!("svg layout", lay_out_svg);

thread_local! {
   /// Whether a message's row is being laid out, while a plugin draws in them.
   static IN_ROW: Cell<bool> = const { Cell::new(false) };
   /// Whether what a plugin drew for a message's text is being laid out, with
   /// the text itself unseen in it.
   static IN_BODY: Cell<bool> = const { Cell::new(false) };
   /// The window the outermost `Div` on this thread is being laid out in, 0
   /// between layouts.
   static WINDOW: Cell<usize> = const { Cell::new(0) };
   /// How many added `::before` and `::after` are being laid out: no rule
   /// applies inside one.
   static ADDING: Cell<u32> = const { Cell::new(0) };
   /// The rem size the layout engine was last handed.
   static REM: Cell<f32> = const { Cell::new(16.0) };
   /// The scale of the display it was last handed.
   static SCALE: Cell<f32> = const { Cell::new(1.0) };
}

/// The ID of the workspace's body, under its title bar.
const BODY: &[u8] = b"app-body";
/// What Discord's ids are from its first summer on, which no pointer and no
/// text in an entry is.
pub(super) const SNOWFLAKES: Range<u64> = 1 << 56..1 << 61;
/// `Option<ElementId>`'s `None`.
const NO_ID: u8 = 0xFF;

/// What `px` pixels at 100% zoom come to at the rem size the layout engine
/// was last handed, for what is painted, which takes no rems.
pub fn at_zoom(px: f32) -> f32 {
   px * REM.try_with(Cell::get).unwrap_or(16.0) / 16.0
}

/// What a length covers of the display it is laid out for, when it is in
/// pixels.
pub fn on_display(len: Len) -> Option<f32> {
   let px = match len {
      Len::Px(px) => at_zoom(px),
      Len::Dpx(px) => px,
      _ => return None,
   };
   Some(px * SCALE.try_with(Cell::get).unwrap_or(1.0))
}

fn adding() -> bool {
   ADDING.try_with(Cell::get).is_ok_and(|count| count > 0)
}

/// `(engine, &mut Style, rem, scale, children, count)`, the rem size and
/// scale floats. Later builds take the node's key ahead of the style.
///
/// # Safety
/// `call` is Discord's, of the layout engine's entry.
unsafe fn request_layout(call: Call) -> usize {
   let Some(found) = FOUND.get() else {
      // SAFETY: the caller's call.
      return unsafe { NODE.pass(&call) };
   };
   let keyed = found.nodes.keyed;
   let style = 1 + usize::from(keyed);
   let rem = call.float(0, style + 1);
   if (4.0..=256.0).contains(&rem) {
      let _ = REM.try_with(|cell| cell.set(rem));
   }
   let scale = call.float(1, style + 1);
   if (0.5..=5.0).contains(&scale) {
      let _ = SCALE.try_with(|cell| cell.set(scale));
   }
   let (children, count) = (call.int(style + 1, 2), call.int(style + 2, 2));
   // Keyed builds bring texts and other measured boxes here too, which hand it
   // an empty slice of their own rather than the window's buffer.
   if !keyed || (children, count) != (align_of::<u64>(), 0) {
      // SAFETY: the style the engine is handed, `&mut Style`, and the number
      // of children.
      guard("styling a layout node", || unsafe { style_node(call.int(style, 0), count) });
   }
   // SAFETY: the caller's call.
   unsafe { NODE.pass(&call) }
}

/// `(window, global_id, app, svg)`.
///
/// # Safety
/// `call` is Discord's, of `Svg`'s layout.
unsafe fn lay_out_svg(call: Call) -> usize {
   // SAFETY: the window and the `Svg` being laid out.
   guard("styling an svg", || unsafe { style_svg(call.x[0], call.x[3]) });
   // SAFETY: the caller's call.
   unsafe { SVG.pass(&call) }
}

/// The rules in effect if any ends in `target`, and the ID stack of `window`,
/// unless an added element is being laid out.
///
/// # Safety
/// `window` is null or the live window being laid out.
unsafe fn leaf_rules(
   target: Target,
   window: usize,
) -> Option<(Rc<InEffect>, &'static Found, Stack<'static>)> {
   let sheet = sheet(|sheet| sheet.index.any_ending_in(target)).filter(|_| !adding())?;
   let found = FOUND.get()?;
   // SAFETY: forwarded from the caller.
   let stack = unsafe { found.stack(window) }?;
   Some((sheet, found, stack))
}

/// Writes the `svg` rules that match an `Svg` into its base style.
///
/// # Safety
/// `window` is the window laying out `svg`.
unsafe fn style_svg(window: usize, svg: usize) {
   // SAFETY: the caller's window.
   let Some((sheet, found, stack)) =
      (unsafe { leaf_rules(Target::Svg, window) }).filter(|_| svg != 0)
   else {
      return;
   };
   let base = LazyCell::new(|| {
      // SAFETY: the `Svg`'s boxed base style, where `svg_layout` found it.
      let boxed =
         unsafe { (svg as *const u8).add(found.svg.style_box).cast::<*mut u8>().read_unaligned() };
      // SAFETY: as read there.
      unsafe { Boxed::open(boxed, found) }
   });
   leaf(&sheet, stack, Target::Svg, None, None, |rule| {
      if let Some(base) = &*base {
         write(&base.style, base.under, color(&rule.props), rule.props.iter());
      }
   });
}

/// Runs `apply` for each rule of `sheet` ending in `target` that matches a
/// leaf a `Div` is laying out inside it: its path is the `Div`'s, then any
/// names pushed since, then the leaf, which has no place. A layout request
/// with `count` children, as many as the `Div` has, is the `Div`'s own.
/// `width` is the leaf's as Discord gave it, before any rule wrote it.
fn leaf(
   sheet: &Sheet,
   stack: Stack<'_>,
   target: Target,
   count: Option<usize>,
   width: Option<u32>,
   apply: impl FnMut(&Rule),
) {
   let _ = FRAMES.try_with(|frames| {
      let frames = frames.try_borrow().ok()?;
      // SAFETY: the `Div` whose layout is under way, which has laid out its
      // children by the time it asks for its own box.
      let own = |parent: &Frame, count| unsafe { crate::views::children(parent.div as *mut u8) }
         .is_none_or(|children| children.len() == count);
      let parent = frames.last().filter(|parent| count.is_none_or(|count| !own(parent, count)))?;
      let pushed = || stack.names(parent.id_len.min(stack.len()));
      let mut names = parent.names;
      pushed().for_each(|name| names.insert_name(name));
      let mut rules = sheet
         .index
         .ending_in(target)
         .map(|number| &sheet.rules[number as usize])
         .filter(|rule| names.contains(&rule.required))
         .peekable();
      rules.peek()?;
      let mut levels = [Level::EMPTY; DEEPEST];
      let mut count = path::read(&frames, stack, &mut levels)?;
      for (name, target) in pushed().map(|name| (name, Target::Div)).chain([(&[][..], target)]) {
         *levels.get_mut(count)? = Level {
            name,
            target,
            container: false,
            width: width.filter(|_| target == Target::Node),
            ..Level::EMPTY
         };
         count += 1;
      }
      rules.filter(|rule| rule.selector.matches(&levels[..count])).for_each(apply);
      Some(())
   });
}

/// Writes the `node` rules that match a box a `Div` is laying out as one of
/// its children into the full `Style` it hands the layout engine.
///
/// # Safety
/// `style` is the full `Style` being handed to the layout engine with `count`
/// children.
unsafe fn style_node(style: usize, count: usize) {
   let window = WINDOW.try_with(Cell::get).unwrap_or(0);
   // SAFETY: the window this thread lays out, 0 for none.
   let Some((sheet, found, stack)) =
      (unsafe { leaf_rules(Target::Node, window) }).filter(|_| style != 0)
   else {
      return;
   };
   // SAFETY: the caller's `Style`, whose width is eight bytes there.
   let width = unsafe {
      (style as *const u8).add(found.nodes.style.size[0]).cast::<[u32; 2]>().read_unaligned()
   };
   let mut hidden = false;
   leaf(&sheet, stack, Target::Node, Some(count), whole_width(width), |rule| {
      // SAFETY: the caller's `Style`, whose fields `nodes.style` holds.
      hidden = unsafe { write_node(style as *mut u8, &found.nodes.style, &rule.props, hidden) };
   });
   if hidden {
      // SAFETY: as above.
      unsafe { write_node(style as *mut u8, &found.nodes.style, &OUT_OF_SIGHT, false) };
   }
}

/// The width a full `Style` holds as `[tag, number]`, if that is a whole
/// number of pixels, give or take what a sum of floats is off by.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "a whole number from 0 to 4096"
)]
fn whole_width([tag, number]: [u32; 2]) -> Option<u32> {
   const OFF: f32 = 0.05;
   let px = f32::from_bits(number);
   let whole = px.round();
   (tag == 0 && (0.0..=4096.0).contains(&whole) && (px - whole).abs() <= OFF)
      .then_some(whole as u32)
}

/// `(window, inspector_id, closure) -> LayoutId`, the closure's first word the
/// `Div`. Gives the `Div` a frame for as long as its layout runs, and writes
/// its rules before Discord reads its style or its children.
///
/// # Safety
/// `call` is Discord's, of a `Div`'s layout.
unsafe fn lay_out_div(call: Call) -> usize {
   let mut leave = Leave::default();
   // SAFETY: the caller's call.
   guard("styling a container", || leave = unsafe { enter(&call) });
   let _leave = leave;
   // SAFETY: the caller's call.
   unsafe { DIV.pass(&call) }
}

/// What a `Div`'s layout undoes as it ends: its frame, and the count of added
/// elements being laid out.
#[derive(Default)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per thing to undo")]
struct Leave {
   depth:  Option<usize>,
   adding: bool,
   /// It is a message's row, the outermost.
   row:    bool,
   /// A message's text in it was swapped.
   body:   bool,
   /// The friends page's rows count it among the containers under way.
   friend: bool,
   /// Plugins' trees count it the same way.
   tree:   bool,
}

impl Drop for Leave {
   fn drop(&mut self) {
      let Self {
         depth,
         adding,
         row,
         body,
         friend,
         tree,
      } = *self;
      #[cfg(x86_desktop)]
      if friend {
         crate::friend_requests::laid_out();
      }
      #[cfg(not(x86_desktop))]
      let _ = (friend, tree);
      #[cfg(x86_desktop)]
      if tree {
         crate::box_trees::leave();
      }
      if row {
         let _ = IN_ROW.try_with(|cell| cell.set(false));
      }
      if body {
         let _ = IN_BODY.try_with(|cell| cell.set(false));
      }
      if depth.is_none() && !adding {
         return;
      }
      guard("leaving a container", || {
         if let Some(depth) = depth {
            let _ = FRAMES.try_with(|frames| frames.try_borrow_mut().map(|mut f| f.truncate(depth)));
            if depth == 0 {
               let _ = WINDOW.try_with(|cell| cell.set(0));
            }
         }
         if adding {
            let _ = ADDING.try_with(|cell| cell.set(cell.get().saturating_sub(1)));
         }
      });
   }
}

/// Gives the `Div` of `call` a frame, at its place among its parent's
/// children when it is one of them, and writes its rules; none while no rule
/// in effect needs one, nor for an added `::before` or `::after`, inside which
/// no rule applies.
///
/// # Safety
/// `call` is Discord's, of a `Div`'s layout.
#[expect(clippy::too_many_lines, reason = "one step per thing that reads the layout")]
unsafe fn enter(call: &Call) -> Leave {
   let mut leave = Leave::default();
   let inspecting = inspecting();
   let styling = sheet(lays_out).is_some();
   let lensing = super::lensing();
   let room = crate::rail_row::placement();
   let marking = crate::edits::clicking();
   let reacting = crate::reactors::wanted();
   let pinning = crate::pins::wanted();
   let treeing = crate::box_trees::wanted();
   let fielding = super::reads_fields();
   let bannering = crate::profile::reads_banner();
   let dating = super::dates_friends();
   let bodying = crate::bodies::wanted();
   let pressing = crate::toolbar::native();
   #[cfg(x86_desktop)]
   if crate::simplified_permissions::folding() {
      crate::simplified_permissions::laying_out(call.x[0]);
   }
   if adding()
      || !(inspecting
         || styling
         || marking
         || reacting
         || pinning
         || treeing
         || fielding
         || bannering
         || dating
         || bodying
         || pressing
         || lensing
         || room.is_some())
   {
      return leave;
   }
   let [window, _, env, ..] = call.x;
   // SAFETY: the closure whose first word is the `Div` being laid out.
   let div = if env == 0 { ptr::null_mut() } else { unsafe { *(env as *const *mut u8) } };
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   if lensing
      // SAFETY: as above.
      && let Some((interactivity, name, _)) = unsafe { own_name(window, div) }
   {
      // SAFETY: as above, with what the `Div` boxes.
      unsafe { super::lens::lay_out(window, div, interactivity, name) };
   }
   if marking {
      // SAFETY: the window and Div belong to this layout call.
      unsafe { mark_edited(window, div) };
   }
   if reacting
      // SAFETY: as above.
      && let Some((_, name, _)) = unsafe { own_name(window, div) }
   {
      // SAFETY: as above, with the name of the `Div`.
      unsafe { crate::reactors::lay_out(name, div) };
   }
   if pressing
      // SAFETY: as above.
      && let Some((interactivity, name, _)) = unsafe { own_name(window, div) }
   {
      // SAFETY: as above, with the name of the `Div`.
      unsafe { crate::toolbar::lay_out(name, interactivity) };
   }
   let bodies = bodying && !IN_BODY.try_with(Cell::get).unwrap_or(true);
   #[cfg(x86_desktop)]
   let held = super::HELD.load(Ordering::Acquire)
      || pinning && crate::pins::on_held()
      || treeing && crate::box_trees::in_held();
   #[cfg(not(x86_desktop))]
   let held = false;
   if (bodies || held) && !div.is_null() {
      // SAFETY: as above.
      let name = unsafe { own_name(window, div) }.map(|(_, name, _)| name);
      if name.is_some_and(|name| name == b"msg" || name.starts_with(b"chat-visit-")) {
         leave.row = !IN_ROW.try_with(|cell| cell.replace(true)).unwrap_or(true);
      }
      #[cfg(x86_desktop)]
      if held {
         let row = IN_ROW.try_with(Cell::get).unwrap_or(false);
         // SAFETY: as above, with its name.
         unsafe { crate::bodies::name_held(div, name, row) };
      }
   }
   if pinning
      // SAFETY: as above.
      && let Some((_, name, stack)) = unsafe { own_name(window, div) }
   {
      #[cfg(all(windows, x86_desktop))]
      let link = || {
         (name == super::gif_tiles::NAME)
            .then(|| super::gif_tiles::link(stack.number()?))
            .flatten()
      };
      #[cfg(not(all(windows, x86_desktop)))]
      let link = || None;
      let ids = |_| {
         let words = stack.words().filter(|word| SNOWFLAKES.contains(word));
         #[cfg(x86_desktop)]
         let words = words.chain(
            stack
               .number()
               .filter(|_| crate::badge_window::is_tile(name))
               .map(|hash| hash as u64),
         );
         words.collect()
      };
      // SAFETY: as above, with the name of the `Div`.
      unsafe { crate::pins::lay_out(name, div, || stack.names(0).collect(), ids, link) };
   }
   #[cfg(x86_desktop)]
   if treeing
      && crate::box_trees::above()
      && !div.is_null()
      // SAFETY: Discord's live window, whose ID stack this reads.
      && let Some(stack) = FOUND.get().and_then(|found| unsafe { found.stack(window) })
   {
      leave.tree = true;
      let ids = || {
         stack
            .words()
            .filter(|word| SNOWFLAKES.contains(word))
            .collect()
      };
      // SAFETY: as above.
      unsafe {
         let name = own_name(window, div).map(|(_, name, _)| name);
         let above = || stack.names(0).collect();
         crate::box_trees::lay_out_around(name, div, window, above, ids);
      }
   }
   if treeing {
      // SAFETY: as above.
      unsafe { lay_out_trees(window, div) };
   }
   #[cfg(x86_desktop)]
   if fielding {
      // SAFETY: as above.
      unsafe { lay_out_field(window, div) };
   }
   #[cfg(x86_desktop)]
   if dating && !div.is_null() {
      // SAFETY: as above.
      let name = unsafe { own_name(window, div) }.map(|(_, name, _)| name);
      let names = || {
         FOUND
            .get()
            // SAFETY: Discord's live window, whose ID stack this reads.
            .and_then(|found| unsafe { found.stack(window) })
            .into_iter()
            .flat_map(|stack| stack.names(0).collect::<Vec<_>>())
            .collect()
      };
      // SAFETY: as above, with the name of the `Div`.
      leave.friend = unsafe { crate::friend_requests::lay_out(div, name, names) };
   }
   if bannering
      // SAFETY: as above.
      && let Some((_, name, stack)) = unsafe { own_name(window, div) }
   {
      let ids = || stack.words().filter(|word| SNOWFLAKES.contains(word)).collect();
      // SAFETY: as above, with the name of the `Div`.
      unsafe { crate::profile::banner_laid_out(name, div, ids) };
   }
   if !div.is_null() && crate::menu_sliders::shown() {
      // SAFETY: as above.
      unsafe { crate::menu_sliders::lay_out(div) };
   }
   if bodies && !div.is_null() {
      let row = IN_ROW.try_with(Cell::get).unwrap_or(false);
      // SAFETY: as above.
      leave.body = unsafe { crate::bodies::lay_out(div, row) };
      if leave.body {
         let _ = IN_BODY.try_with(|cell| cell.set(true));
      }
   }
   if styling {
      // SAFETY: as above.
      unsafe { lay_out(&mut leave, window, div) };
   }
   if let Some((edge, px)) = room
      && !div.is_null()
   {
      // SAFETY: the live Div after the rules wrote it, before child layout.
      unsafe { lay_out_row(window, div, edge, px) };
   }
   // SAFETY: Discord's live window and the `Div` it is laying out, after the
   // rules wrote it.
   let lit = inspecting && unsafe { inspect(window, div) };
   if lit {
      // SAFETY: the live `Div` being laid out, after the rules wrote it.
      unsafe { paint_over(div) };
   }
   leave
}

/// # Safety
/// `window` is laying out the live `div`, before visiting its children.
unsafe fn lay_out_row(window: usize, div: *mut u8, edge: usize, px: f32) {
   // SAFETY: the Div and its boxed Interactivity live through layout.
   if let Some(id) = unsafe { crate::views::interactivity(div) } {
      // SAFETY: the caller's Div has not laid out its children yet.
      unsafe { crate::rail_row::lay_out_area(div, id) };
   }
   // SAFETY: the caller's live window and Div.
   let Some((interactivity, name, stack)) = (unsafe { own_name(window, div) }) else {
      return;
   };
   if name == crate::rail_row::RAIL {
      // SAFETY: the caller's live Div, whose children are not laid out yet.
      unsafe { crate::rail_row::hold_row(div) };
      return;
   }
   let in_row = || {
      stack
         .names(0)
         .any(|name| name == crate::rail_row::ID.as_bytes())
   };
   if name != BODY && !in_row() {
      return;
   }
   // SAFETY: own_name returned this Div's live Interactivity.
   let Some(style) = (unsafe { base_style(interactivity) }) else {
      return;
   };
   if name != BODY {
      // SAFETY: the caller's Div has not laid out its children yet.
      if !unsafe { crate::rail_row::turn_zone(name, div, &style) } {
         crate::rail_row::fit_button(name, &style);
      }
      return;
   }
   let field = style.at.padding[edge];
   let Some([unit, bits]) = style.read::<[u32; 2]>(field) else {
      return;
   };
   let value = f32::from_bits(bits);
   let own = match unit {
      0 => value,
      1 => at_zoom(value * 16.0),
      2 => {
         let Some((width, _)) = crate::floating_panels::window_size() else {
            // Until Linux observes a width, keep the percentage and reserve
            // the space on the margin when the theme left it unset.
            let margin = style.at.margin[edge];
            if let Some(unset) = gpui::unset_refinement().and_then(|s| s.get(margin..margin + 4))
               && style
                  .read::<[u8; 4]>(margin)
                  .is_some_and(|tag| tag == unset)
            {
               style.length(margin, gpui::gpui_px(px));
            }
            return;
         };
         width * value
      },
      _ => 0.0,
   };
   style.length(field, gpui::gpui_px(own.max(0.0) + px));
}

/// Gives the `Div` a frame and writes its rules, as [`enter`] says.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn lay_out(leave: &mut Leave, window: usize, div: *mut u8) {
   leave.depth = FRAMES
      .try_with(|frames| {
         let mut frames = frames.try_borrow_mut().ok()?;
         let child = frames.last().and_then(|parent| {
            // SAFETY: the parent `Div`, whose layout is under way and which
            // reads its children without changing them.
            let children = unsafe { crate::views::children(parent.div as *mut u8) }?;
            let index = crate::views::holding(children, div)?;
            Some(place(index, children.len(), parent.added))
         });
         if child == Some(None) {
            leave.adding = ADDING.try_with(|cell| cell.set(cell.get() + 1)).is_ok();
            return None;
         }
         frames.push(Frame {
            place: child.flatten(),
            div: div.addr(),
            ..Frame::default()
         });
         Some(frames.len() - 1)
      })
      .ok()
      .flatten();
   let Some(depth) = leave.depth else {
      return;
   };
   if depth == 0 {
      let _ = WINDOW.try_with(|cell| cell.set(window));
   }
   if let Some(found) = FOUND.get()
      && !div.is_null()
   {
      // SAFETY: Discord's live window and the `Div` being laid out.
      unsafe { style(found, window, div, depth) };
   }
}

/// Puts plugins' trees in `div`, or after one of its children.
///
/// # Safety
/// `window` is laying out `div`, null or live, before visiting its children.
unsafe fn lay_out_trees(window: usize, div: *mut u8) {
   let ids = |stack: Stack<'_>| {
      stack
         .words()
         .filter(|word| SNOWFLAKES.contains(word))
         .collect::<Vec<_>>()
   };
   // SAFETY: forwarded from the caller, with the name of the `Div`.
   unsafe {
      if let Some((_, name, stack)) = own_name(window, div) {
         let above = || stack.names(0).collect();
         crate::box_trees::lay_out(name, div, window, above, || ids(stack));
      }
   }
   #[cfg(x86_desktop)]
   if crate::box_trees::beside()
      && !div.is_null()
      && let Some(found) = FOUND.get()
   {
      let child = |child: *mut u8| {
         // SAFETY: a live child `Div` of the caller's, whose boxed
         // `Interactivity` holds its ID as the ID stack does.
         unsafe {
            let interactivity = child
               .add(found.gpui.div.interactivity)
               .cast::<*mut u8>()
               .read_unaligned();
            (!interactivity.is_null())
               .then(|| interactivity.add(found.layout.element_id))
               .filter(|id| **id != NO_ID)
               .and_then(|id| found.id_name(id))
         }
      };
      // SAFETY: the caller's live window and `Div`.
      unsafe {
         if let Some(stack) = found.stack(window) {
            let above = || stack.names(0).collect();
            crate::box_trees::lay_out_beside(div, window, child, above, || ids(stack));
         }
      }
   }
}

/// Shows [`crate::composer::fields`] the box `div`, and draws over it what it
/// answers.
///
/// # Safety
/// `window` is laying out `div`, null or live, before visiting its children.
#[cfg(x86_desktop)]
unsafe fn lay_out_field(window: usize, div: *mut u8) {
   let Some(found) = FOUND.get().filter(|_| !div.is_null()) else {
      return;
   };
   // SAFETY: the `Div` being laid out boxes a live `Interactivity`, and the
   // window's ID stack is the one it is laid out in.
   let over = unsafe {
      let interactivity = div
         .add(found.gpui.div.interactivity)
         .cast::<*mut u8>()
         .read_unaligned();
      if interactivity.is_null() {
         return;
      }
      crate::composer::fields::lay_out(interactivity, window, || {
         found
            .stack(window)
            .map_or_else(Vec::new, |stack| stack.names(0).collect())
      })
   };
   if let Some(over) = over {
      // SAFETY: the live `Div`, before it reads its children.
      unsafe { crate::views::fill(div, Vec::new(), vec![over], false) };
   }
}

/// Takes the background off that `div` has under the pointer.
///
/// # Safety
/// `div` is a live `Div` no one else touches during the call.
pub unsafe fn unhover(div: *mut u8) {
   let Some(found) = FOUND.get() else {
      return;
   };
   // SAFETY: the caller's live `Div`, whose boxed `Interactivity` keeps its
   // hover style at the decoded slot.
   unsafe {
      let interactivity = div
         .add(found.gpui.div.interactivity)
         .cast::<*mut u8>()
         .read_unaligned();
      if interactivity.is_null() {
         return;
      }
      let boxed = interactivity
         .add(found.styles.hover)
         .cast::<*mut u8>()
         .read_unaligned();
      if let Some(hover) = Boxed::open(boxed, found) {
         hover.style.solid_background([0.0; 4]);
      }
   }
}

/// The `Interactivity` of `div` and the name of its own ID, if it has both.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn own_name<'a>(window: usize, div: *mut u8) -> Option<(*mut u8, &'a [u8], Stack<'a>)> {
   let found = FOUND.get().filter(|_| !div.is_null())?;
   // SAFETY: as `style` reads them, from the `Div` being laid out.
   let interactivity = unsafe {
      div.add(found.gpui.div.interactivity)
         .cast::<*mut u8>()
         .read_unaligned()
   };
   // SAFETY: the live Interactivity the Div boxes.
   if interactivity.is_null() || unsafe { *interactivity.add(found.layout.element_id) } == NO_ID {
      return None;
   }
   // SAFETY: the caller's live window, whose ID stack ends in the Div's.
   let stack = unsafe { found.stack(window) }.filter(|stack| !stack.is_text())?;
   Some((
      interactivity,
      stack.name(stack.len().checked_sub(1)?)?,
      stack,
   ))
}

/// The base style of the `Div` whose `Interactivity` is `interactivity`.
///
/// # Safety
/// `interactivity` is a live `Div`'s.
pub(super) unsafe fn base_style(interactivity: *mut u8) -> Option<Style> {
   let found = FOUND.get()?;
   // SAFETY: the `Div`'s base style, as `style` reads it.
   unsafe {
      let base = interactivity
         .add(found.styles.style)
         .cast::<*mut u8>()
         .read_unaligned();
      Boxed::open(base, found).map(|boxed| boxed.style)
   }
}

/// Points over Discord's "(edited)" mark and hands its presses to
/// [`crate::edits::PRESS`]. The `Div` is built again each frame, so the
/// listener is added once per build of it.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn mark_edited(window: usize, div: *mut u8) {
   // SAFETY: forwarded from the caller.
   let Some((interactivity, message)) = (unsafe { own_name(window, div) })
      .and_then(|(interactivity, name, _)| Some((interactivity, crate::edits::marked(name)?)))
   else {
      return;
   };
   // SAFETY: the live `Div`'s.
   if let Some(style) = unsafe { base_style(interactivity) } {
      style.set(style.at.mouse_cursor, gpui::CURSOR_POINTING_HAND);
   }
   // SAFETY: the live Div owns this interactivity, and PRESS only uses the id.
   unsafe { crate::modal::listen_mouse_down_at(interactivity, message as *mut u8, &crate::edits::PRESS) };
}

/// Adds voice status lines, and reads the ID path and style of named
/// containers for the debug shell. Returns whether the container needs
/// highlighting.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn inspect(window: usize, div: *mut u8) -> bool {
   // SAFETY: the caller's live window and nullable Div.
   let Some((interactivity, name, stack)) = (unsafe { own_name(window, div) }) else {
      return false;
   };
   if name == b"rtc-channel"
      && super::VOICE_ACTIVE.load(Ordering::Acquire)
      && stack.names(0).any(|id| id == b"rtc-panel")
   {
      let lines = super::VOICE_LINES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .values()
         .cloned()
         .collect::<Vec<_>>();
      let color = crate::mana_theme::color_to_hsla(
         crate::mana_theme::read_token("text-voice-connected")
            .unwrap_or_else(|| crate::mana_theme::sunbird_palette().positive),
         None,
      );
      let size = crate::headers::chrome_px(12.0);
      let after = lines
         .iter()
         .filter_map(|text| gpui::div_any(gpui::text_line(text, color, size, None)?))
         .collect::<Vec<_>>();
      if !after.is_empty() {
         // The channel link holds the label; stack extra lines below it.
         const COLUMN: u8 = 1;
         const START: u8 = 0;
         // SAFETY: the named div owns the interactivity checked above.
         if let Some(style) = unsafe { base_style(interactivity) } {
            style.set(style.at.flex_direction, COLUMN);
            style.set(style.at.align_items, START);
         }
         // SAFETY: the live div has yet to lay out its children.
         unsafe { crate::views::fill(div, Vec::new(), after, false) };
      }
   }
   if !super::debugging() {
      return false;
   }
   let mut path = [&[][..]; DEEPEST];
   let mut len = 0;
   for name in stack.names(0) {
      let Some(slot) = path.get_mut(len) else {
         return false;
      };
      *slot = name;
      len += 1;
   }
   seen(&path[..len], || {
      // SAFETY: own_name returned this Div's live Interactivity.
      let style = unsafe { base_style(interactivity) };
      style.map_or_else(Look::new, |style| look::read(&style))
   })
}

/// What the debug shell paints over a container it shows.
const PAINT_OVER: [Prop; 6] = {
   let red = phoenix_themes::Color { r: 0xff, g: 0x40, b: 0x40, a: 0xff };
   let width = Len::Dpx(2.0);
   [
      Prop::Background(phoenix_themes::Color { a: 0x40, ..red }),
      Prop::BorderColor(red),
      Prop::Edge(Edges::BorderWidth, 0, width),
      Prop::Edge(Edges::BorderWidth, 1, width),
      Prop::Edge(Edges::BorderWidth, 2, width),
      Prop::Edge(Edges::BorderWidth, 3, width),
   ]
};

/// Paints the debug shell's highlight into `div`'s base style.
///
/// # Safety
/// `div` is the live `Div` being laid out.
unsafe fn paint_over(div: *mut u8) {
   // SAFETY: the caller's live Div and its own boxed style.
   if let Some(style) =
      unsafe { crate::views::interactivity(div).and_then(|id| base_style(id as *mut u8)) }
   {
      write(&style, style.solid(), None, PAINT_OVER.iter());
   }
}

/// Child `index`'s place among the `count` of a container, `added` so many
/// first and last: none for those, which CSS does not count.
fn place(index: usize, count: usize, [before, after]: [usize; 2]) -> Option<(u32, u32)> {
   let total = count.saturating_sub(before + after);
   let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
   let place = index.checked_sub(before).filter(|&place| place < total)?;
   Some((number(place + 1), number(total)))
}

/// The last `-webkit-app-region` of `props`.
fn region_of(props: &[Prop]) -> Option<Region> {
   props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Region(region) => Some(*region),
         _ => None,
      }
   })
}

/// Writes the rules that match the `Div` whose frame is `depth`, and adds its
/// background image, `::before` and `::after`.
///
/// # Safety
/// `window` is the live window and `div` the `Div` it is laying out, which
/// has read neither its style nor its children.
unsafe fn style(found: &Found, window: usize, div: *mut u8, depth: usize) {
   // SAFETY: a laid-out `Div` boxes its `Interactivity`, which boxes its
   // base style and holds its `Option<ElementId>`.
   let (interactivity, base, has_id) = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      if interactivity.is_null() {
         return;
      }
      let base = interactivity.add(found.styles.style).cast::<*mut u8>().read_unaligned();
      (interactivity, base, *interactivity.add(found.layout.element_id) != NO_ID)
   };
   // SAFETY: the caller's live window.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return;
   };
   let has_id = has_id && !stack.is_text();
   // SAFETY: the `Div`'s base style, as `interactivity` has it.
   let base = LazyCell::new(|| unsafe { Boxed::open(base, found) });
   let mut hover = None;
   let mut own = Lettering::default();
   let mut current = None;
   let mut pressed = None;
   let mut picture = image::Layer::default();
   let tall = || {
      base
         .as_ref()
         .and_then(|boxed| look::whole_height(&boxed.style))
   };
   let styled = container(stack, depth, has_id, tall, |rule| {
      pressed = region_of(&rule.props).or(pressed);
      if rule.block == Block::Set {
         picture.read(&rule.props);
      }
      let boxed = match rule.block {
         Block::Set => base.as_ref(),
         Block::Hover if has_id => {
            if hover.is_none() {
               // SAFETY: the live `Interactivity`, whose hover box is decoded.
               hover = unsafe { hover_box(found, interactivity, &rule.props) };
            }
            hover.as_ref()
         },
         Block::Hover => None,
      };
      if rule.block == Block::Set {
         rule.props.iter().for_each(|prop| own.take(prop));
         current = color(&rule.props).or(current);
      }
      if let Some(boxed) = boxed {
         write(&boxed.style, boxed.under, color(&rule.props).or(current), rule.props.iter());
      }
   });
   if let Some(pressed) = pressed {
      // SAFETY: the live `Interactivity` of the `Div` being laid out.
      unsafe { region::listen(interactivity, pressed) };
   }
   if let Some((sheet, since)) = &styled {
      lettered(sheet, stack, *since, |prop| own.take(prop));
   }
   let [mut before, mut after] = [Target::Before, Target::After].map(|ending| {
      let (sheet, since) = styled.as_ref()?;
      added(sheet, stack, depth, *since, ending, current)
   });
   // The first `Div` under the name of Discord's text component.
   let component = styled.as_ref().is_some_and(|(_, since)| {
      stack.len() > *since
         && stack
            .name(stack.len() - 1)
            .is_some_and(|name| name.ends_with(path::TEXT))
   });
   let beside = [&mut before, &mut after]
      .map(|added| Some(added.take_if(|(_, join)| *join == Some(Join::Text))?.0));
   // SAFETY: the caller's `Div`, whose children are not read yet.
   let around = unsafe { letters::inherit(depth, interactivity.addr(), own, beside, component, div) };
   if let Some((before, _)) = &mut before
      && let Some((joined, _)) = after.take_if(|(_, join)| join.is_some())
      && let Some(mut joined) = gpui::div_any(joined)
   {
      gpui::push_any(before, &mut joined);
   }
   let [before, after] = [before, after].map(|added| added.and_then(|(div, _)| gpui::div_any(div)));
   let before = styled
      .as_ref()
      .and_then(|(sheet, _)| picture.build(&sheet.images, window))
      .into_iter()
      .chain(before)
      .collect::<Vec<_>>();
   let after = after.into_iter().collect::<Vec<_>>();
   let added = [
      usize::from(around[0]) + before.len(),
      usize::from(around[1]) + after.len(),
   ];
   if added == [0; 2] {
      return;
   }
   if !before.is_empty() || !after.is_empty() {
      // SAFETY: the caller's `Div`, whose children are not read yet.
      unsafe { crate::views::fill(div, before, after, false) };
   }
   let _ = FRAMES.try_with(|frames| {
      if let Ok(mut frames) = frames.try_borrow_mut()
         && let Some(frame) = frames.get_mut(depth)
      {
         frame.added = added;
      }
   });
}

/// Runs `apply` for each rule that matches the `Div` whose frame is `depth`,
/// once the frame has what the `Div` adds to the path: the elements inside it
/// need that of a sheet without container rules too. The rules in effect and
/// the length of the stack above the `Div`'s own entries, unless none lays out.
fn container(
   stack: Stack<'_>,
   depth: usize,
   has_id: bool,
   tall: impl FnOnce() -> Option<u32>,
   apply: impl FnMut(&Rule),
) -> Option<(Rc<InEffect>, usize)> {
   let sheet = sheet(lays_out)?;
   let height = sheet.index.heights.then(tall).flatten();
   let len = stack.len();
   let own = has_id.then(|| len.checked_sub(1).and_then(|last| stack.name(last))).flatten();
   let (names, since) = FRAMES
      .try_with(|frames| {
         let mut frames = frames.try_borrow_mut().ok()?;
         let parent = depth
            .checked_sub(1)
            .and_then(|parent| frames.get(parent))
            .copied();
         let mut names = parent.map_or_default(|parent| parent.names);
         let since = parent.map_or(0, |parent| parent.id_len.min(len));
         for name in stack.names(since) {
            names.insert_name(name);
         }
         let frame = frames.get_mut(depth)?;
         frame.id_len = len;
         frame.named = own.is_some();
         frame.names = names;
         frame.height = height;
         Some((names, since))
      })
      .ok()
      .flatten()?;
   apply_matching(&sheet, own.unwrap_or_default(), names, stack, depth, apply);
   Some((sheet, since))
}

/// Runs `apply` for the container rules of `sheet` that can style a `Div`
/// named `own`, whose frame is `depth`, and match its path.
fn apply_matching(
   sheet: &Sheet,
   own: &[u8],
   names: NameSet,
   stack: Stack<'_>,
   depth: usize,
   apply: impl FnMut(&Rule),
) {
   let mut rules = sheet
      .index
      .candidates(own)
      .map(|number| &sheet.rules[number as usize])
      .filter(|rule| names.contains(&rule.required))
      .peekable();
   if rules.peek().is_none() {
      return;
   }
   let mut levels = [Level::EMPTY; DEEPEST];
   let read = FRAMES
      .try_with(|frames| path::read(&frames.try_borrow().ok()?[..=depth], stack, &mut levels));
   if let Ok(Some(count)) = read {
      rules
         .filter(|rule| rule.selector.matches(&levels[..count]))
         .for_each(apply);
   }
}

/// Gives `take` what `::text` rules say of the letters in the `Div` laid out
/// first under the names pushed since the `since` of its parent: they are found
/// by names alone, and a text paints its letters where they were laid out.
fn lettered(sheet: &Sheet, stack: Stack<'_>, since: usize, take: impl FnMut(&Prop)) {
   let len = stack.len();
   if len <= since || stack.name(len - 1).is_none() || !sheet.index.letters {
      return;
   }
   let names = || stack.names(0).take(DEEPEST - 1);
   let mut present = NameSet::default();
   for name in names() {
      present.insert_name(name);
   }
   let mut rules = sheet
      .index
      .ending_in(Target::Text)
      .map(|number| &sheet.rules[number as usize])
      .filter(|rule| present.contains(&rule.required))
      .peekable();
   if rules.peek().is_none() {
      return;
   }
   let level = |name, target| {
      Level {
         name,
         target,
         container: false,
         ..Level::EMPTY
      }
   };
   let path = names()
      .map(|name| level(name, Target::Div))
      .chain([level(&[][..], Target::Text)])
      .collect::<Vec<_>>();
   rules
      .filter(|rule| rule.selector.matches(&path))
      .flat_map(|rule| rule.props.iter())
      .for_each(take);
}

/// The `::before` or `::after` (`ending`) of the `Div` laid out first under
/// the names pushed since the `since` of its parent, the last of them its
/// own, if a rule that sets `content` matches it: a `Div` styled by each rule
/// that does, holding the last content, and what it joins. It is
/// found by names alone, as painted things are, or by the whole path.
/// `current` is the color rules give the `Div`'s own text.
fn added(
   sheet: &Sheet,
   stack: Stack<'_>,
   depth: usize,
   since: usize,
   ending: Target,
   current: Option<[f32; 4]>,
) -> Option<(gpui::RawDiv, Option<Join>)> {
   if !sheet.index.any_ending_in(ending) {
      return None;
   }
   let len = stack.len();
   let has_name = len > since && stack.name(len - 1).is_some();
   let names = || stack.names(0).take(DEEPEST - 1);
   let mut present = NameSet::default();
   for name in names() {
      present.insert_name(name);
   }
   let mut rules = sheet
      .index
      .ending_in(ending)
      .map(|number| &sheet.rules[number as usize])
      .filter(|rule| present.contains(&rule.required))
      .peekable();
   rules.peek()?;
   let level = |name, target| {
      Level {
         name,
         target,
         container: false,
         ..Level::EMPTY
      }
   };
   let ending = level(&[][..], Target::Box);
   let path = names()
      .map(|name| level(name, Target::Div))
      .chain([ending])
      .collect::<Vec<_>>();
   let mut levels = [Level::EMPTY; DEEPEST];
   let read = FRAMES
      .try_with(|frames| path::read(&frames.try_borrow().ok()?[..=depth], stack, &mut levels));
   let whole = match read {
      Ok(Some(count)) => [&levels[..count], &[ending]].concat(),
      _ => Vec::new(),
   };
   let props = rules
      .filter(|rule| has_name && rule.selector.matches(&path) || rule.selector.matches(&whole))
      .flat_map(|rule| rule.props.iter())
      .collect::<Vec<_>>();
   let content = props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Content(text) => Some(text),
         _ => None,
      }
   })?;
   let mut div = gpui::raw_div()?;
   let current = props
      .iter()
      .rev()
      .find_map(|prop| text_color(prop))
      .or(current);
   gpui::style_div(&mut div, |style| {
      write(style, None, current, props.iter().copied());
      if super::picture::unmeasured(&props) {
         write(style, None, current, std::iter::once(&super::picture::FAINT));
      }
   });
   let name = has_name.then(|| stack.name(len - 1)).flatten();
   if let Some(mut image) = super::picture::covering(&props, name) {
      gpui::push_any(&mut div, &mut image);
   }
   if !content.is_empty() {
      let mut lettering = Lettering::default();
      for prop in &props {
         lettering.take(prop);
      }
      let mut text = lettering.set(content)?;
      gpui::push_any(&mut div, &mut text);
   }
   let join = props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Join(join) => Some(*join),
         _ => None,
      }
   });
   Some((div, join))
}

/// The color `prop` gives text.
fn text_color(prop: &Prop) -> Option<[f32; 4]> {
   match prop {
      Prop::TextColor(color) => Some(color_to_hsla(*color, None)),
      _ => None,
   }
}

/// The color `props` give text in the end.
fn color(props: &[Prop]) -> Option<[f32; 4]> {
   props.iter().rev().find_map(text_color)
}

/// The colors and shares of a gradient's stops, `current` for `currentcolor`.
pub fn stops(gradient: &Gradient, current: Option<[f32; 4]>) -> Option<Vec<([f32; 4], f32)>> {
   gradient
      .stops
      .iter()
      .map(|&(color, share)| {
         Some((
            color.map(|color| color_to_hsla(color, None)).or(current)?,
            share,
         ))
      })
      .collect()
}

/// A boxed `StyleRefinement`, and the solid color a tint takes, from before
/// any rule wrote to it.
struct Boxed {
   style: Style,
   under: Option<[f32; 4]>,
}

impl Boxed {
   /// The refinement at `ptr`, if that looks like one's box.
   ///
   /// # Safety
   /// `ptr` was read where Discord's element keeps such a box.
   unsafe fn open(ptr: *mut u8, found: &Found) -> Option<Self> {
      // SAFETY: a heap block of a refinement's size, as far as can be told.
      is_style_box(ptr, found).then(|| Self::new(unsafe { Style::at(ptr, &found.gpui.style) }))
   }

   fn new(style: Style) -> Self {
      Self {
         under: style.solid(),
         style,
      }
   }
}

/// The `Div`'s hover box, one added where Discord gave it none and `props` set
/// more than a tint. GPUI frees it with the element.
///
/// # Safety
/// `interactivity` is a live `Div`'s `Interactivity`.
#[expect(clippy::cast_ptr_alignment, reason = "the slot uses unaligned reads and writes")]
unsafe fn hover_box(found: &Found, interactivity: *mut u8, props: &[Prop]) -> Option<Boxed> {
   let at = &found.gpui.style;
   // SAFETY: the caller's live `Interactivity`, the slot decoded inside it.
   unsafe {
      let slot = interactivity.add(found.styles.hover).cast::<*mut u8>();
      let boxed = slot.read_unaligned();
      if !boxed.is_null() {
         return Boxed::open(boxed, found);
      }
      if props.iter().all(|prop| matches!(prop, Prop::BackgroundTint(_))) {
         return None;
      }
      let unset = gpui::unset_refinement()?;
      // No locator reads a refinement's alignment; its widest fields are
      // words, so 8 on every build seen.
      let fresh = gpui::host_alloc(at.bytes, 8)?;
      std::ptr::copy_nonoverlapping(unset.as_ptr(), fresh, unset.len().min(at.bytes));
      slot.write_unaligned(fresh);
      Some(Boxed::new(Style::at(fresh, at)))
   }
}

/// Where a style keeps what a rule sets of a box: its edges, gap, sizes,
/// position and display, a refinement's or a full `Style`'s, which has no
/// border or corners a rule sets.
struct Boxes {
   padding:  [usize; 4],
   margin:   [usize; 4],
   inset:    [usize; 4],
   border:   Option<[usize; 4]>,
   radius:   Option<[usize; 4]>,
   gap:      [usize; 2],
   /// Size, minimum and maximum.
   sizes:    [[usize; 2]; 3],
   position: usize,
   display:  usize,
}

impl From<&StyleOffsets> for Boxes {
   fn from(at: &StyleOffsets) -> Self {
      Self {
         padding:  at.padding,
         margin:   at.margin,
         inset:    at.inset,
         border:   Some(at.border_widths),
         radius:   Some(at.corner_radii),
         gap:      at.gap,
         sizes:    [at.size, at.min_size, at.max_size],
         position: at.position,
         display:  at.display,
      }
   }
}

impl From<&NodeStyle> for Boxes {
   fn from(at: &NodeStyle) -> Self {
      Self {
         padding:  at.padding,
         margin:   at.margin,
         inset:    at.inset,
         border:   None,
         radius:   None,
         gap:      at.gap,
         sizes:    [at.size, at.min_size, at.max_size],
         position: at.position,
         display:  at.display,
      }
   }
}

/// Writes `prop` through `word` and `byte` if it is an edge, a gap, a size, a
/// position or `display: none`: whether it is one.
fn write_box(
   at: &Boxes,
   prop: &Prop,
   mut word: impl FnMut(usize, u64),
   byte: impl FnOnce(usize, u8),
) -> bool {
   match prop {
      Prop::Edge(edges, side, len) => {
         let (fields, encoded) = match edges {
            Edges::Padding => (Some(at.padding), definite_word(*len)),
            Edges::Margin => (Some(at.margin), Some(length_word(*len))),
            Edges::Inset => (Some(at.inset), Some(length_word(*len))),
            Edges::BorderWidth => (at.border, absolute_word(*len)),
            Edges::Radius => (at.radius, absolute_word(*len)),
         };
         if let (Some(fields), Some(encoded)) = (fields, encoded)
            && let Some(&field) = fields.get(usize::from(*side))
         {
            word(field, encoded);
         }
      },
      Prop::Gap(len) => {
         if let Some(encoded) = definite_word(*len) {
            at.gap.iter().for_each(|&field| word(field, encoded));
         }
      },
      Prop::AxisGap(axis, len) => {
         if let Some(encoded) = definite_word(*len) {
            word(at.gap[usize::from(*axis == Axis::Height)], encoded);
         }
      },
      Prop::Size(sizes, axis, len) => {
         let fields = match sizes {
            Sizes::Size => at.sizes[0],
            Sizes::Min => at.sizes[1],
            Sizes::Max => at.sizes[2],
         };
         word(
            fields[usize::from(*axis == Axis::Height)],
            length_word(*len),
         );
      },
      Prop::Position(placement) => byte(at.position, u8::from(*placement == Placement::Absolute)),
      Prop::Hidden => byte(at.display, gpui::DISPLAY_NONE),
      Prop::FlexBox => byte(at.display, gpui::DISPLAY_FLEX),
      _ => return false,
   }
   true
}

/// Writes `props` into a `StyleRefinement`, a tint over `under`, `current` for
/// `currentcolor`.
pub fn write<'a>(
   style: &Style,
   under: Option<[f32; 4]>,
   current: Option<[f32; 4]>,
   props: impl IntoIterator<Item = &'a Prop>,
) {
   let at = style.at;
   let boxes = Boxes::from(at);
   for prop in props {
      if write_box(
         &boxes,
         prop,
         |field, word| style.length(field, word),
         |field, byte| {
            style.set(field, byte);
         },
      ) {
         continue;
      }
      match prop {
         Prop::Background(color) => style.solid_background(color_to_hsla(*color, None)),
         Prop::Gradient(gradient) => {
            if let Some(&[first, last]) = stops(gradient, current).as_deref() {
               style.gradient_background(gradient.angle, [first, last]);
            }
         },
         Prop::BackgroundTint(color) => {
            if let Some(under) = under {
               style.solid_background(tint(under, *color));
            }
         },
         Prop::TextColor(color) => style.hsla(at.text_color, color_to_hsla(*color, None)),
         Prop::BorderColor(color) => style.hsla(at.border_color, color_to_hsla(*color, None)),
         Prop::Opacity(opacity) => style.float(at.opacity, *opacity),
         Prop::Flex(flex, keyword) => {
            let field = match flex {
               Flex::Direction => at.flex_direction,
               Flex::AlignItems => at.align_items,
               Flex::AlignSelf => at.align_self,
               Flex::JustifyContent => at.justify_content,
               Flex::Wrap => at.flex_wrap,
            };
            style.set(field, *keyword);
         },
         Prop::FlexGrow(grow) => {
            if let Some(field) = at.flex_grow {
               style.float(field, *grow);
            }
         },
         Prop::FlexShrink(shrink) => style.float(at.flex_shrink, *shrink),
         Prop::Overflow(overflow) => {
            style.set(at.overflow_x, overflow_byte(*overflow));
            style.set(at.overflow_y, overflow_byte(*overflow));
         },
         Prop::AxisOverflow(axis, overflow) => {
            let field = match axis {
               Axis::Width => at.overflow_x,
               Axis::Height => at.overflow_y,
            };
            style.set(field, overflow_byte(*overflow));
         },
         // Only an added element's style, which is fresh, takes a font: a
         // family written over one Discord set would leak it.
         Prop::FontFamily(family) => {
            let family = SharedString::from_static(gpui::intern_str(family));
            style.shared_string(at.font_family, family);
         },
         Prop::FontSize(len) => {
            if let Some(word) = absolute_word(*len) {
               style.length(at.font_size, word);
            }
         },
         Prop::LineHeight(len) => {
            if let Some(word) = definite_word(*len) {
               style.length(at.line_height, word);
            }
         },
         Prop::FontWeight(weight) => {
            if let Some(field) = at.font_weight {
               style.float(field, *weight);
            }
         },
         _ => {},
      }
   }
}

/// GPUI's `Overflow`, as a byte.
const fn overflow_byte(overflow: Overflow) -> u8 {
   match overflow {
      Overflow::Visible => 0,
      Overflow::Clip => 1,
      Overflow::Hidden => 2,
   }
}

/// What a hidden `node` gets in place of `display: none`: no room in its
/// parent, and a place no window reaches. The layout engine skips a box with
/// no display and so never measures its text, but only the engine knows: the
/// element that asked for the box still paints its children, and GPUI ends the
/// process over a text without a measure.
const OUT_OF_SIGHT: [Prop; 3] = [
   Prop::Position(Placement::Absolute),
   Prop::Edge(Edges::Inset, 1, Len::Auto),
   Prop::Edge(Edges::Inset, 3, Len::Dpx(-100_000.0)),
];

/// Writes the `node` declarations of `props` into a full `Style`, whose
/// lengths are encoded as a refinement's. Returns whether the box is hidden
/// after them, `hidden` before, which the style does not say
/// ([`OUT_OF_SIGHT`]).
///
/// # Safety
/// `style` is a live full `Style` whose fields `at` holds.
unsafe fn write_node(
   style: *mut u8,
   at: &NodeStyle,
   props: &[Prop],
   mut hidden: bool,
) -> bool {
   let boxes = Boxes::from(at);
   for prop in props {
      match prop {
         Prop::Hidden => {
            hidden = true;
            continue;
         },
         Prop::FlexBox => hidden = false,
         _ => {},
      }
      write_box(
         &boxes,
         prop,
         // SAFETY: a field of the caller's `Style`, eight bytes.
         |field, word| unsafe { style.add(field).cast::<u64>().write_unaligned(word) },
         // SAFETY: as above, one byte.
         |field, byte| unsafe { style.add(field).write(byte) },
      );
   }
   hidden
}

/// A length as GPUI's styles encode it: `px` in rems, which follow
/// Discord's zoom, and `dpx` in pixels, which do not.
pub fn length_word(len: Len) -> u64 {
   match len {
      Len::Px(px) => gpui::zoomed(px),
      Len::Dpx(px) => gpui::gpui_px(px),
      Len::Fraction(part) => gpui::fraction(part),
      Len::Auto => gpui::LENGTH_AUTO,
   }
}

/// A gap, padding or line height, which GPUI holds as a `DefiniteLength`:
/// never `auto`.
fn definite_word(len: Len) -> Option<u64> {
   (len != Len::Auto).then(|| length_word(len))
}

/// A border, corner or font size, which GPUI holds as an `AbsoluteLength`:
/// no share of the parent.
pub(super) fn absolute_word(len: Len) -> Option<u64> {
   matches!(len, Len::Px(_) | Len::Dpx(_)).then(|| length_word(len))
}

/// Whether `ptr` looks like a boxed `StyleRefinement`: the system allocator
/// says it is a block of that size. That stops most writes through a box read
/// from a field a build moved, not all: a freed block passes, and so can a
/// stray pointer. Under a preloaded allocator no box does on Linux, so rules
/// that write a style do nothing there.
fn is_style_box(ptr: *const u8, found: &Found) -> bool {
   let boxed =
      !ptr.is_null() && ptr.addr().is_multiple_of(16) && is_block_of(ptr, found.gpui.style.bytes);
   if !boxed && !ptr.is_null() {
      static TOLD: Once = Once::new();
      TOLD.call_once(|| {
         log::warn!(
            "element rules: the system allocator knows no style box at {ptr:p}, so rules that \
             write to one like it do nothing (under a preloaded allocator, all of them)"
         );
      });
   }
   boxed
}

/// `malloc_size` answers with the size class the request was rounded up to.
#[cfg(target_os = "macos")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   // SAFETY: `malloc_size` answers 0 for a pointer no zone owns, and
   // `malloc_good_size` only rounds.
   unsafe { libc::malloc_size(ptr.cast()) == libc::malloc_good_size(bytes) }
}

/// Discord's Rust heap on Linux is glibc's, which keeps a block's size, three
/// flag bits low, in the word before it: the request plus that word, rounded
/// to 16, or up to one minimum block more when glibc kept a remainder too
/// small to split. `ptr` may be no box at all, so the word is read without
/// faulting.
#[cfg(target_os = "linux")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   use crate::os::DesktopOs;
   const FLAGS: usize = 0b111;
   const MMAPPED: usize = 0b010;
   const MIN: usize = 32;
   let word = size_of::<usize>();
   let header = crate::os::Os::read_memory(ptr.addr().wrapping_sub(word), word)
      .and_then(|bytes| Some(usize::from_ne_bytes(bytes.try_into().ok()?)));
   let fits = (bytes + word).next_multiple_of(16).max(MIN);
   header.is_some_and(|header| {
      header & MMAPPED == 0 && (fits..fits + MIN).contains(&(header & !FLAGS))
   })
}

/// Discord's Rust heap on Windows is the process heap, whose blocks from
/// std's allocator are the request's size. `ptr` may be no box at all, over
/// which `HeapSize` ends the process as heap corruption, so `HeapValidate`,
/// which only answers, vouches for it first. It also vouches for some pointers
/// into a block, by the bytes that happen to lie before them, and `HeapSize`
/// then faults. `LocalSize` asks the same heap and answers 0 instead.
#[cfg(windows)]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   use std::ffi::c_void;
   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GetProcessHeap() -> *mut c_void;
      fn HeapValidate(heap: *mut c_void, flags: u32, block: *const c_void) -> i32;
      fn LocalSize(block: *const c_void) -> usize;
   }
   // SAFETY: both only look `ptr` up in the process heap and catch the faults
   // that takes.
   crate::crash_note::guarded(|| unsafe {
      HeapValidate(GetProcessHeap(), 0, ptr.cast()) != 0 && LocalSize(ptr.cast()) == bytes
   })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
const fn is_block_of(_: *const u8, _: usize) -> bool {
   false
}

#[cfg(test)]
mod tests {
   use std::{
      rc::Rc,
      sync::Arc,
   };

   use phoenix_sigs::locate::gpui_layout::StyleOffsets;
   use phoenix_themes::{
      Color,
      ThemeMode,
      ThemeSpec,
      elements::selector::NameSet,
   };

   use super::*;
   use crate::{
      elements::{
         IN_EFFECT,
         InEffect,
         paint::HOOKS,
         path::tests::{
            READS,
            stack,
         },
      },
   };

   /// A block is as large as the allocator rounds its size to.
   #[cfg(target_os = "macos")]
   #[test]
   fn a_style_box_is_known_by_the_size_it_was_asked_for() {
      for bytes in [0x280, 0x288, 0x3F0, 0x4D0] {
         // SAFETY: a plain allocation, released below.
         unsafe {
            let block = libc::malloc(bytes).cast::<u8>();
            assert!(is_block_of(block, bytes), "{bytes:#x}");
            assert!(!is_block_of(block, bytes / 2), "{bytes:#x}");
            assert!(!is_block_of(block.add(16), bytes), "{bytes:#x}");
            libc::free(block.cast());
         }
      }
   }

   /// A block glibc handed out of a refinement's size is one; a small number
   /// and a pointer whose word before it is on a page not mapped are not, and
   /// reading them does not fault.
   #[cfg(target_os = "linux")]
   #[test]
   fn only_a_heap_block_of_the_size_is_a_style_box() {
      const BYTES: usize = 0x280;
      // SAFETY: plain allocation and mapping calls; each is released below.
      unsafe {
         let block = libc::malloc(BYTES).cast::<u8>();
         assert!(is_block_of(block, BYTES));
         assert!(!is_block_of(block, BYTES / 2));
         libc::free(block.cast());
         assert!(!is_block_of(0x10 as *const u8, BYTES));
         let page = 4096;
         let pages = libc::mmap(
            std::ptr::null_mut(),
            2 * page,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
         );
         assert_ne!(pages, libc::MAP_FAILED);
         libc::munmap(pages, page);
         assert!(!is_block_of(pages.cast::<u8>().add(page), BYTES));
         libc::munmap(pages.cast::<u8>().add(page).cast(), page);
      }
   }

   /// A block of the process heap of a refinement's size is one; a smaller
   /// size, a pointer into it and one into no heap are not, and asking does
   /// not end the process.
   #[cfg(windows)]
   #[test]
   fn only_a_process_heap_block_of_the_size_is_a_style_box() {
      const BYTES: usize = 0x280;
      let layout = std::alloc::Layout::from_size_align(BYTES, 8).expect("a layout");
      // SAFETY: a plain allocation, released below.
      unsafe {
         let block = std::alloc::alloc(layout);
         assert!(is_block_of(block, BYTES));
         assert!(!is_block_of(block, BYTES / 2));
         assert!(!is_block_of(block.add(16), BYTES));
         std::alloc::dealloc(block, layout);
      }
      assert!(!is_block_of(0x10 as *const u8, BYTES));
   }

   /// Whatever bytes lie before a pointer into a block, asking about it does not
   /// end the process. About one in 100,000 still passes for a box.
   #[cfg(windows)]
   #[test]
   fn asking_about_a_pointer_into_a_block_never_faults() {
      const BYTES: usize = 0x280;
      let mut block = vec![0_u64; BYTES / 8];
      let mut passed = 0;
      let mut word = 0x9E37_79B9_7F4A_7C15_u64;
      for _ in 0..4096 {
         for slot in &mut block[..2] {
            word ^= word << 13;
            word ^= word >> 7;
            word ^= word << 17;
            *slot = word;
         }
         passed += usize::from(is_block_of(block[2..].as_ptr().cast(), BYTES));
      }
      assert!(passed < 16, "{passed} of 4096");
   }

   /// A refinement of 256 bytes, the fields no test writes at its end.
   fn offsets() -> &'static StyleOffsets {
      const ELSEWHERE: usize = 0xF8;
      Box::leak(Box::new(StyleOffsets {
         bytes:           0x100,
         background:      0,
         font_family:     0x48,
         font_weight:     Some(0x60),
         font_size:       0x68,
         line_height:     0x70,
         align_items:     0x78,
         text_color:      ELSEWHERE,
         white_space:     ELSEWHERE,
         font_style:      None,
         underline:       None,
         strikethrough:   None,
         flex_shrink:     ELSEWHERE,
         flex_grow:       None,
         opacity:         ELSEWHERE,
         border_color:    ELSEWHERE,
         overflow_x:      ELSEWHERE,
         restrict_scroll: None,
         overflow_y:      ELSEWHERE,
         position:        ELSEWHERE,
         flex_wrap:       ELSEWHERE,
         display:         ELSEWHERE,
         flex_direction:  ELSEWHERE,
         align_self:      ELSEWHERE,
         justify_content: ELSEWHERE,
         mouse_cursor:    ELSEWHERE,
         border_widths:   [ELSEWHERE; 4],
         corner_radii:    [ELSEWHERE; 4],
         padding:         [ELSEWHERE; 4],
         margin:          [ELSEWHERE; 4],
         inset:           [ELSEWHERE; 4],
         gap:             [ELSEWHERE; 2],
         size:            [0x80, 0x88],
         min_size:        [ELSEWHERE; 2],
         max_size:        [ELSEWHERE; 2],
      }))
   }

   /// A recording reads back what rules wrote, in the words of the rules, and
   /// leaves out what nobody set.
   #[test]
   fn a_look_reads_back_what_rules_write() {
      let at = Box::leak(Box::new(StyleOffsets {
         opacity: 0xA0,
         padding: [0xA8, 0xB0, 0xB8, 0xC0],
         margin: [0xC8, 0xD0, 0xD8, 0xE0],
         corner_radii: [0xE8; 4],
         ..*offsets()
      }));
      let mut bytes = [0xFE_u8; 0x100];
      // SAFETY: a buffer of `at.bytes` bytes.
      let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
      assert!(look::read(&style).is_empty(), "unset stays out");
      let mut props = vec![
         Prop::Background(Color::rgba(255, 0, 0, 128)),
         Prop::Opacity(0.5),
         Prop::FontSize(Len::Px(14.0)),
         Prop::LineHeight(Len::Fraction(1.5)),
         Prop::Flex(Flex::AlignItems, 4),
         Prop::Size(Sizes::Size, Axis::Width, Len::Fraction(0.5)),
         Prop::Size(Sizes::Size, Axis::Height, Len::Auto),
      ];
      for side in 0..4 {
         let wide = Len::Px(if side % 2 == 0 { 4.0 } else { 8.0 });
         props.push(Prop::Edge(Edges::Padding, side, wide));
         props.push(Prop::Edge(Edges::Radius, side, Len::Dpx(6.0)));
      }
      props.push(Prop::Edge(Edges::Margin, 0, Len::Px(2.0)));
      write(&style, None, None, &props);
      let look = look::read(&style);
      let look = look.iter().map(|(&name, value)| (name, value.as_str())).collect::<Vec<_>>();
      assert_eq!(look, [
         ("align-items", "center"),
         ("background", "#ff000080"),
         ("border-radius", "6dpx"),
         ("font-size", "14px"),
         ("height", "auto"),
         ("line-height", "150%"),
         ("margin", "2px - - -"),
         ("opacity", "0.5"),
         ("padding", "4px 8px"),
         ("width", "50%"),
      ]);
   }

   /// A tint recolors only a solid background Discord set, its alpha times
   /// the tint's, and the later of two tints wins; a flex keyword is written
   /// where the refinement keeps it.
   #[test]
   fn a_container_rule_tints_only_a_solid_background() {
      let at = offsets();
      let mut bytes = [0_u8; 0x100];
      bytes[4] = 2;
      // SAFETY: a buffer of `at.bytes` bytes.
      let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
      let red = Prop::BackgroundTint(Color::rgba(255, 0, 0, 128));
      let boxed = Boxed::new(style);
      write(&boxed.style, boxed.under, None, [&red]);
      let style = boxed.style;
      assert_eq!(style.solid(), None, "unset stays unset");
      style.solid_background([0.5, 0.5, 0.5, 0.5]);
      let boxed = Boxed::new(style);
      let center = Prop::Flex(Flex::AlignItems, 4);
      write(&boxed.style, boxed.under, None, &[red, center]);
      let blue = Color::rgba(0, 0, 255, 64);
      write(&boxed.style, boxed.under, None, &[Prop::BackgroundTint(
         blue,
      )]);
      let [hue, saturation, lightness, alpha] = color_to_hsla(blue, None);
      assert_eq!(boxed.style.solid(), Some([hue, saturation, lightness, 0.5 * alpha]));
      assert_eq!(bytes[0x78], 4);
   }

   /// With nothing in effect, a hook calls its original once with every
   /// register the caller filled, answers what it answered, and keeps no
   /// frame, even inside one.
   #[test]
   fn a_hook_with_no_rules_passes_every_register_on() {
      thread_local! {
         static CALLS: Cell<Vec<Call>> = const { Cell::new(Vec::new()) };
      }
      unsafe fn note(call: Call) -> usize {
         let mut calls = CALLS.take();
         calls.push(call);
         CALLS.set(calls);
         7
      }
      // Recording turns the hooks on for every thread, which would read the
      // fake registers as pointers.
      let _guard = crate::mana_theme::tests::TEST_LOCK
         .lock()
         .unwrap_or_else(std::sync::PoisonError::into_inner);
      let original = hook!("original", note).detour as *mut std::ffi::c_void;
      let passed = Call {
         x: std::array::from_fn(|at| at + 1),
         d: std::array::from_fn(|at| f64::from(20 + u8::try_from(at).unwrap_or(0))),
      };
      FRAMES.set(vec![Frame::default()]);
      for hook in [&DIV, &NODE, &SVG].into_iter().chain(&HOOKS) {
         hook.original.store(original, std::sync::atomic::Ordering::Release);
         // SAFETY: the test's own original, which reads nothing.
         let answer = unsafe { passed.invoke(hook.detour) };
         assert_eq!((answer, CALLS.take()), (7, vec![passed]), "{}", hook.what);
         assert_eq!(FRAMES.with_borrow(Vec::len), 1, "{}", hook.what);
      }
      FRAMES.take();
   }

   /// An unnamed `Div` is a level of a leaf's path in a sheet without
   /// container rules too.
   #[test]
   fn a_node_is_below_every_div_though_no_rule_styles_one() {
      let css = "#list > node { gap: 1px; }\n#list > div > node { gap: 2px; }";
      let elements = Arc::new(ThemeSpec::parse_css(css).elements());
      IN_EFFECT.set(Some(Rc::new(InEffect {
         elements,
         images: Vec::new(),
         mode: ThemeMode::Dark,
         generation: 1,
      })));
      let bytes = stack(&[Some("list")]);
      let stack = Stack::new(&bytes);
      let frame = Frame::default();
      FRAMES.set(vec![frame; 2]);
      container(stack, 0, true, || None, |_| {});
      container(stack, 1, false, || None, |_| {});
      let sheet = IN_EFFECT.take().expect("sheet");
      let mut applied = Vec::new();
      leaf(&sheet, stack, Target::Node, None, None, |rule| applied.extend(rule.props.iter().cloned()));
      FRAMES.take();
      assert_eq!(applied, [Prop::Gap(Len::Px(2.0))]);
   }

   /// Only the `Div` laid out first under the names takes the letters of their
   /// text, not one further in or one without a name.
   #[test]
   fn a_rule_for_text_sets_the_letters_of_the_div_around_it() {
      let css = "#list > #title::text { letter-spacing: 2px; }";
      let sheet = ThemeSpec::parse_css(css).elements().dark;
      let said = |names: &[Option<&'static str>], since| {
         let bytes = stack(names);
         let mut said = Vec::new();
         lettered(&sheet, Stack::new(&bytes), since, |prop| said.push(prop.clone()));
         said
      };
      let spaced = [Prop::LetterSpacing(Len::Px(2.0))];
      assert_eq!(said(&[Some("list"), Some("title")], 1), spaced);
      assert_eq!(said(&[Some("list"), Some("title")], 2), []);
      assert_eq!(said(&[Some("list"), Some("other")], 1), []);
      assert_eq!(said(&[Some("list")], 0), []);
   }

   /// The heading of a text is styled alike with the ID accessibility gives
   /// it and without.
   #[test]
   fn a_text_with_an_id_of_its_own_is_styled_as_one_without() {
      let css = "#list > Text > div:not([id]) { gap: 1px; }\n#list Text::text { letter-spacing: 2px; }";
      let elements = Arc::new(ThemeSpec::parse_css(css).elements());
      let styled = |names: &[Option<&'static str>]| {
         IN_EFFECT.set(Some(Rc::new(InEffect {
            elements: Arc::clone(&elements),
            images: Vec::new(),
            mode: ThemeMode::Dark,
            generation: 1,
         })));
         let list = stack(&names[..1]);
         let bytes = stack(names);
         let text = Stack::new(&bytes);
         FRAMES.set(vec![Frame::default(); 2]);
         container(Stack::new(&list), 0, true, || None, |_| {});
         let mut said = Vec::new();
         let (sheet, since) = container(
            text,
            1,
            names.len() > 2 && !text.is_text(),
            || None,
            |rule| said.extend(rule.props.iter().cloned()),
         )
         .expect("sheet");
         lettered(&sheet, text, since, |prop| said.push(prop.clone()));
         IN_EFFECT.take();
         FRAMES.take();
         said
      };
      let text = Some("mana::components::text::Text");
      let whole = [Prop::Gap(Len::Px(1.0)), Prop::LetterSpacing(Len::Px(2.0))];
      assert_eq!(styled(&[Some("list"), text]), whole);
      assert_eq!(styled(&[Some("list"), text, Some("mana-text")]), whole);
   }

   /// A leaf's path is read only once a rule's names are all on it.
   #[test]
   fn a_leafs_path_waits_for_a_rule_whose_names_match() {
      let css = "#list > node { gap: 1px; }";
      let sheet = ThemeSpec::parse_css(css).elements().dark;
      let applied = |name| {
         let bytes = stack(&[Some(name)]);
         let stack = Stack::new(&bytes);
         let mut names = NameSet::default();
         stack.names(0).for_each(|name| names.insert_name(name));
         let frame = Frame {
            id_len: 1,
            named: true,
            names,
            ..Frame::default()
         };
         FRAMES.set(vec![frame]);
         READS.set(0);
         let mut applied = 0;
         leaf(&sheet, stack, Target::Node, None, None, |_| applied += 1);
         FRAMES.take();
         (READS.get(), applied)
      };
      assert_eq!(applied("other"), (0, 0));
      assert_eq!(applied("list"), (1, 1));
   }

   /// Every rule sees the width Discord gave the box, not one a rule before it
   /// wrote.
   #[test]
   fn a_rule_finds_a_node_by_the_width_discord_gave_it() {
      let css = "#body > node:width(72dpx) { width: 0; }\n#body > node:width(72dpx) { gap: 1px; }";
      let sheet = ThemeSpec::parse_css(css).elements().dark;
      let applied = |given: f32| {
         let bytes = stack(&[Some("body")]);
         let stack = Stack::new(&bytes);
         let mut names = NameSet::default();
         stack.names(0).for_each(|name| names.insert_name(name));
         FRAMES.set(vec![Frame {
            id_len: 1,
            named: true,
            names,
            ..Frame::default()
         }]);
         let mut applied = 0;
         let width = whole_width([0, given.to_bits()]);
         leaf(&sheet, stack, Target::Node, None, width, |_| applied += 1);
         FRAMES.take();
         applied
      };
      assert_eq!([72.0, 72.01, 71.99].map(applied), [2; 3]);
      assert_eq!([0.0, 71.5, 73.0, 1200.0, f32::NAN].map(applied), [0; 5]);
      assert_eq!(whole_width([1, 72.0_f32.to_bits()]), None, "rems");
   }

   const BOX: NodeStyle = NodeStyle {
      display:  0,
      position: 1,
      padding:  [8, 16, 24, 32],
      margin:   [40, 48, 56, 64],
      inset:    [72, 80, 88, 96],
      gap:      [104, 112],
      size:     [120, 128],
      min_size: [136, 144],
      max_size: [152, 160],
   };

   /// A `node` rule writes only what a full `Style` holds: no `auto` gap or
   /// padding, which GPUI holds as definite lengths, and nothing a node has
   /// no field for.
   #[test]
   fn a_node_rule_writes_only_what_a_style_holds() {
      let at = BOX;
      let mut style = [0xAA_u8; 168];
      let unwritten = [
         Prop::Gap(Len::Auto),
         Prop::Edge(Edges::Padding, 0, Len::Auto),
         Prop::Opacity(0.5),
         Prop::Edge(Edges::Radius, 0, Len::Px(4.0)),
      ];
      // SAFETY: a buffer as long as the fields `at` holds.
      unsafe {
         write_node(style.as_mut_ptr(), &at, &unwritten, false);
         assert_eq!(style, [0xAA; 168]);
         write_node(style.as_mut_ptr(), &at, &[Prop::Gap(Len::Px(4.0))], false);
      }
      assert_eq!(
         style[104..112],
         gpui::zoomed(4.0).to_ne_bytes(),
         "px in rems"
      );
   }

   /// A hidden `node` keeps its display, or the texts in it would be painted
   /// without a measure, which ends the process.
   #[test]
   fn a_hidden_node_keeps_its_display() {
      let mut style = [0xAA_u8; 168];
      // SAFETY: a buffer as long as the fields `BOX` holds.
      let mut write = |props: &[Prop], hidden| {
         let hidden = unsafe { write_node(style.as_mut_ptr(), &BOX, props, hidden) };
         (hidden, style)
      };
      assert_eq!(write(&[Prop::Hidden], false), (true, [0xAA; 168]));
      assert!(write(&[Prop::Gap(Len::Px(4.0))], true).0, "a later rule");
      assert_eq!(
         write(&OUT_OF_SIGHT, false).1[..2],
         [0xAA, 1],
         "out of its parent's flow"
      );
      let (hidden, style) = write(&[Prop::FlexBox], true);
      assert!(!hidden, "shown again");
      assert_eq!(style[0], gpui::DISPLAY_FLEX);
      assert_eq!(style[80..88], gpui::LENGTH_AUTO.to_ne_bytes());
      assert_eq!(style[96..104], length_word(Len::Dpx(-100_000.0)).to_ne_bytes());
   }

   /// An added `::before` and `::after` take no place, and the children
   /// Discord gave count as they would without them.
   #[test]
   fn an_added_child_takes_no_place() {
      let places = |added| {
         (0..4)
            .map(|index| place(index, 4, added))
            .collect::<Vec<_>>()
      };
      assert_eq!(places([0; 2]), [
         Some((1, 4)),
         Some((2, 4)),
         Some((3, 4)),
         Some((4, 4))
      ]);
      assert_eq!(places([1, 0]), [
         None,
         Some((1, 3)),
         Some((2, 3)),
         Some((3, 3))
      ]);
      assert_eq!(places([1, 1]), [
         None,
         Some((1, 2)),
         Some((2, 2)),
         None
      ]);
      assert_eq!(places([2, 0]), [
         None,
         None,
         Some((1, 2)),
         Some((2, 2))
      ]);
   }
}
