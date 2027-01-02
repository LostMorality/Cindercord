//! Rules for what an element paints (`::text`, `::icon`, `::image`, `::box`),
//! applied as GPUI paints it. Text, icons and images have no style of their
//! own: their element hands GPUI a finished color or set of corners. Each of
//! `Window`'s paint functions is hooked, and inside a matching element its
//! argument is swapped for a changed copy. Of Discord's memory only the clip of
//! a marker in the server row is written, until the marker is painted.
//!
//! The window's ID stack is as valid while painting as during layout, so a
//! selector is matched against the names on it.

#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub mod voice_message;

use std::{
   cell::{
      Cell,
      LazyCell,
      RefCell,
   },
   collections::HashSet,
   hash::{
      DefaultHasher,
      Hash as _,
      Hasher as _,
   },
};

use phoenix_sigs::{
   layout,
   locate::paint::QuadShape,
};
use phoenix_themes::elements::{
   Sheet,
   props::{
      Axis,
      Edges,
      Gradient,
      Len,
      Prop,
      Shadow,
      Sizes,
   },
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
      Hook,
      INTS,
      guard,
      layout::{
         at_zoom,
         stops,
      },
      path::{
         DEEPEST,
         Stack,
      },
      sheet,
      tint,
   },
   mana_theme::color_to_hsla,
   plain_status_icons::Text,
};

/// The four hooks, in the order of `Paints::subject`.
pub(super) const GLYPH: usize = 0;
pub const IMAGE: usize = 1;
const SVG: usize = 2;
pub const QUAD: usize = 3;
const ENDINGS: [Target; 4] = [Target::Text, Target::Image, Target::Icon, Target::Box];

pub static HOOKS: [Hook; 4] = [
   hook!("paint glyph", painted::<GLYPH>),
   hook!("paint image", painted::<IMAGE>),
   hook!("paint svg", painted::<SVG>),
   hook!("paint quad", painted::<QUAD>),
];

type Floats = [f32; 4];

