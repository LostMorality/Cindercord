//! The page nodes a plugin styles itself: a box laid out and colored as CSS
//! would, and text of any size and weight.

use std::{
   borrow::Cow,
   cell::Cell,
};

use phoenix_runtime::{
   BoxHover,
   BoxShadow,
   BoxStyle,
   Justify,
   LabelStyle,
   PageNode,
};

use super::{
   FLEX_NOWRAP,
   FLEX_WRAP,
   POSITION_ABSOLUTE,
   Tree,
   W_FULL,
   WHITE_SPACE_NOWRAP,
   align_items,
   gpui_px,
   over_dialog,
};
use crate::{
   gpui::{
      self,
      OVERFLOW_HIDDEN,
      RawDiv,
      Style,
      plugins::width,
   },
   mana_theme,
};

/// GPUI's `JustifyContent`, as `StyleRefinement` stores it.
const fn justify_content(justify: Justify) -> u8 {
   match justify {
      Justify::Start => 2,
      Justify::End => 3,
      Justify::Center => 4,
      Justify::Between => 6,
   }
}

/// Discord's present name for a variable only its web client still has, the
/// same pairs a theme's old names are read as.
fn present_name(name: &str) -> Option<&'static str> {
   Some(match name {
      "background-primary" => "background-base-low",
      "background-secondary" | "background-secondary-alt" => "background-base-lower",
      "background-tertiary" => "background-base-lowest",
      "background-floating" => "background-surface-high",
      "background-modifier-hover" => "background-mod-subtle",
      "background-modifier-active" | "background-modifier-selected" => "background-mod-strong",
      "background-modifier-accent" => "border-subtle",
      "header-primary" => "text-strong",
      "header-secondary" => "text-subtle",
      "text-normal" => "text-default",
      "interactive-normal" => "interactive-text-default",
      "interactive-hover" => "interactive-text-hover",
      "interactive-active" => "interactive-text-active",
      "brand-experiment" | "brand-500" => "background-brand",
      "text-danger" => "text-feedback-critical",
      "text-link-low-saturation" => "text-link",
      "input-border" => "input-border-default",
      "white-500" => "white",
      _ => return None,
   })
}

/// The theme's color for the variable `name`, or the color a `#rrggbb` or
/// `#rrggbbaa` is, that many percent as opaque with `/85` after it.
pub(super) fn variable(name: &str) -> Option<[f32; 4]> {
   let Some((name, share)) = name.split_once('/') else {
      return whole(name);
   };
   let share = share.parse::<u8>().ok().filter(|share| *share <= 100)?;
   let mut color = whole(name)?;
   color[3] *= f32::from(share) / 100.0;
   Some(color)
}

fn whole(name: &str) -> Option<[f32; 4]> {
   if let Some(hex) = name.strip_prefix('#') {
      // A sign would parse too.
      if !hex.bytes().all(|digit| digit.is_ascii_hexdigit()) {
         return None;
      }
      let color = u32::from_str_radix(hex, 16).ok()?;
      let argb = match hex.len() {
         6 => 0xFF00_0000 | color,
         8 => color.rotate_right(8),
         _ => return None,
      };
      return Some(gpui::argb_to_hsla(argb));
   }
   mana_theme::read_token(name)
      .or_else(|| mana_theme::read_token(present_name(name)?))
      .map(|color| mana_theme::color_to_hsla(color, None))
}

/// The angle of a gradient from the top to the bottom.
const DOWN: f32 = 180.0;

/// The color or colors a box's background names, the second one the bottom's.
pub(super) fn fill(name: &str) -> Option<([f32; 4], Option<[f32; 4]>)> {
   match name.split_once(' ') {
      Some((from, to)) => Some((variable(from)?, Some(variable(to)?))),
      None => Some((variable(name)?, None)),
   }
}

fn points(length: u32) -> u64 {
   gpui_px(f32::from(u16::try_from(length).unwrap_or(u16::MAX)))
}

