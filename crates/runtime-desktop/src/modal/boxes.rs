//! The page nodes a plugin styles itself: a box laid out and colored as CSS
//! would, and text of any size and weight.

use phoenix_runtime::{
   BoxHover,
   BoxStyle,
   Justify,
   LabelStyle,
   PageNode,
};

use super::{
   FLEX_NOWRAP,
   FLEX_WRAP,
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
      _ => return None,
   })
}

/// The theme's color for the variable `name`, or the color a `#rrggbb` or
/// `#rrggbbaa` is.
pub(super) fn variable(name: &str) -> Option<[f32; 4]> {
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
fn fill(name: &str) -> Option<([f32; 4], Option<[f32; 4]>)> {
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
   let color = label
      .color
      .as_deref()
      .and_then(variable)
      .unwrap_or_else(|| over_dialog(1.0));
   let size = f32::from(u16::try_from(label.size).unwrap_or(u16::MAX));
   let weight = f32::from(u16::try_from(label.weight).unwrap_or(u16::MAX));
   let draw = if label.chat {
      gpui::chat_text_line
   } else {
      gpui::text_line
   };
   let mut line = draw(&label.text, color, size, Some(weight))?;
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
   });
   Some(line)
}

impl Tree<'_> {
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
   use super::fill;

   #[test]
   fn a_background_has_one_color_or_two() {
      assert!(matches!(fill("#112233"), Some((_, None))));
      assert!(matches!(fill("#112233 #44556680"), Some((_, Some(_)))));
      for wrong in ["", "#1122", "#112233 ", "#112233 #44", "#112233 #445566 #778899"] {
         assert!(fill(wrong).is_none(), "{wrong}");
      }
   }
}