thread_local! {
   /// How the letter being painted is blurred, and how often it is painted.
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   static VEILED: Cell<Option<(super::veil::Look, u16)>> = const { Cell::new(None) };
   /// What a hooked call reads in place of Discord's own argument.
   static FLOATS: Cell<Floats> = const { Cell::new([0.0; 4]) };
   static PATH: Cell<Text> = const { Cell::new(Text::EMPTY) };
   static QUAD_COPY: Cell<[u8; layout::PAINT_QUAD_CAP]> =
      const { Cell::new([0; layout::PAINT_QUAD_CAP]) };
   /// The rules each hook matched for the names on the last ID stack it saw.
   /// The glyphs of one run of text come one after another under the same
   /// stack.
   static MEMO: RefCell<[Memo; 4]> = RefCell::new(Default::default());
   /// Those matched for the last server's picture.
   static TILE: RefCell<Memo> = RefCell::new(Memo::default());
   static MESSAGES: RefCell<Messages> = RefCell::new(Messages::default());
   /// The last row painted in a menu, and its name. What is written in it comes
   /// after it.
   static ROW: Cell<Option<(Floats, &'static [u8])>> = const { Cell::new(None) };
   /// The last button filled, and its name. Its border is a box of its own,
   /// painted after what is written in it.
   static BUTTON: Cell<Option<(Floats, &'static [u8])>> = const { Cell::new(None) };
   /// The last tab filled like a button, and its name, for what is written in
   /// it.
   static ADD: Cell<Option<(Floats, &'static [u8])>> = const { Cell::new(None) };
}

#[derive(Default)]
struct Memo {
   /// The generation of the rules in effect the memo is of.
   sheet:  u64,
   /// Copied, since a name the stack held may be gone by the next call.
   names:  Vec<Box<[u8]>>,
   /// The height of the box, if a rule asks for one.
   height: Option<u32>,
   rules:  Vec<u32>,
}

/// # Safety
/// `call` is Discord's, of the paint function `KIND`.
unsafe fn painted<const KIND: usize>(mut call: Call) -> usize {
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   {
      let mut done = false;
      // SAFETY: the caller's call, of `KIND`.
      guard("painting a lens or a voice message", || unsafe {
         done = super::lens::paint(KIND, &call) || (KIND == QUAD && voice_message::hold(call));
      });
      if done {
         return 0;
      }
   }
   let mut clip = None;
   guard("painting", || {
      if KIND == QUAD {
         // SAFETY: `paint_quad`'s own arguments, decoded by `paints`.
         clip = unsafe { turn_marker(&mut call.x) };
         #[cfg(x86_desktop)]
         // SAFETY: as above.
         unsafe {
            square(&mut call.x);
         }
         // SAFETY: as above.
         unsafe { measure_quad(&call.x) };
         // SAFETY: as above.
         unsafe { record_box(&call.x) };
      } else {
         // SAFETY: the paint function `KIND`'s own arguments.
         unsafe { record_part(KIND, &call) };
         // SAFETY: as above.
         unsafe { note_message(KIND, &call) };
      }
      if KIND == GLYPH && let Some(found) = FOUND.get() {
         let slot = found.paints.subject[GLYPH];
         if call.x[slot] != 0 && super::gradient::registered() {
            // SAFETY: paint_glyph reads a four-float HSLA from this argument.
            let color = unsafe { (call.x[slot] as *const Floats).read_unaligned() };
            // SAFETY: the live window of this glyph.
            if let Some(tint) = unsafe {
               super::gradient::glyph(call.x[0], call.float(0, 1), call.float(1, 1), color)
            } {
               call.x[slot] = FLOATS.with(|cell| {
                  cell.set(tint);
                  cell.as_ptr() as usize
               });
            }
         }
      }
      // SAFETY: `Window`'s paint function's own arguments, decoded by `paints`.
      unsafe { repaint(KIND, &mut call) };
      if KIND == SVG
         && let Some(slot) = FOUND.get().and_then(|found| found.paints.path)
         // SAFETY: the path `paint_svg` takes, which the call below is handed
         // the copy of instead.
         && let Some(path) = unsafe { crate::plain_status_icons::painted(call.x[slot] as *mut _) }
      {
         call.x[slot] = PATH.with(|cell| {
            cell.set(path);
            cell.as_ptr() as usize
         });
      }
   });
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   if KIND == GLYPH
      && let Some((look, times)) = VEILED.take()
      && let Some(found) = FOUND.get()
   {
      let mut done = false;
      guard("blurring a letter", || {
         // SAFETY: the caller's call, which nothing passed on yet.
         done = unsafe { super::veil::letter(&call, found.paints.subject[GLYPH], look, times) };
      });
      if done {
         return 0;
      }
   }
   #[cfg(x86_desktop)]
   if KIND == IMAGE {
      let mut done = false;
      guard("blurring a picture", || {
         // SAFETY: the caller's call, which nothing passed on yet.
         done = unsafe { super::gray::blurred(&call) };
      });
      if done {
         return 0;
      }
   }
   // SAFETY: the caller's call, its subject at most swapped for a copy.
   let out = unsafe { HOOKS[KIND].pass(&call) };
   if let Some((at, clip)) = clip {
      // SAFETY: the window's own clip, which painting a quad neither moves nor
      // drops.
      unsafe { at.write_unaligned(clip) };
   }
   out
}

/// Keeps where an icon is painted, for the message parts told by their icon.
///
/// # Safety
/// `call` is of the hooked `paint_svg`.
unsafe fn note_icon(call: &Call) {
   if sheet(|sheet| sheet.index.any_ending_in(ENDINGS[QUAD])).is_some() {
      // SAFETY: the bounds `paint_svg` reads, four floats.
      let bounds = unsafe { (call.x[1] as *const Floats).read_unaligned() };
      if MESSAGES
         .try_with(|seen| seen.borrow_mut().icon(bounds))
         .unwrap_or(false)
      {
         crate::accessories::invalidate_discord_windows();
      }
   }
}

/// Keeps where the settings' cross is painted while plugins have buttons
/// beside it.
///
/// # Safety
/// `call` is of the hooked `paint_svg`.
unsafe fn note_cross(call: &Call) {
   if !crate::settings_pages::header::wanted() || call.x[1] == 0 {
      return;
   }
   // SAFETY: `Window`'s paint function's own window.
   let Some(stack) = FOUND.get().and_then(|found| unsafe { found.stack(call.x[0]) }) else {
      return;
   };
   // SAFETY: the bounds `paint_svg` reads, four floats.
   let bounds = unsafe { (call.x[1] as *const Floats).read_unaligned() };
   if crate::settings_pages::header::icon_painted(stack.names(0), bounds) {
      crate::accessories::invalidate_discord_windows();
   }
}

/// What a box is when the IDs around it don't say it.
fn box_part(quad: &Quad, stack: Stack<'_>) -> Option<&'static [u8]> {
   let own = stack.len().checked_sub(1).and_then(|last| stack.name(last));
   if own.is_some_and(|name| super::picture::measured(name, quad.get(quad.shape.bounds))) {
      crate::accessories::invalidate_discord_windows();
   }
   rail_part(quad.get(quad.shape.bounds), stack)
      .or_else(|| frame_part(quad, stack))
      .or_else(|| menu_part(quad, stack))
      .or_else(|| message_part(quad, stack))
      .or_else(|| cover_part(quad, stack))
      .or_else(|| matches_part(quad, stack))
      .or_else(|| list_part(quad, stack, token))
      .or_else(|| button_part(quad, stack, token))
      .or_else(|| pill_part(quad, stack, token))
}

/// What the names of [`list_part`] and [`button_part`] start with. They tell
/// the state of a box that has a name, and rules for that name keep theirs.
const STATES: [&[u8]; 2] = [b"list-row-", b"button-"];

/// The part of Discord a glyph or an icon is drawn in.
///
/// # Safety
/// `call` is of the hooked paint function `kind`.
unsafe fn drawn_part(kind: usize, call: &Call, stack: Stack<'_>) -> Option<&'static [u8]> {
   match kind {
      GLYPH => {
         let at = [call.float(0, 1), call.float(1, 1)];
         row_part(at, stack).or_else(|| pill_text(at, stack))
      },
      SVG => {
         // SAFETY: the bounds `paint_svg` reads, four floats.
         let bounds = unsafe { (call.x[1] as *const Floats).read_unaligned() };
         row_part(center(bounds), stack)
      },
      _ => None,
   }
}

/// Points the call's argument at a changed copy when rules match.
///
/// # Safety
/// `call` is of the hooked paint function `kind`.
#[allow(clippy::too_many_lines, reason = "one pass over what each kind takes")]
unsafe fn repaint(kind: usize, call: &mut Call) {
   if kind == SVG {
      // SAFETY: the caller's call of `paint_svg`.
      unsafe { note_icon(call) };
      // SAFETY: as above.
      unsafe { note_cross(call) };
   }
   let mut plain = *call;
   let x = &mut call.x;
   let window = x[0];
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   VEILED.set(None);
   #[cfg(x86_desktop)]
   if kind == IMAGE
      && super::gray::wanted()
      // SAFETY: the window being painted.
      && let Some(stack) = FOUND.get().and_then(|found| unsafe { found.stack(window) })
   {
      // SAFETY: the caller's arguments of `paint_image`.
      unsafe { super::gray::paint(stack, x) };
   }
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   if kind == IMAGE
      // SAFETY: the window being painted.
      && let Some(stack) = FOUND.get().and_then(|found| unsafe { found.stack(window) })
   {
      // SAFETY: the caller's arguments of `paint_image`.
      unsafe { super::image::cover::paint(stack, x) };
   }
   let wanted = |sheet: &Sheet| sheet.index.any_ending_in(ENDINGS[kind]);
   let (Some(sheet), Some(found)) = (sheet(wanted), FOUND.get()) else {
      return;
   };
   // SAFETY: the window being painted.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return;
   };
   if kind == QUAD {
      // SAFETY: the caller's arguments of `paint_quad`.
      unsafe { light_tile(&plain, &sheet, sheet.generation, stack) };
   }
   let subject = found.paints.subject[kind];
   let _ = MEMO.try_with(|memo| {
      let mut memo = memo.borrow_mut();
      let memo = &mut memo[kind];
      // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
      let boxed = (kind == QUAD && x[subject] != 0)
         .then(|| unsafe { Quad::read(x[subject] as *const u8, &found.paints.shape) });
      let bounds = boxed.map(|quad| quad.get(quad.shape.bounds));
      let part = boxed.map_or_else(
         // SAFETY: the caller's call of `kind`.
         || unsafe { drawn_part(kind, &plain, stack) },
         |quad| box_part(&quad, stack),
      );
      let height = bounds.filter(|_| sheet.index.heights).and_then(whole);
      matched(memo, &sheet, sheet.generation, kind, stack, part, height);
      let props = memo.rules.iter().flat_map(|&rule| sheet.rules[rule as usize].props.iter());
      if memo.rules.is_empty() || x[subject] == 0 {
         return;
      }
      if kind == QUAD {
         // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
         let host = unsafe { Quad::read(x[subject] as *const u8, &found.paints.shape) };
         let mut quad = host;
         let mut decor = Decor::default();
         // Discord gives only your own reactions a border.
         let borders = part == Some(REACTION) && host.filled() && !host.bordered();
         if borders {
            quad.set(host.shape.border_color, [0.0; 4]);
         }
         for prop in props {
            match prop {
               Prop::BorderColor(_) | Prop::Edge(Edges::BorderWidth, ..) if borders => {
                  put(&mut quad, prop);
               },
               _ => restyle(&mut quad, &host, prop),
            }
            decor.take(prop);
         }
         let after = if host.filled() { decor.around(&mut quad) } else { [vec![], vec![]] };
         let mut extra = |quads: &[Quad]| {
            for quad in quads {
               plain.x[subject] = quad.bytes.as_ptr() as usize;
               // SAFETY: the caller's call with a quad of the same shape,
               // which the function only reads.
               unsafe { HOOKS[QUAD].pass(&plain) };
            }
         };
         if after.iter().any(|quads| !quads.is_empty()) {
            extra(&after[0]);
            extra(&[quad]);
            extra(&after[1]);
            quad.bytes = Quad::empty(host.shape).bytes;
            quad.set(host.shape.bounds, host.get(host.shape.bounds));
         }
         x[subject] = QUAD_COPY.with(|cell| {
            cell.set(quad.bytes);
            cell.as_ptr() as usize
         });
         return;
      }
      // SAFETY: the color or corner radii the function reads, four floats.
      let mut floats = unsafe { (x[subject] as *const Floats).read_unaligned() };
      #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
      if let Some(Prop::PictureFilter(filter)) = props
         .clone()
         .rfind(|prop| matches!(prop, Prop::PictureFilter(_)))
         // SAFETY: the window being painted.
         && let Some((look, times)) = unsafe { super::veil::look(filter, stack, window) }
      {
         if kind == GLYPH {
            VEILED.set(Some((look, times)));
         } else if kind == IMAGE {
            super::veil::picture(look);
         }
      }
      for prop in props {
         match prop {
            Prop::TextColor(color) => floats = color_to_hsla(*color, None),
            Prop::BrandColor(color) if blurple(floats) => {
               floats = [&color_to_hsla(*color, None)[..3], &floats[3..]].concat().try_into().unwrap_or(floats);
            },
            // Its texture is the call's own, so it is painted with no size.
            Prop::Hidden if kind == IMAGE => x[1] = NOWHERE.as_ptr() as usize,
            Prop::Edge(Edges::Radius, corner, len) => set(&mut floats, *corner, px(*len)),
            _ => {},
         }
      }
      x[subject] = FLOATS.with(|cell| {
         cell.set(floats);
         cell.as_ptr() as usize
      });
   });
}

/// The side of a server's picture, its corners, and how far it is from the
/// window's edge.
const TILE_SIDE: f32 = 40.0;
const TILE_RADIUS: f32 = 12.0;
const TILE_LEFT: f32 = 16.0;

/// Where the picture of the server is whose marker has `bounds`, whether that
/// server is open or under the pointer, and how far the marker has grown.
fn tile_of([x, y, width, height]: Floats) -> Option<(Floats, &'static [u8], f32)> {
   // The marker of an unread server, of one under the pointer, and of the open
   // one. It slides in from beyond the window's edge.
   const UNREAD: f32 = 8.0;
   const HOVER: f32 = 20.0;
   const OPEN: f32 = 40.0;
   let slid = (-width..=0.0).contains(&x);
   let sized = (4.0..=TILE_LEFT).contains(&width) && height <= OPEN;
   if !(slid && sized) {
      return None;
   }
   let grown = ((height - UNREAD) / (HOVER - UNREAD)).clamp(0.0, 1.0);
   let name: &[u8] = if height > HOVER {
      b"guild-tile-selected"
   } else {
      b"guild-tile-hover"
   };
   let top = height.mul_add(0.5, y) - TILE_SIDE / 2.0;
   (grown > 0.0).then_some(([TILE_LEFT, top, TILE_SIDE, TILE_SIDE], name, grown))
}

/// Paints the shadows rules give the picture of a server, when the call's quad
/// is its marker: the picture is no box, and nothing on it tells its state.
///
/// # Safety
/// `call` is of `paint_quad`, in the window `stack` is of.
unsafe fn light_tile(call: &Call, sheet: &Sheet, generation: u64, stack: Stack<'_>) {
   let Some(found) = FOUND.get() else {
      return;
   };
   let subject = found.paints.subject[QUAD];
   if call.x[subject] == 0
      || crate::rail_row::active()
      || !stack
         .names(0)
         .last()
         .is_some_and(|name| name.ends_with(b"::NativeHalfPill"))
      || !stack.names(0).any(|name| name == b"guild")
   {
      return;
   }
   // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
   let mut tile = unsafe { Quad::read(call.x[subject] as *const u8, &found.paints.shape) };
   let shape = tile.shape;
   let Some((bounds, name, grown)) = tile_of(tile.get(shape.bounds)) else {
      return;
   };
   let _ = TILE.try_with(|memo| {
      let mut memo = memo.borrow_mut();
      matched(&mut memo, sheet, generation, QUAD, stack, Some(name), None);
      let mut decor = Decor::default();
      let props = memo
         .rules
         .iter()
         .flat_map(|&rule| sheet.rules[rule as usize].props.iter());
      props.for_each(|prop| decor.take(prop));
      if decor.shadows.is_empty() {
         return;
      }
      tile.set(shape.bounds, bounds);
      tile.set(shape.corner_radii, [TILE_RADIUS; 4]);
      let [ahead, _] = decor.around(&mut tile);
      // SAFETY: the window being painted.
      let clip = unsafe { clip_around(call.x[0], bounds) };
      let mut call = *call;
      for mut quad in ahead {
         let mut color = quad.get(shape.border_color);
         color[3] *= grown;
         quad.set(shape.border_color, color);
         call.x[subject] = quad.bytes.as_ptr() as usize;
         // SAFETY: the caller's call with a quad of the same shape, which the
         // function only reads.
         unsafe { HOOKS[QUAD].pass(&call) };
      }
      if let Some((at, clip)) = clip {
         // SAFETY: the window's own clip, which painting a quad neither moves
         // nor drops.
         unsafe { at.write_unaligned(clip) };
      }
   });
}

/// Widens the clip of `window` to the innermost one around it that `bounds`
/// fits across. What it returns puts the clip back.
///
/// # Safety
/// `window` is the live window being painted.
unsafe fn clip_around(window: usize, bounds: Floats) -> Option<(*mut Floats, Floats)> {
   // SAFETY: the caller's.
   let (clips, len) = unsafe { clips(window) }?;
   // SAFETY: the stack's entries, of 16 bytes each.
   let entry = |at: usize| unsafe { clips.add(at).read_unaligned() };
   let [left, _, across, _] = bounds;
   let wide = (0..len)
      .rev()
      .map(entry)
      .find(|[x, _, width, _]| *x <= left && x + width >= left + across)?;
   // SAFETY: as above, its last.
   let at = unsafe { clips.add(len - 1) };
   let clip = entry(len - 1);
   // SAFETY: as above.
   unsafe { at.write_unaligned(wide) };
   Some((at, clip))
}

/// The clips of `window`, each within the one before it, of which the last is
/// in effect.
///
/// # Safety
/// `window` is null or the live window being painted.
unsafe fn clips(window: usize) -> Option<(*mut Floats, usize)> {
   let stack = FOUND.get()?.paints.clips?;
   if window == 0 {
      return None;
   }
   // SAFETY: the decoded field is the pointer in the live window's clip Vec.
   let (clips, len) =
      unsafe { crate::folder_column::vec_of(window as *const u8, isize::try_from(stack).ok()?) }?;
   (2..=DEEPEST)
      .contains(&len)
      .then(|| (clips.cast_mut().cast(), len))
}

/// The bounds of an image that is not to show.
static NOWHERE: Floats = [0.0; 4];

/// Whether `color` is what Discord paints a thing in that has no color of its
/// own, `#5865f2`.
fn blurple(color: Floats) -> bool {
   const BLURPLE: [f32; 3] = [0.6526, 0.8556, 0.647];
   color
      .iter()
      .zip(BLURPLE)
      .all(|(is, blurple)| (is - blurple).abs() < 0.004)
}

/// Points the call's quad at a turned copy when it is the marker of an entry
/// in the server row, and lets it out of its box, which clips it. What it
/// returns puts the clip back.
///
/// # Safety
/// `x` are the arguments of `paint_quad`.
unsafe fn turn_marker(x: &mut [usize; INTS]) -> Option<(*mut Floats, Floats)> {
   let found = FOUND.get().filter(|_| crate::rail_row::active())?;
   let subject = found.paints.subject[QUAD];
   if x[subject] == 0 {
      return None;
   }
   // SAFETY: the window being painted.
   let (clips, len) = unsafe { clips(x[0]) }?;
   // SAFETY: the last two of the stack's entries, of 16 bytes each.
   let (at, clip, outer) = unsafe {
      let at = clips.add(len - 1);
      (at, at.read_unaligned(), at.sub(1).read_unaligned())
   };
   // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
   let mut quad = unsafe { Quad::read(x[subject] as *const u8, &found.paints.shape) };
   let shape = quad.shape;
   let bounds = crate::rail_row::turned(quad.get(shape.bounds), clip)?;
   // SAFETY: the window being painted.
   let in_row = unsafe { found.stack(x[0]) }?
      .names(0)
      .any(|name| name == crate::rail_row::ID.as_bytes());
   if !in_row || !quad.filled() || quad.bordered() {
      return None;
   }
   // A quarter turn to the left: the top right corner is the top left one.
   let mut radii = quad.get(shape.corner_radii);
   radii.rotate_left(1);
   quad.set(shape.bounds, bounds);
   quad.set(shape.corner_radii, radii);
   x[subject] = QUAD_COPY.with(|cell| {
      cell.set(quad.bytes);
      cell.as_ptr() as usize
   });
   // SAFETY: the stack's last entry, as above.
   unsafe { at.write_unaligned(outer) };
   Some((at, clip))
}

/// Points the call's quad at a copy with square corners when it is part of the
/// blocked users' search box.
///
/// # Safety
/// `x` are the arguments of `paint_quad`.
#[cfg(x86_desktop)]
unsafe fn square(x: &mut [usize; INTS]) {
   let Some(found) = FOUND.get().filter(|_| crate::blocked_users::held()) else {
      return;
   };
   let subject = found.paints.subject[QUAD];
   if x[0] == 0 || x[subject] == 0 {
      return;
   }
   // SAFETY: the window being painted.
   let inside = unsafe { found.stack(x[0]) }.is_some_and(|stack| {
      stack
         .names(0)
         .any(|name| name == crate::blocked_users::FIELD.as_bytes())
   });
   if !inside {
      return;
   }
   // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
   let mut quad = unsafe { Quad::read(x[subject] as *const u8, &found.paints.shape) };
   quad.set(quad.shape.corner_radii, [0.0; 4]);
   x[subject] = QUAD_COPY.with(|cell| {
      cell.set(quad.bytes);
      cell.as_ptr() as usize
   });
}

/// Brings `memo` up to date with the rules of `sheet`, of `generation`,
/// ending in hook `kind`'s target that match the names on `stack`.
fn matched(
   memo: &mut Memo,
   sheet: &Sheet,
   generation: u64,
   kind: usize,
   stack: Stack<'_>,
   part: Option<&[u8]>,
   height: Option<u32>,
) {
   let names = || stack.names(0).take(DEEPEST).chain(part);
   if memo.sheet == generation
      && memo.height == height
      && names().eq(memo.names.iter().map(|name| &**name))
   {
      return;
   }
   memo.sheet = generation;
   memo.height = height;
   memo.names = names().map(Box::from).collect();
   memo.rules.clear();
   let mut present = NameSet::default();
   names().for_each(|name| present.insert_name(name));
   let path = LazyCell::new(|| {
      let level = |name, target| {
         Level {
            name,
            target,
            container: false,
            ..Level::EMPTY
         }
      };
      let mut path = names().map(|name| level(name, Target::Div)).collect::<Vec<_>>();
      if let Some(last) = path.last_mut() {
         last.height = height;
      }
      path.push(level(&[], ENDINGS[kind]));
      path
   });
   let state = part.is_some_and(|part| STATES.iter().any(|start| part.starts_with(start)));
   // The path of the box by the name it has itself.
   let bare = LazyCell::new(|| {
      let mut path = path.clone();
      path.remove(path.len() - 2);
      if let [.., last, _] = &mut path[..] {
         last.height = height;
      }
      path
   });
   memo
      .rules
      .extend(sheet.index.ending_in(ENDINGS[kind]).filter(|&number| {
         let rule = &sheet.rules[number as usize];
         present.contains(&rule.required)
            && (rule.selector.matches(&path) || state && rule.selector.matches(&bare))
      }));
}

/// The pixels a length of a painted part comes to: `px` follow Discord's
/// zoom, `dpx` do not.
fn px(len: Len) -> Option<f32> {
   match len {
      Len::Px(px) => Some(at_zoom(px)),
      Len::Dpx(px) => Some(px),
      Len::Fraction(_) | Len::Auto => None,
   }
}

fn set(sides: &mut Floats, side: u8, value: Option<f32>) {
   if let Some(value) = value {
      sides[usize::from(side)] = value;
   }
}

/// The fills of header icons and the message box identify their painted bounds.
///
/// # Safety
/// `x` are the arguments of `paint_quad`.
unsafe fn measure_quad(x: &[usize; INTS]) {
   let icons = crate::double_click::finds_headers() || crate::context_menu::toolbar_secondary();
   let composer = crate::composer::room::active();
   if !icons && !composer {
      return;
   }
   let Some(found) = FOUND.get() else {
      return;
   };
   let quad = x[found.paints.subject[QUAD]] as *const u8;
   if quad.is_null() {
      return;
   }
   let shape = &found.paints.shape;
   // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
   let [color, bounds] = [shape.solid(), shape.bounds]
      .map(|at| unsafe { quad.add(at).cast::<Floats>().read_unaligned() });
   if icons {
      crate::double_click::quad_painted(color, bounds);
   }
   if composer {
      crate::composer::room::quad_painted(color, bounds);
   }
}

/// Notes where the text of the message [`crate::message_bounds`] looks for is
/// painted.
///
/// # Safety
/// `call` is of the paint function `kind`, not the quad's.
unsafe fn note_message(kind: usize, call: &Call) {
   if kind == SVG || !crate::message_bounds::wanted() {
      return;
   }
   // SAFETY: `Window`'s paint function's own window.
   let Some(stack) = FOUND.get().and_then(|found| unsafe { found.stack(call.x[0]) }) else {
      return;
   };
   if kind == GLYPH {
      crate::message_bounds::painted(stack.names(0), call.float(1, 1), None);
   } else if call.x[1] != 0 {
      // SAFETY: the bounds an image is painted in, four floats.
      let [_, y, _, height] = unsafe { (call.x[1] as *const Floats).read_unaligned() };
      crate::message_bounds::painted(stack.names(0), y, Some(height));
   }
}

/// Notes this quad for the debug shell while it records.
///
/// # Safety
/// `x` are the arguments of `paint_quad`.
unsafe fn record_box(x: &[usize; INTS]) {
   if !super::RECORDING.load(std::sync::atomic::Ordering::Acquire) {
      return;
   }
   let Some(found) = FOUND.get() else {
      return;
   };
   let at = x[found.paints.subject[QUAD]] as *const u8;
   if at.is_null() {
      return;
   }
   // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
   let quad = unsafe { Quad::read(at, &found.paints.shape) };
   if !quad.filled() && !quad.bordered() {
      return;
   }
   // SAFETY: `paint_quad`'s own window.
   let Some(stack) = (unsafe { found.stack(x[0]) }) else {
      return;
   };
   let shape = quad.shape;
   super::boxed(super::SeenBox {
      kind:     "box",
      path:     stack
         .names(0)
         .map(|name| String::from_utf8_lossy(name).into_owned())
         .collect(),
      bounds:   quad.get(shape.bounds),
      fill:     quad.get(shape.solid()),
      gradient: quad.bytes[shape.background..shape.background + 4] != [0; 4],
      radii:    quad.get(shape.corner_radii),
      widths:   quad.get(shape.border_widths),
      border:   quad.get(shape.border_color),
   });
}

/// Notes this glyph, image or icon for the debug shell while it records.
///
/// # Safety
/// `call` is of the paint function `kind`, not the quad's.
unsafe fn record_part(kind: usize, call: &Call) {
   if !super::RECORDING.load(std::sync::atomic::Ordering::Acquire) {
      return;
   }
   let Some(found) = FOUND.get() else {
      return;
   };
   let subject = call.x[found.paints.subject[kind]] as *const Floats;
   if subject.is_null() || (kind != GLYPH && call.x[1] == 0) {
      return;
   }
   // SAFETY: `Window`'s paint function's own window.
   let Some(stack) = (unsafe { found.stack(call.x[0]) }) else {
      return;
   };
   // SAFETY: the color or corners it reads, four floats.
   let floats = unsafe { subject.read_unaligned() };
   let bounds = if kind == GLYPH {
      [call.float(0, 1), call.float(1, 1), 0.0, 0.0]
   } else {
      // SAFETY: the bounds an image and an icon are painted in.
      unsafe { (call.x[1] as *const Floats).read_unaligned() }
   };
   let image = kind == IMAGE;
   super::boxed(super::SeenBox {
      kind: ["text", "image", "icon"][kind],
      path: stack
         .names(0)
         .map(|name| String::from_utf8_lossy(name).into_owned())
         .collect(),
      bounds,
      fill: if image { [0.0; 4] } else { floats },
      gradient: false,
      radii: if image { floats } else { [0.0; 4] },
      widths: [0.0; 4],
      border: [0.0; 4],
   });
}

/// A copy of a `PaintQuad`, its parts where `shape` has them.
#[derive(Clone, Copy)]
struct Quad {
   bytes: [u8; layout::PAINT_QUAD_CAP],
   shape: &'static QuadShape,
}

impl Quad {
   const fn empty(shape: &'static QuadShape) -> Self {
      Self {
         bytes: [0; layout::PAINT_QUAD_CAP],
         shape,
      }
   }

   /// # Safety
   /// `at` points to a `PaintQuad` of `shape`.
   const unsafe fn read(at: *const u8, shape: &'static QuadShape) -> Self {
      let mut quad = Self::empty(shape);
      // SAFETY: the caller's quad, `shape.bytes` long, which the locator
      // checked fits the copy.
      unsafe { std::ptr::copy_nonoverlapping(at, quad.bytes.as_mut_ptr(), shape.bytes) };
      quad
   }

   fn get(&self, at: usize) -> Floats {
      std::array::from_fn(|index| {
         let word = self.bytes[at + index * 4..at + index * 4 + 4].try_into().unwrap_or_default();
         f32::from_ne_bytes(word)
      })
   }

   fn set(&mut self, at: usize, value: Floats) {
      for (index, float) in value.iter().enumerate() {
         self.bytes[at + index * 4..at + index * 4 + 4].copy_from_slice(&float.to_ne_bytes());
      }
   }

   /// Fills it with a gradient at `angle`.
   fn fade(&mut self, angle: f32, stops: [(Floats, f32); 2]) {
      let at = self.shape.background;
      let words = crate::gpui::gradient(angle, stops);
      for (bytes, word) in self.bytes[at..at + layout::BACKGROUND]
         .as_chunks_mut::<4>()
         .0
         .iter_mut()
         .zip(words)
      {
         bytes.copy_from_slice(&word.to_ne_bytes());
      }
   }

   fn filled(&self) -> bool {
      let background = self.shape.background;
      self.bytes[background..background + 4] != [0; 4] || self.get(self.shape.solid())[3] > 0.0
   }

   fn bordered(&self) -> bool {
      self.get(self.shape.border_widths).iter().any(|&width| width > 0.0)
   }
}

/// What `::box` rules put on a filled quad beside its own parts.
#[derive(Default)]
struct Decor<'a> {
   gradient: Option<&'a Gradient>,
   shadows:  &'a [Shadow],
   current:  Option<Floats>,
   over:     Option<Floats>,
}

impl<'a> Decor<'a> {
   fn take(&mut self, prop: &'a Prop) {
      match prop {
         Prop::Gradient(gradient) => self.gradient = Some(gradient),
         // A color set after a gradient takes its place.
         Prop::Background(_) => self.gradient = None,
         Prop::Shadow(shadows) => self.shadows = shadows,
         Prop::TextColor(color) => self.current = Some(color_to_hsla(*color, None)),
         Prop::BackgroundOver(color) => self.over = Some(color_to_hsla(*color, None)),
         _ => {},
      }
   }

   /// Gives `quad` its gradient. The quads painted ahead of it, and after.
   fn around(&self, quad: &mut Quad) -> [Vec<Quad>; 2] {
      let shape = quad.shape;
      let mut ahead = Vec::new();
      let mut after = Vec::new();
      let bounds = quad.get(shape.bounds);
      let whole = *quad;
      let stops = self
         .gradient
         .and_then(|gradient| stops(gradient, self.current));
      if let (Some(gradient), Some(stops)) = (self.gradient, stops) {
         match stops[..] {
            [first, last] => quad.fade(gradient.angle, [first, last]),
            [first, middle, last] => {
               let mut start = *quad;
               let radii = quad.get(shape.corner_radii);
               let [near, far] = split(bounds, gradient.angle, middle.1);
               for (part, [bounds, corners]) in [(&mut start, near), (&mut *quad, far)] {
                  part.set(shape.bounds, bounds);
                  part.set(
                     shape.corner_radii,
                     std::array::from_fn(|at| radii[at] * corners[at]),
                  );
               }
               start.fade(gradient.angle, [(first.0, 0.0), (middle.0, 1.0)]);
               ahead.push(start);
               quad.fade(gradient.angle, [(middle.0, 0.0), (last.0, 1.0)]);
            },
            _ => {},
         }
      }
      // Discord parks some boxes past the window's edge, out of sight.
      let hidden = bounds[0] + bounds[2] <= 0.0;
      for shadow in self.shadows.iter().rev().filter(|_| !hidden) {
         let into = if shadow.inset { &mut after } else { &mut ahead };
         into.extend(shade(shadow).into_iter().map(|(widths, alpha)| {
            let mut edge = Quad::empty(shape);
            edge.bytes = quad.bytes;
            edge.bytes[shape.background..shape.background + layout::BACKGROUND].fill(0);
            let mut color = color_to_hsla(shadow.color, None);
            color[3] = alpha;
            let widths = if shadow.device {
               widths
            } else {
               widths.map(at_zoom)
            };
            edge.set(shape.border_color, color);
            edge.set(shape.border_widths, widths);
            edge.set(shape.bounds, bounds);
            if !shadow.inset {
               let [top, right, bottom, left] = widths;
               let [x, y, width, height] = bounds;
               edge.set(shape.bounds, [
                  x - left,
                  y - top,
                  width + left + right,
                  height + top + bottom,
               ]);
               let wide = widths.into_iter().fold(0.0, f32::max);
               edge.set(
                  shape.corner_radii,
                  edge.get(shape.corner_radii).map(|r| r + wide),
               );
            }
            edge
         }));
      }
      if let Some(color) = self.over {
         let mut over = whole;
         over.bytes[shape.background..shape.background + layout::BACKGROUND].fill(0);
         over.set(shape.solid(), color);
         over.set(shape.border_widths, [0.0; 4]);
         after.push(over);
      }
      [ahead, after]
   }
}

/// The two parts of `bounds` before and after `share` of the way along
/// `angle`, taken to the nearest side, and which corners each keeps.
fn split(bounds: Floats, angle: f32, share: f32) -> [[Floats; 2]; 2] {
   let [x, y, width, height] = bounds;
   let turned = angle.rem_euclid(360.0);
   let along = (45.0..135.0).contains(&turned) || (225.0..315.0).contains(&turned);
   let back = !(45.0..225.0).contains(&turned);
   let at = if back { 1.0 - share } else { share };
   let (first, second) = if along {
      ([[x, y, width * at, height], [1.0, 0.0, 0.0, 1.0]], [
         [width.mul_add(at, x), y, width * (1.0 - at), height],
         [0.0, 1.0, 1.0, 0.0],
      ])
   } else {
      ([[x, y, width, height * at], [1.0, 1.0, 0.0, 0.0]], [
         [x, height.mul_add(at, y), width, height * (1.0 - at)],
         [0.0, 0.0, 1.0, 1.0],
      ])
   };
   if back {
      [second, first]
   } else {
      [first, second]
   }
}

/// The borders that make `shadow`, widest first: how far each reaches from the
/// box's top, right, bottom and left edge, and its alpha. A shadow lies only
/// outside its box, or inside it when `inset`, as in CSS.
fn shade(shadow: &Shadow) -> Vec<(Floats, f32)> {
   shadow_rings(
      shadow.inset,
      [shadow.x, shadow.y, shadow.blur, shadow.spread],
      color_to_hsla(shadow.color, None)[3],
   )
}

/// [`shade`] of a shadow by its lengths and how opaque it is.
pub fn shadow_rings(inset: bool, [x, y, blur, spread]: [f32; 4], full: f32) -> Vec<(Floats, f32)> {
   let toward: f32 = if inset { -1.0 } else { 1.0 };
   let reach = |far: f32| {
      let far = spread + far;
      [
         toward.mul_add(-y, far),
         toward.mul_add(x, far),
         toward.mul_add(y, far),
         toward.mul_add(-x, far),
      ]
      .map(|width| width.max(0.0))
   };
   if blur <= 0.0 {
      return vec![(reach(0.0), full)];
   }
   // How dark a blurred edge is `at` blurs out of it, near enough a Gaussian's.
   let dark = |at: f32| {
      let up = f32::midpoint(1.0, -at).clamp(0.0, 1.0);
      full * up * up * 2.0f32.mul_add(-up, 3.0)
   };
   let steps = if blur <= 4.0 { 8_u8 } else { 20 };
   let mut under = 0.0;
   let mut layers = Vec::new();
   for step in 0..steps {
      let at = 2.0f32.mul_add(-(f32::from(step) + 0.5) / f32::from(steps), 1.0);
      let want = dark(at);
      let add = (want - under) / (1.0 - under).max(1.0e-3);
      under = want;
      let widths = reach(at * blur);
      if widths.iter().any(|&width| width > 0.0) && add > 0.0 {
         layers.push((widths, add));
      } else {
         break;
      }
   }
   layers
}

/// Sets a part of `quad` whether it has it or not.
fn put(quad: &mut Quad, prop: &Prop) {
   let shape = quad.shape;
   match prop {
      Prop::Background(color) => quad.set(shape.solid(), color_to_hsla(*color, None)),
      Prop::BorderColor(color) => quad.set(shape.border_color, color_to_hsla(*color, None)),
      Prop::Edge(Edges::BorderWidth | Edges::Radius, side, len) => {
         let at = if matches!(prop, Prop::Edge(Edges::Radius, ..)) {
            shape.corner_radii
         } else {
            shape.border_widths
         };
         let mut values = quad.get(at);
         set(&mut values, *side, px(*len));
         quad.set(at, values);
      },
      _ => {},
   }
}

/// One `::box` declaration on a `PaintQuad`, Discord's `host` as it came. An
/// element paints its background and its border as separate quads, the
/// border after its children, so a property changes only a quad that has
/// that part. A tint takes Discord's color, whatever rules wrote before it.
fn restyle(quad: &mut Quad, host: &Quad, prop: &Prop) {
   match prop {
      Prop::Background(_) if host.filled() => {
         let background = quad.shape.background;
         quad.bytes[background..background + layout::BACKGROUND].fill(0);
         put(quad, prop);
      },
      Prop::BackgroundTint(color) => {
         let (background, solid) = (host.shape.background, host.shape.solid());
         let under = host.get(solid);
         if host.bytes[background..background + 4] == [0; 4] && under[3] > 0.0 {
            quad.set(solid, tint(under, *color));
         }
      },
      Prop::BorderColor(_) | Prop::Edge(Edges::BorderWidth, ..) if quad.bordered() => {
         put(quad, prop);
      },
      Prop::Edge(Edges::Radius, ..) => put(quad, prop),
      // About its middle, since nothing around it moves.
      Prop::Size(Sizes::Size, axis, len) => {
         let at = quad.shape.bounds;
         let mut bounds = quad.get(at);
         let (start, side) = match axis {
            Axis::Width => (0, 2),
            Axis::Height => (1, 3),
         };
         if let Some(length) = px(*len) {
            bounds[start] += (bounds[side] - length) / 2.0;
            bounds[side] = length;
            quad.set(at, bounds);
         }
      },
      _ => {},
   }
}

/// What a quad of `bounds` straight in the server rail is, which has no name
/// of its own: the line under the first buttons, or a server button's marker.
fn rail_part([x, _, width, height]: Floats, stack: Stack<'_>) -> Option<&'static [u8]> {
   if stack.names(0).last() != Some(&b"rail-list"[..]) {
      return None;
   }
   if height <= 1.0 && width > 16.0 {
      return Some(b"rail-separator");
   }
   // The marker is mostly past the window's edge, see `server_button::marker`.
   (x < 0.0 && width <= 16.0).then_some(b"leyline::half_pill::NativeHalfPill")
}

/// What a box straight in the body of the window is, which has no name of its
/// own either: the line around the channel list has a top and a left side, the
/// one beside the chat a left side alone.
fn frame_part(quad: &Quad, stack: Stack<'_>) -> Option<&'static [u8]> {
   if stack.names(0).last() != Some(&b"app-body"[..]) {
      return None;
   }
   let [top, _, _, left] = quad.get(quad.shape.border_widths);
   (top > 0.0 && left > 0.0).then_some(b"sidebar-frame")
}

/// What a box straight in the window is that hides all of it: the one Discord
/// lays under its settings, in the color of the window itself.
fn cover_part(quad: &Quad, stack: Stack<'_>) -> Option<&'static [u8]> {
   let [x, y, width, _] = quad.get(quad.shape.bounds);
   let [.., alpha] = quad.get(quad.shape.solid());
   (stack.names(0).last() == Some(&b"workspace"[..])
      && x <= 0.0
      && y <= 0.0
      && width >= 400.0
      && alpha >= 1.0)
      .then_some(b"layer-cover")
}

/// What a box in a menu is, which has no name of its own: a row, filled while
/// it is under the pointer, unlike the lines between them. One that deletes or
/// bans is filled with red.
fn menu_part(quad: &Quad, stack: Stack<'_>) -> Option<&'static [u8]> {
   let mut names = stack.names(0).skip_while(|name| !name.starts_with(TRAP));
   names.next()?;
   let list = names.next() == Some(b"el")
      && names
         .next()
         .is_some_and(|name| name == b"el" || name.starts_with(b"mh."));
   if !list {
      return None;
   }
   let inside = [names.next(), names.next(), names.next()];
   let bounds @ [_, _, width, height] = quad.get(quad.shape.bounds);
   let part = match inside {
      [Some(b"el"), None, None] if height > 1.0 && quad.get(quad.shape.corner_radii)[0] > 0.0 => {
         let [hue, saturation, ..] = quad.get(quad.shape.solid());
         let red = saturation > 0.3 && !(0.05..=0.92).contains(&hue);
         let row = if red {
            &b"menu-item-danger"[..]
         } else {
            b"menu-item"
         };
         ROW.set(quad.filled().then_some((bounds, row)));
         return Some(row);
      },
      [Some(b"{}-{}"), Some(b"{}-{}"), None] if width <= 6.0 && quad.filled() => {
         Some(&b"menu-scrollbar"[..])
      },
      _ => None,
   };
   // The menu's own box, painted before its rows and after them.
   if inside[0].is_none() {
      ROW.set(None);
   }
   part
}

/// What the box over the message box is that lists what fits the text in it:
/// commands, people, emoji. It has no name, only its corners tell it from the
/// boxes of the message box itself.
fn matches_part(quad: &Quad, stack: Stack<'_>) -> Option<&'static [u8]> {
   const RADIUS: f32 = 5.0;
   (stack.names(0).last() == Some(&b"composer-area"[..])
      && quad.filled()
      && quad
         .get(quad.shape.corner_radii)
         .iter()
         .all(|radius| (radius - RADIUS).abs() < 0.5))
   .then_some(b"autocomplete")
}

/// What the fill of a row in the channel or the message list says of it, that
/// it is open or under the pointer. Discord names neither state.
fn list_part(
   quad: &Quad,
   stack: Stack<'_>,
   token: impl Fn(&str) -> Option<Floats>,
) -> Option<&'static [u8]> {
   const LISTS: [&[u8]; 2] = [b"dm-list-box", b"channel-list-box"];
   let [_, _, width, height] = quad.get(quad.shape.bounds);
   // A row, and not a badge or a button at its end.
   if !quad.filled()
      || height < 20.0
      || width < 2.0 * height
      || !stack.names(0).any(|name| LISTS.contains(&name))
   {
      return None;
   }
   let fill = quad.get(quad.shape.solid());
   let is = |name| token(name).is_some_and(|color| alike(color, fill));
   if is("interactive-background-selected") {
      return Some(b"list-row-selected");
   }
   ["interactive-background-hover", "background-mod-subtle"]
      .into_iter()
      .any(is)
      .then_some(b"list-row-hover")
}

/// What kind of button the fill of one of Discord's says it is.
fn button_part(
   quad: &Quad,
   stack: Stack<'_>,
   token: impl Fn(&str) -> Option<Floats>,
) -> Option<&'static [u8]> {
   const KINDS: [(&str, [&[u8]; 2]); 3] = [
      ("control-secondary-background", [
         b"button-secondary",
         b"button-secondary-hover",
      ]),
      ("control-primary-background", [
         b"button-primary",
         b"button-primary-hover",
      ]),
      ("control-critical-primary-background", [
         b"button-critical-primary",
         b"button-critical-primary-hover",
      ]),
   ];
   let mut last = [&b""[..]; 2];
   for name in stack.names(0) {
      last = [last[1], name];
   }
   let [button, id] = last;
   // The one over the list of chats is made of boxes without a name.
   let search = last == [b"el"; 2] && stack.names(0).any(|name| name == b"dm-header");
   let button = button.ends_with(b"::button::Button") && !id.starts_with(b"sunbird-");
   if !button && !search {
      return None;
   }
   let bounds = quad.get(quad.shape.bounds);
   if !quad.filled() {
      let filled = BUTTON
         .get()
         .filter(|&(of, _)| quad.bordered() && alike(of, bounds));
      if filled.is_some() {
         BUTTON.set(None);
      }
      return filled.map(|(_, name)| name);
   }
   let fill = quad.get(quad.shape.solid());
   let kind = KINDS.into_iter().find_map(|(name, [still, hovered])| {
      let is = |state| {
         token(&format!("{name}-{state}")).is_some_and(|color| alike(color, fill))
      };
      if is("default") {
         Some(still)
      } else {
         (is("hover") || is("active")).then_some(hovered)
      }
   });
   BUTTON.set(kind.map(|name| (bounds, name)));
   kind
}

/// What the fill of a tab that is a pill says of it: that it is open, under the
/// pointer, or the one Discord fills like a button.
fn pill_part(
   quad: &Quad,
   stack: Stack<'_>,
   token: impl Fn(&str) -> Option<Floats>,
) -> Option<&'static [u8]> {
   const FILLS: [(&str, &[u8]); 5] = [
      ("background-mod-strong", b"pill-tab-selected"),
      ("background-mod-subtle", b"pill-tab-hover"),
      ("control-primary-background-default", b"pill-tab-add"),
      ("control-primary-background-hover", b"pill-tab-add-hover"),
      ("control-primary-background-active", b"pill-tab-add-hover"),
   ];
   if !quad.filled() || !in_tabs(stack) {
      return None;
   }
   let fill = quad.get(quad.shape.solid());
   let known = FILLS
      .into_iter()
      .find(|(name, _)| token(name).is_some_and(|color| alike(color, fill)));
   // The last tab keeps some of its color while it is open. The others have
   // none.
   let open = fill[1] > 0.3 && fill[3] < 0.5;
   let name = known
      .map(|(_, name)| name)
      .or_else(|| open.then_some(b"pill-tab-add-open"));
   let bounds = quad.get(quad.shape.bounds);
   if let Some(name) = name.filter(|name| name.starts_with(b"pill-tab-add")) {
      ADD.set(Some((bounds, name)));
   } else if ADD.get().is_some_and(|(of, _)| alike(of, bounds)) {
      ADD.set(None);
   }
   name
}

/// The tab filled like a button that what is written at `at` is in.
fn pill_text(at: [f32; 2], stack: Stack<'_>) -> Option<&'static [u8]> {
   let (bounds, name) = ADD.get()?;
   (within(bounds, at) && in_tabs(stack)).then_some(name)
}

/// Whether what is painted is a tab of Discord's, which has no name.
fn in_tabs(stack: Stack<'_>) -> bool {
   stack.names(0).last() == Some(&b"el"[..])
      && stack.names(0).any(|name| name.ends_with(b"::tabs::TabBar"))
}

fn within([x, y, width, height]: Floats, [left, top]: [f32; 2]) -> bool {
   (x..x + width).contains(&left) && (y..y + height).contains(&top)
}

const TRAP: &[u8] = b"overlay-trap-";

/// The row of a menu what is painted at `at` lies in, which `menu_part` named.
fn row_part(at: [f32; 2], stack: Stack<'_>) -> Option<&'static [u8]> {
   let (bounds, name) = ROW.get()?;
   (within(bounds, at) && stack.names(0).any(|name| name.starts_with(TRAP))).then_some(name)
}

fn center([x, y, width, height]: Floats) -> [f32; 2] {
   [x + width / 2.0, y + height / 2.0]
}

const REACTION: &[u8] = b"message-reaction";

/// What the messages painted so far tell about the quads and icons to come.
#[derive(Default)]
struct Messages {
   /// The top and the height of the last message that mentions you.
   row:      Option<[f32; 2]>,
   /// The last mention, and what it is known by.
   pill:     Option<(Pill, Floats)>,
   /// Those that hold an icon, as only a channel's do. The icon comes after
   /// its box, so the box is known from the next frame on.
   channels: HashSet<Pill>,
}

/// The message a mention is in, and its left edge and width there.
type Pill = (u64, u32, u32);

impl Messages {
   /// Whether an icon at `bounds` shows that the last mention is a channel's,
   /// which was not known.
   fn icon(&mut self, [x, y, width, height]: Floats) -> bool {
      const MOST: usize = 1024;
      let Some((pill, [left, top, wide, high])) = self.pill else {
         return false;
      };
      let inside = (left..left + 8.0).contains(&x)
         && y >= top
         && y + height <= top + high
         && x + width <= left + wide;
      if !inside {
         return false;
      }
      self.pill = None;
      if self.channels.len() >= MOST {
         self.channels.clear();
      }
      self.channels.insert(pill)
   }

   /// What a mention at `bounds` in the message `content` is.
   fn mention(&mut self, content: &[u8], bounds: Floats) -> &'static [u8] {
      let mut hash = DefaultHasher::new();
      content.hash(&mut hash);
      let pill = (hash.finish(), bounds[0].to_bits(), bounds[2].to_bits());
      if self.channels.contains(&pill) {
         return b"message-mention-channel";
      }
      self.pill = Some((pill, bounds));
      b"message-mention"
   }

   /// What a quad straight in a message's row is: the fill under it, or the
   /// bar at its side.
   fn row(
      &mut self,
      [_, y, width, height]: Floats,
      fill: Floats,
      token: impl Fn(&str) -> Option<Floats>,
   ) -> Option<&'static [u8]> {
      const BAR: f32 = 6.0;
      if width <= BAR {
         return (self.row == Some([y, height])).then_some(b"message-mentioned-bar");
      }
      self.row = None;
      let is = |name| token(name).is_some_and(|color| alike(color, fill));
      let mentioned: &[u8] = if is("message-mentioned-background-default") {
         b"message-mentioned"
      } else if is("message-mentioned-background-hover") {
         b"message-mentioned-hover"
      } else {
         return is("message-background-hover").then_some(b"message-hover");
      };
      self.row = Some([y, height]);
      Some(mentioned)
   }
}

/// Whether two colors are one, but for how they were rounded.
fn alike(one: Floats, other: Floats) -> bool {
   one.iter()
      .zip(other)
      .all(|(one, other)| (one - other).abs() < 0.006)
}

fn token(name: &str) -> Option<Floats> {
   crate::mana_theme::read_token(name).map(|color| color_to_hsla(color, None))
}

/// What a box in a message is, which has no name of its own either.
fn message_part(quad: &Quad, stack: Stack<'_>) -> Option<&'static [u8]> {
   const CONTENT: &[u8] = b"message-content-";
   const PILL: f32 = 3.0;
   const CODE: f32 = 4.0;
   let mut last = [&b""[..]; 2];
   for name in stack.names(0) {
      last = [last[1], name];
   }
   let bounds = quad.get(quad.shape.bounds);
   let radius = quad.get(quad.shape.corner_radii)[0];
   let fill = quad.get(quad.shape.solid());
   match last {
      [_, name] if name.starts_with(CONTENT) => {
         if (radius - CODE).abs() < 0.5 {
            let whole = quad.filled() && quad.bordered();
            return Some(if whole {
               &b"message-code-inline"[..]
            } else {
               b"message-code-block"
            });
         }
         // A role's mention may have a color of its own.
         let mention = (radius - PILL).abs() < 0.5
            && token("mention-background").is_some_and(|color| alike(color, fill));
         mention
            .then(|| {
               MESSAGES
                  .try_with(|seen| seen.borrow_mut().mention(name, bounds))
                  .ok()
            })
            .flatten()
      },
      [name, b"el"] if name.starts_with(CONTENT) => {
         (bounds[2] <= 6.0 && quad.filled()).then_some(b"message-quote")
      },
      [row, b"el"] if row.ends_with(b"/reveal") && quad.filled() => {
         MESSAGES
            .try_with(|seen| seen.borrow_mut().row(bounds, fill, token))
            .ok()
            .flatten()
      },
      [_, name] if name.starts_with(b"reaction-") => {
         let mine = !quad.filled()
            || ["default", "hover"].iter().any(|state| {
               token(&format!("reaction-background-reacted-{state}"))
                  .is_some_and(|color| alike(color, fill))
            });
         Some(if mine {
            &b"message-reaction-me"[..]
         } else {
            REACTION
         })
      },
      _ => None,
   }
}

/// The height of `bounds`, if that is a whole number of pixels.
fn whole([.., height]: Floats) -> Option<u32> {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "a whole number from 0 to 4096"
   )]
   (height.fract() == 0.0 && (0.0..=4096.0).contains(&height)).then_some(height as u32)
}

#[cfg(test)]
mod tests {
   /// A gradient of three stops is two, and a shadow stays out of its box.
   #[test]
   fn a_marker_tells_which_picture_glows_and_how_much() {
      let tile = [16.0, 100.0, 40.0, 40.0];
      assert_eq!(
         tile_of([-12.0, 100.0, 16.0, 40.0]),
         Some((tile, &b"guild-tile-selected"[..], 1.0)),
      );
      assert_eq!(
         tile_of([-12.0, 110.0, 16.0, 20.0]),
         Some((tile, &b"guild-tile-hover"[..], 1.0)),
      );
      assert_eq!(tile_of([-12.0, 116.0, 16.0, 8.0]), None, "unread");
      assert_eq!(tile_of([80.0, 100.0, 16.0, 40.0]), None, "elsewhere");
   }

   #[test]
   fn halves_and_borders_lie_where_css_puts_them() {
      let [near, far] = split([10.0, 0.0, 24.0, 2.0], 90.0, 0.5);
      assert_eq!([near[0], far[0]], [[10.0, 0.0, 12.0, 2.0], [
         22.0, 0.0, 12.0, 2.0
      ]]);
      let [near, _] = split([0.0, 0.0, 10.0, 100.0], 0.0, 0.25);
      assert_eq!(near[0], [0.0, 75.0, 10.0, 25.0]);
      let shadow = |inset, x, blur, spread| {
         Shadow {
            inset,
            x,
            y: 0.0,
            blur,
            spread,
            color: Color::rgb(0xFF, 0, 0),
            device: false,
         }
      };
      assert_eq!(shade(&shadow(true, 2.0, 0.0, 0.0)), [(
         [0.0, 0.0, 0.0, 2.0],
         1.0
      )]);
      assert_eq!(shade(&shadow(false, 0.0, 0.0, 1.0)), [([1.0; 4], 1.0)]);
      let soft = shade(&shadow(false, 0.0, 3.0, 1.0));
      assert!(soft.is_sorted_by(|(near, _), (far, _)| near[0] > far[0]));
      assert!(soft[0].0[0] < 4.0 && soft.iter().all(|layer| layer.1 > 0.0));
   }

   use phoenix_themes::{
      Color,
      ThemeSpec,
   };

   use super::*;
   use crate::elements::path::tests::stack;

   /// What was matched for the names on one stack is not kept for others.
   #[test]
   fn matching_follows_the_names() {
      let elements = ThemeSpec::parse_css("#a::box { background: #ffffff; }").elements();
      let named = stack(&[Some("a")]);
      let mut memo = Memo::default();
      matched(
         &mut memo,
         &elements.dark,
         1,
         QUAD,
         Stack::new(&named),
         None,
         None,
      );
      assert_eq!(memo.rules.len(), 1);
      matched(
         &mut memo,
         &elements.dark,
         1,
         QUAD,
         Stack::new(&stack(&[Some("b")])),
         None,
         None,
      );
      assert_eq!(memo.rules, Vec::<u32>::new());
   }

   fn quad(background: Floats, widths: Floats) -> Quad {
      // As `paints` reads it on 2498 and 2.0.100805.
      const SHAPE: QuadShape = QuadShape {
         background:    0x4,
         bounds:        0x4C,
         corner_radii:  0x5C,
         border_widths: 0x6C,
         border_color:  0x7C,
         bytes:         0x8C,
      };
      let mut quad = Quad::empty(&SHAPE);
      quad.set(quad.shape.solid(), background);
      quad.set(quad.shape.border_widths, widths);
      quad.set(quad.shape.corner_radii, [8.0; 4]);
      quad
   }

   #[test]
   fn a_mention_with_an_icon_is_a_channels_from_the_next_frame_on() {
      let mut seen = Messages::default();
      let pill = [400.0, 500.0, 90.0, 26.0];
      let icon = [402.0, 504.0, 20.0, 20.0];
      assert!(!seen.icon(icon), "no mention yet");
      assert_eq!(seen.mention(b"message-content-1", pill), b"message-mention");
      assert!(!seen.icon([402.0, 540.0, 20.0, 20.0]), "an icon under it");
      assert!(!seen.icon([460.0, 504.0, 20.0, 20.0]), "an icon at its end");
      assert!(seen.icon(icon));
      assert!(!seen.icon(icon), "told once");
      let scrolled = [400.0, 300.0, 90.0, 26.0];
      assert_eq!(
         seen.mention(b"message-content-1", scrolled),
         b"message-mention-channel"
      );
      assert_eq!(seen.mention(b"message-content-2", pill), b"message-mention");
   }

   #[test]
   fn the_bar_beside_a_message_belongs_to_the_mention_before_it() {
      let mentioned = [0.1, 1.0, 0.5, 0.1];
      let hover = [0.0, 0.0, 0.5, 0.1];
      let token = |name: &str| {
         match name {
            "message-mentioned-background-default" => Some(mentioned),
            "message-background-hover" => Some(hover),
            _ => None,
         }
      };
      let mut seen = Messages::default();
      let (row, bar) = ([365.0, 10.0, 1270.0, 40.0], [365.0, 10.0, 2.0, 40.0]);
      let amber = [0.1, 1.0, 0.4, 1.0];
      assert_eq!(seen.row(bar, amber, token), None);
      assert_eq!(
         seen.row(row, mentioned, token),
         Some(&b"message-mentioned"[..])
      );
      assert_eq!(
         seen.row(bar, amber, token),
         Some(&b"message-mentioned-bar"[..])
      );
      assert_eq!(
         seen.row([365.0, 60.0, 2.0, 40.0], amber, token),
         None,
         "another message's"
      );
      assert_eq!(seen.row(row, hover, token), Some(&b"message-hover"[..]));
      assert_eq!(seen.row(bar, amber, token), None);
      assert_eq!(seen.row(row, amber, token), None);
   }

   #[test]
   fn a_row_and_a_button_are_told_by_their_fill() {
      let [open, hover, still, pressed] =
         [0.2, 0.12, 0.5, 0.7].map(|alpha| [0.0, 0.0, 0.5, alpha]);
      let token = |name: &str| {
         match name {
            "interactive-background-selected" => Some(open),
            "interactive-background-hover" => Some(hover),
            "control-secondary-background-default" => Some(still),
            "control-secondary-background-active" => Some(pressed),
            _ => None,
         }
      };
      let filled = |fill, bounds| {
         let mut quad = quad(fill, [0.0; 4]);
         quad.set(quad.shape.bounds, bounds);
         quad
      };
      let (row, badge) = ([80.0, 0.0, 280.0, 42.0], [80.0, 0.0, 30.0, 20.0]);
      let list = stack(&[Some("dm-list-box"), Some("dm-item")]);
      let part = |fill, bounds| list_part(&filled(fill, bounds), Stack::new(&list), token);
      assert_eq!(part(open, row), Some(&b"list-row-selected"[..]));
      assert_eq!(part(hover, row), Some(&b"list-row-hover"[..]));
      assert_eq!(part(open, badge), None);
      assert_eq!(part(still, row), None);
      assert_eq!(part([0.0; 4], row), None);
      let elsewhere = stack(&[Some("member-list")]);
      assert_eq!(list_part(&filled(open, row), Stack::new(&elsewhere), token), None);

      let button = |id, fill| {
         let names = stack(&[Some("mana_gpui::components::button::Button"), Some(id)]);
         button_part(&filled(fill, row), Stack::new(&names), token)
      };
      assert_eq!(button("find-conversation", still), Some(&b"button-secondary"[..]));
      assert_eq!(
         button("find-conversation", pressed),
         Some(&b"button-secondary-hover"[..])
      );
      assert_eq!(button("find-conversation", open), None);
      assert_eq!(button("sunbird-save", still), None);

      let search = stack(&[Some("dm-header"), Some("el"), Some("el")]);
      let part = |quad: &Quad| button_part(quad, Stack::new(&search), token);
      let mut line = quad([0.0; 4], [1.0; 4]);
      line.set(line.shape.bounds, row);
      assert_eq!(part(&filled(hover, row)), None);
      assert_eq!(part(&line), None, "of a button that is none of the kinds");
      assert_eq!(part(&filled(still, row)), Some(&b"button-secondary"[..]));
      assert_eq!(part(&line), Some(&b"button-secondary"[..]), "its border");
      assert_eq!(part(&line), None, "the border of another at its place");
      line.set(line.shape.bounds, badge);
      assert_eq!(part(&line), None, "another box");
   }

   #[test]
   fn a_pill_tab_is_told_by_its_fill() {
      let [open, hover, add, other] =
         [0.2, 0.1, 0.9, 0.5].map(|alpha| [0.0, 0.0, 0.5, alpha]);
      let token = |name: &str| {
         match name {
            "background-mod-strong" => Some(open),
            "background-mod-subtle" => Some(hover),
            "control-primary-background-default" => Some(add),
            _ => None,
         }
      };
      let tabs = stack(&[
         Some("leyline::hosted::tabs::TabBar"),
         Some("el"),
         Some("el"),
      ]);
      let bounds = [636.0, 140.0, 100.0, 32.0];
      let part = |fill, names: &[u8]| {
         let mut quad = quad(fill, [0.0; 4]);
         quad.set(quad.shape.bounds, bounds);
         pill_part(&quad, Stack::new(names), token)
      };
      let text = |at| pill_text(at, Stack::new(&tabs));
      assert_eq!(part(add, &tabs), Some(&b"pill-tab-add"[..]));
      assert_eq!(text([648.0, 161.0]), Some(&b"pill-tab-add"[..]));
      assert_eq!(text([600.0, 161.0]), None, "in the tab beside it");
      assert_eq!(part(hover, &tabs), Some(&b"pill-tab-hover"[..]));
      assert_eq!(part(open, &tabs), Some(&b"pill-tab-selected"[..]));
      assert_eq!(text([648.0, 161.0]), None, "it is open now");
      assert_eq!(part(add, &tabs), Some(&b"pill-tab-add"[..]));
      assert_eq!(part(other, &tabs), None);
      assert_eq!(text([648.0, 161.0]), None, "of a fill that says nothing");
      assert_eq!(
         part([0.65, 0.86, 0.65, 0.16], &tabs),
         Some(&b"pill-tab-add-open"[..])
      );
      assert_eq!(part(open, &stack(&[Some("el")])), None);
   }

   /// The state of a box adds to its name, where any other part replaces it.
   #[test]
   fn a_box_in_a_state_keeps_the_rules_for_its_name() {
      let css = "#dm::box { background: #fff; } #dm:height(42dpx)::box { background: #fff; } \
                 #dm #list-row-selected::box { background: #fff; }";
      let elements = ThemeSpec::parse_css(css).elements();
      let named = stack(&[Some("dm")]);
      let rules = |part: &[u8]| {
         let mut memo = Memo::default();
         let stack = Stack::new(&named);
         matched(&mut memo, &elements.dark, 1, QUAD, stack, Some(part), Some(42));
         memo.rules
      };
      assert_eq!(rules(b"list-row-selected"), [0, 1, 2]);
      assert_eq!(rules(b"message-hover"), [0_u32], "as anything under it");
   }

   #[test]
   fn a_box_changes_only_the_part_it_has() {
      let white = Prop::Background(Color::rgb(255, 255, 255));
      let tinted = Prop::BackgroundTint(Color::rgba(255, 0, 0, 128));
      let red = Prop::BorderColor(Color::rgb(255, 0, 0));
      let square = (0..4).map(|corner| Prop::Edge(Edges::Radius, corner, Len::Px(0.0)));
      let square = square.collect::<Vec<_>>();
      let mut background = quad([0.0, 0.0, 0.1, 1.0], [0.0; 4]);
      let mut border = quad([0.0; 4], [1.0; 4]);
      let host = quad([0.5, 0.5, 0.5, 0.5], [0.0; 4]);
      let mut tinted_background = host;
      let blue = Color::rgba(0, 0, 255, 64);
      for prop in [&tinted, &white, &Prop::BackgroundTint(blue)] {
         restyle(&mut tinted_background, &host, prop);
      }
      for quad in [&mut background, &mut border] {
         let host = *quad;
         for prop in [&tinted, &white, &red].into_iter().chain(&square) {
            restyle(quad, &host, prop);
         }
      }
      let shape = background.shape;
      let white = color_to_hsla(Color::rgb(255, 255, 255), None);
      assert_eq!(background.get(shape.solid()), white);
      let blue = color_to_hsla(blue, None);
      assert_eq!(tinted_background.get(shape.solid()), [blue[0], blue[1], blue[2], 0.5 * blue[3]]);
      assert_eq!(background.get(shape.border_color), [0.0; 4], "no border to color");
      assert_eq!(border.get(shape.solid()), [0.0; 4], "no background to fill");
      assert_eq!(border.get(shape.border_color), color_to_hsla(Color::rgb(255, 0, 0), None));
      assert_eq!(background.get(shape.corner_radii), [0.0; 4]);
      assert_eq!(border.get(shape.corner_radii), [0.0; 4]);
   }
}