fn layout(s: &Style, style: &BoxStyle) {
   s.lengths(&s.at.gap, points(style.gap));
   s.set(s.at.align_items, align_items(style.align));
   s.set(s.at.justify_content, justify_content(style.justify));
   s.set(s.at.flex_wrap, if style.wrap { FLEX_WRAP } else { FLEX_NOWRAP });
   if style.fill {
      s.length(s.at.size[0], W_FULL);
      // Without this a long line inside would hold the box open.
      s.length(s.at.min_size[0], gpui_px(0.0));
   } else if let Some(width) = style.width {
      s.length(s.at.size[0], points(width));
   }
   if let Some(width) = style.min_width {
      s.length(s.at.min_size[0], points(width));
   }
   if let Some(width) = style.max_width {
      s.length(s.at.max_size[0], points(width));
   }
   if let Some(height) = style.height {
      s.length(s.at.size[1], points(height));
   }
   let (across, along) = style.padding;
   let [top, right, bottom, left] = s.at.padding;
   s.lengths(&[right, left], points(across));
   s.lengths(&[top, bottom], points(along));
   let (above, below) = style.margin;
   if above > 0 {
      s.length(s.at.margin[0], points(above));
   }
   if below > 0 {
      s.length(s.at.margin[2], points(below));
   }
}

#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 hover style uses it"))]
fn hover_look(s: &Style, hover: &BoxHover) {
   if let Some(color) = hover.background.as_deref().and_then(variable) {
      s.solid_background(color);
   }
   if let Some(color) = hover.border.as_deref().and_then(variable) {
      s.hsla(s.at.border_color, color);
   }
   s.float(s.at.opacity, hover.opacity);
}

/// `label` in its own size, weight and color.
pub(super) fn label_div(label: &LabelStyle) -> Option<RawDiv> {
   label_sized(label, f32::from(u16::try_from(label.size).unwrap_or(u16::MAX)))
}

/// [`label_div`] `size` pixels large.
pub(super) fn label_sized(label: &LabelStyle, size: f32) -> Option<RawDiv> {
   let color = label
      .color
      .as_deref()
      .and_then(variable)
      .unwrap_or_else(|| over_dialog(1.0));
   let weight = f32::from(u16::try_from(label.weight).unwrap_or(u16::MAX));
   let draw = if label.chat {
      gpui::chat_text_line
   } else {
      gpui::text_line
   };
   let text = label.lines.map_or(Cow::Borrowed(label.text.as_str()), |lines| {
      let room = u64::from(lines.width) * 1000 / u64::from(label.size.max(1));
      clamped(&label.text, lines.most, u32::try_from(room).unwrap_or(u32::MAX))
   });
   let mut line = draw(&text, color, size, Some(weight))?;
   gpui::style_div(&mut line, |s| {
      s.float(s.at.opacity, label.opacity);
      if let Some(font) = &label.font {
         s.shared_string(
            s.at.font_family,
            gpui::SharedString::from_static(gpui::intern_str(font)),
         );
      }
      if label.clip {
         s.length(s.at.min_size[0], gpui_px(0.0));
         s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
         s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      }
      if let Some(lines) = label.lines {
         let length = if label.chat { gpui::zoomed } else { gpui_px };
         let tall = size * lines.height;
         let most = f32::from(u16::try_from(lines.most).unwrap_or(u16::MAX));
         s.length(s.at.line_height, length(tall));
         s.length(s.at.max_size[1], length(tall * most));
         s.length(s.at.min_size[0], gpui_px(0.0));
         s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
      }
   });
   Some(line)
}

/// How many nodes that change color under the pointer go inside each other.
/// Each draws what is in it twice, so more would take a frame too long.
const MOST_COLORS: usize = 4;

thread_local! {
   static COLORS: Cell<usize> = const { Cell::new(0) };
}

/// A node being drawn in both its colors, until dropped.
struct Coloring;

impl Coloring {
   /// `None` inside [`MOST_COLORS`] others.
   fn begin() -> Option<Self> {
      let within = COLORS.get();
      (within < MOST_COLORS).then(|| {
         COLORS.set(within + 1);
         Self
      })
   }
}

impl Drop for Coloring {
   fn drop(&mut self) {
      COLORS.set(COLORS.get() - 1);
   }
}

/// Draws the text and the icons of `node` in `color`, whatever it held. A box
/// takes no presses in it, as the one it lies over takes them.
fn recolor(node: &mut PageNode, color: &str) {
   if let phoenix_runtime::PageKind::Box(style) = &mut node.kind {
      style.pressable = false;
   }
   if let phoenix_runtime::PageKind::Label(label) = &mut node.kind {
      label.color = Some(color.to_owned());
   }
   if let phoenix_runtime::PageKind::Markup { look, .. } = &mut node.kind {
      look.color = Some(color.to_owned());
   }
   if matches!(node.kind, phoenix_runtime::PageKind::Icon { .. }) {
      node.extras.icon_color = Some(color.to_owned());
   }
   if let Some(line) = &mut node.extras.underline {
      color.clone_into(line);
   }
   for child in &mut node.children {
      recolor(child, color);
   }
}

/// `text` cut to `most` lines of `room` thousandths of its size each, with an
/// ellipsis for what is left out. GPUI's own limit loses the ellipsis where
/// words leave room on a line, so this counts the lines.
fn clamped(text: &str, most: u32, room: u32) -> Cow<'_, str> {
   const ELLIPSIS: &str = "\u{2026}";
   let starts = lines_of(text, room);
   let most = usize::try_from(most).unwrap_or(usize::MAX);
   let Some(&(_, end)) = most.checked_sub(1).and_then(|last| starts.get(last)) else {
      return Cow::Borrowed(text);
   };
   if starts.len() == most {
      return Cow::Borrowed(text);
   }
   let start = starts[most - 1].0;
   let mut last = text[start..end].trim_end();
   while !last.is_empty() && width(last) + width(ELLIPSIS) > room {
      last = &last[..last.floor_char_boundary(last.len() - 1)];
   }
   Cow::Owned(format!("{}{}{ELLIPSIS}", &text[..start], last.trim_end()))
}

/// Where the lines of `text` start and end when it wraps at `room`: between
/// words, inside of one wider than a line, and at its own line ends.
fn lines_of(text: &str, room: u32) -> Vec<(usize, usize)> {
   let mut lines = Vec::new();
   let mut start = 0;
   for own in text.split_inclusive('\n') {
      let end = start + own.len();
      let (mut from, mut taken) = (start, 0);
      let mut at = start;
      for word in own.split_inclusive(' ') {
         let shown = width(word.trim_end());
         if taken > 0 && taken + shown > room {
            lines.push((from, at));
            (from, taken) = (at, 0);
         }
         if shown > room {
            for (offset, letter) in word.char_indices() {
               let wide = width(letter.encode_utf8(&mut [0; 4]));
               if taken > 0 && taken + wide > room {
                  lines.push((from, at + offset));
                  (from, taken) = (at + offset, 0);
               }
               taken += wide;
            }
         } else {
            taken += width(word);
         }
         at += word.len();
      }
      lines.push((from, end));
      start = end;
   }
   lines
}

/// How far from a line's bottom its underline is: half of the 4 pixels a line
/// is taller than its text, and most of what reaches under the letters.
fn underline_inset(size: u32) -> f32 {
   0.12f32.mul_add(f32::from(u16::try_from(size).unwrap_or(u16::MAX)), 2.0).floor()
}

/// The rings of `shadow` around or in the edge of a box with borders `border`
/// wide and corners of `radius`, over which its color fades.
fn shadow_rings(shadow: &BoxShadow, border: u32, radius: u32) -> Vec<RawDiv> {
   let Some(color) = variable(&shadow.color) else {
      return Vec::new();
   };
   let px = |length: u32| f32::from(u16::try_from(length).unwrap_or(u16::MAX));
   let rings = crate::elements::shadow_rings(
      shadow.inset,
      [shadow.x, shadow.y, shadow.blur, shadow.spread],
      color[3],
   );
   rings
      .into_iter()
      .filter_map(|(widths, alpha)| {
         let mut ring = gpui::raw_div()?;
         gpui::style_div(&mut ring, |s| {
            s.set(s.at.position, POSITION_ABSOLUTE);
            // What an inset counts from is inside the border.
            for (side, width) in s.at.inset.into_iter().zip(widths) {
               let out = if shadow.inset { 0.0 } else { width };
               s.length(side, gpui_px(-out - px(border)));
            }
            for (side, width) in s.at.border_widths.into_iter().zip(widths) {
               s.length(side, gpui_px(width));
            }
            let wide = if shadow.inset {
               0.0
            } else {
               widths.into_iter().fold(0.0, f32::max)
            };
            s.lengths(&s.at.corner_radii, gpui_px(px(radius) + wide));
            s.hsla(s.at.border_color, [color[0], color[1], color[2], alpha]);
         });
         Some(ring)
      })
      .collect()
}

/// A line in `color` under all text in `div`, where the build's style has one.
pub(super) fn underline(div: &mut RawDiv, color: &str) {
   gpui::style_div(div, |s| {
      if let Some(line) = s.at.underline
         && let Some(color) = variable(color)
      {
         s.colored_text_line(line, 1.0, color);
      }
   });
}

impl Tree<'_> {
   /// `label` with a line under it while the pointer is on it. A line of its
   /// own, as GPUI lays text out before it knows what the pointer is on.
   pub(super) fn underlined(&self, node: &PageNode, label: &LabelStyle) -> Option<RawDiv> {
      let text = label_div(label)?;
      let mut line = gpui::raw_div()?;
      gpui::style_div(&mut line, |s| {
         let [_, right, bottom, left] = s.at.inset;
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&[right, left], gpui_px(0.0));
         s.length(bottom, gpui_px(underline_inset(label.size)));
         s.length(s.at.size[1], gpui_px(1.0));
         s.solid_background(
            label
               .color
               .as_deref()
               .and_then(variable)
               .unwrap_or_else(|| over_dialog(1.0)),
         );
      });
      let mut over = gpui::raw_div()?;
      gpui::style_div(&mut over, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
         s.float(s.at.opacity, 0.0);
      });
      gpui::hover_style(&mut over, &format!("{}-line", self.id(node)), |s| {
         s.float(s.at.opacity, 1.0);
      });
      Some(gpui::push_div(text, gpui::push_div(over, line)))
   }

   /// `node`, a box, a label or an icon, with all its text and icons in
   /// `color` while the pointer is on it. Drawn twice, one over the other, as
   /// GPUI lays text out before it knows what the pointer is on.
   pub(super) fn recolored(&self, node: &PageNode, color: &str) -> Option<RawDiv> {
      let Some(_coloring) = Coloring::begin() else {
         return self.build_lined(node);
      };
      let mut colored = node.clone();
      recolor(&mut colored, color);
      let fills = matches!(&node.kind, phoenix_runtime::PageKind::Box(style) if style.fill);
      // In a box of its own, as `node` may have a hover style already.
      let mut plain = gpui::raw_div()?;
      if fills {
         gpui::style_div(&mut plain, |s| s.length(s.at.size[0], W_FULL));
      }
      if !gpui::hover_style(&mut plain, &format!("{}-plain", self.id(node)), |s| {
         s.float(s.at.opacity, 0.0);
      }) {
         return self.build_lined(node);
      }
      let plain = gpui::push_div(plain, self.build_lined(node)?);
      let colored = self.build_lined(&colored)?;
      let mut over = gpui::raw_div()?;
      gpui::style_div(&mut over, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
         s.float(s.at.opacity, 0.0);
      });
      gpui::hover_style(&mut over, &format!("{}-colored", self.id(node)), |s| {
         s.float(s.at.opacity, 1.0);
      });
      let mut both = gpui::raw_div()?;
      gpui::style_div(&mut both, |s| {
         s.float(s.at.flex_shrink, 0.0);
         if fills {
            s.length(s.at.size[0], W_FULL);
         }
      });
      Some(gpui::push_div(
         gpui::push_div(both, plain),
         gpui::push_div(over, colored),
      ))
   }

   /// The children in a container drawn as `style` says.
   pub(super) fn styled_box(&self, node: &PageNode, style: &BoxStyle) -> Option<RawDiv> {
      let mut div = if style.row {
         gpui::h_row(0.0, false)?
      } else {
         gpui::v_stack(0.0)?
      };
      gpui::style_div(&mut div, |s| {
         layout(s, style);
         s.lengths(&s.at.corner_radii, points(style.radius));
         if style.border_width > 0 {
            s.lengths(&s.at.border_widths, points(style.border_width));
            // A border without a color keeps its room, as a transparent one.
            let color = style.border.as_deref().and_then(variable);
            s.hsla(s.at.border_color, color.unwrap_or([0.0; 4]));
         }
         match style.background.as_deref().and_then(fill) {
            Some((from, Some(to))) => s.gradient_background(DOWN, [(from, 0.0), (to, 1.0)]),
            Some((color, None)) => s.solid_background(color),
            None => {},
         }
         s.float(s.at.opacity, style.opacity);
      });
      #[cfg(x86_desktop)]
      if let Some(hover) = &style.hover
         && gpui::supports_hover_style()
      {
         gpui::hover_style(&mut div, &self.id(node), |s| hover_look(s, hover));
      }
      for shadow in node.extras.shadows.iter().rev() {
         for ring in shadow_rings(shadow, style.border_width, style.radius) {
            div = gpui::push_div(div, ring);
         }
      }
      let div = self.children(div, node);
      if !style.pressable {
         return Some(div);
      }
      let mut div = div;
      crate::floating_panels::leave_press_to_control(&mut div);
      Some(self.pressed(div, node))
   }
}

#[cfg(test)]
mod tests {
   use super::{
      Coloring,
      MOST_COLORS,
      clamped,
      fill,
   };

   #[test]
   fn only_so_many_color_changes_go_inside_each_other() {
      let mut within = (0..MOST_COLORS)
         .map(|_| Coloring::begin().expect("there is room"))
         .collect::<Vec<_>>();
      assert!(Coloring::begin().is_none());
      assert!(within.pop().is_some());
      assert!(Coloring::begin().is_some());
   }

   #[test]
   fn a_label_of_some_lines_ends_in_an_ellipsis() {
      // Ten of these letters fill a line.
      let room = 4_880;
      assert_eq!(clamped("aaaa aaaa", 1, room), "aaaa aaaa");
      assert_eq!(clamped("aaaaaa aaaaaa aaa", 1, room), "aaaaaa\u{2026}");
      assert_eq!(clamped("aaaaaa aaaaaa aaa", 2, room), "aaaaaa aaaaaa aaa");
      assert_eq!(clamped("aaaaaaaaaa aaaaaaaaaa", 1, room), "aaaaaaa\u{2026}");
      assert_eq!(clamped("aaaaaaaaaaaaaaaaaaaaaaaa", 2, room), "aaaaaaaaaaaaaaaaa\u{2026}");
      assert_eq!(clamped("a\nb\nc", 3, room), "a\nb\nc");
      assert_eq!(clamped("a\nb\nc\nd", 3, room), "a\nb\nc\u{2026}");
      assert_eq!(clamped("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", 1, room), "\u{e9}\u{e9}\u{e9}\u{2026}");
      assert_eq!(clamped("", 3, room), "");
   }

   #[test]
   fn a_background_has_one_color_or_two() {
      assert!(matches!(fill("#112233"), Some((_, None))));
      assert!(matches!(fill("#112233 #44556680"), Some((_, Some(_)))));
      assert!(matches!(fill("#112233/85"), Some(([.., alpha], None)) if (alpha - 0.85).abs() < 0.001));
      assert!(matches!(fill("#11223380/50"), Some(([.., alpha], None)) if (alpha - 0.251).abs() < 0.001));
      for wrong in ["#112233/", "#112233/101", "#112233/-1", "/85"] {
         assert!(fill(wrong).is_none(), "{wrong}");
      }
      for wrong in ["", "#1122", "#112233 ", "#112233 #44", "#112233 #445566 #778899"] {
         assert!(fill(wrong).is_none(), "{wrong}");
      }
   }
}
