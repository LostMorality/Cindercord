//! A container's style read back as the CSS that would set it, for the debug
//! shell's element recording.

use std::collections::BTreeMap;

use phoenix_themes::{
   Color,
   color::Hsla,
   elements::{
      props::Flex,
      selector::WHOLE_HEIGHT,
   },
};

use crate::gpui::{
   self,
   Style,
};

/// CSS properties and their values, only those the container has set.
pub(super) type Look = BTreeMap<&'static str, String>;

const DISPLAY: &[&str] = &["block", "flex", "grid", "none"];
const POSITION: &[&str] = &["relative", "absolute"];
const OVERFLOW: &[&str] = &["visible", "clip", "hidden", "scroll"];

/// What `style` sets.
pub(super) fn read(style: &Style) -> Look {
   let at = style.at;
   let mut look = Look::new();
   let mut put = |name, value: Option<String>| {
      if let Some(value) = value {
         look.insert(name, value);
      }
   };
   put("background", style.solid().map(css_color));
   put("color", hsla(style, at.text_color).map(css_color));
   put("border-color", hsla(style, at.border_color).map(css_color));
   put("opacity", float(style, at.opacity));
   put("font-size", absolute(style, at.font_size));
   put("font-weight", at.font_weight.and_then(|field| float(style, field)));
   put("line-height", definite(style, at.line_height));
   put("border-width", sides(&at.border_widths.map(|field| absolute(style, field))));
   put("border-radius", sides(&at.corner_radii.map(|field| absolute(style, field))));
   put("padding", sides(&at.padding.map(|field| definite(style, field))));
   put("margin", sides(&at.margin.map(|field| length(style, field))));
   put("inset", sides(&at.inset.map(|field| length(style, field))));
   let [column, row] = at.gap;
   put("column-gap", definite(style, column));
   put("row-gap", definite(style, row));
   for ([wide, high], [width, height]) in [
      (["width", "height"], at.size),
      (["min-width", "min-height"], at.min_size),
      (["max-width", "max-height"], at.max_size),
   ] {
      put(wide, length(style, width));
      put(high, length(style, height));
   }
   put("display", keyword(style, at.display, DISPLAY));
   put("position", keyword(style, at.position, POSITION));
   put("overflow-x", keyword(style, at.overflow_x, OVERFLOW));
   put("overflow-y", keyword(style, at.overflow_y, OVERFLOW));
   for (name, flex, field) in [
      ("flex-direction", Flex::Direction, at.flex_direction),
      ("flex-wrap", Flex::Wrap, at.flex_wrap),
      ("align-items", Flex::AlignItems, at.align_items),
      ("align-self", Flex::AlignSelf, at.align_self),
      ("justify-content", Flex::JustifyContent, at.justify_content),
   ] {
      put(name, keyword(style, field, flex.keywords()));
   }
   put("flex-grow", at.flex_grow.and_then(|field| float(style, field)));
   put("flex-shrink", float(style, at.flex_shrink));
   look
}

fn css_color([h, s, l, a]: [f32; 4]) -> String {
   Color::from_hsla(Hsla { h, s, l, a }).to_hex()
}

/// An `Option<Hsla>`: a `u32` tag, then four `f32`s.
fn hsla(style: &Style, field: usize) -> Option<[f32; 4]> {
   (style.read::<u32>(field)? == 1).then(|| style.read(field + 4))?
}

/// An `Option<f32>`.
fn float(style: &Style, field: usize) -> Option<String> {
   let value = (style.read::<u32>(field)? == 1).then(|| style.read::<f32>(field + 4))??;
   value.is_finite().then(|| value.to_string())
}

/// The word of `words` an `Option` of a one-byte enum holds: its `None` is
/// past them.
fn keyword(style: &Style, field: usize, words: &[&str]) -> Option<String> {
   let word = words.get(usize::from(style.read::<u8>(field)?))?;
   Some((*word).to_owned())
}

/// Its height, if that is a whole number of pixels or its parent's
/// ([`WHOLE_HEIGHT`]).
pub fn whole_height(style: &Style) -> Option<u32> {
   let height = parts(style, style.at.size[1])?;
   match height {
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a whole number from 0 to 4096"
      )]
      (0, px) if px.fract() == 0.0 && (0.0..=4096.0).contains(&px) => Some(px as u32),
      (2, 1.0) => Some(WHOLE_HEIGHT),
      _ => None,
   }
}

/// The tag of an encoded length, and its number.
fn parts(style: &Style, field: usize) -> Option<(u32, f32)> {
   let [tag, number] = style.read::<[u32; 2]>(field)?;
   let number = f32::from_bits(number);
   number.is_finite().then_some((tag, number))
}

/// A border, corner or font size, in the units theme rules take: `px`
/// follows Discord's zoom and `dpx` does not.
fn absolute(style: &Style, field: usize) -> Option<String> {
   match parts(style, field)? {
      (0, px) => Some(format!("{px}dpx")),
      (1, rems) => Some(format!("{}px", rems * 16.0)),
      _ => None,
   }
}

/// A gap, padding or line height, which can be a share of the parent.
fn definite(style: &Style, field: usize) -> Option<String> {
   match parts(style, field)? {
      (2, share) => Some(format!("{}%", share * 100.0)),
      _ => absolute(style, field),
   }
}

/// A size, margin or inset, which can be `auto`.
fn length(style: &Style, field: usize) -> Option<String> {
   if style.read::<u32>(field)? == gpui::LENGTH_AUTO_TAG {
      return Some("auto".to_owned());
   }
   definite(style, field)
}

/// Four edges or corners as a CSS shorthand, `-` for one left unset: none
/// when all are.
fn sides(values: &[Option<String>; 4]) -> Option<String> {
   if values.iter().all(Option::is_none) {
      return None;
   }
   let [first, second, third, fourth] =
      values.each_ref().map(|value| value.as_deref().unwrap_or("-"));
   Some(if first == second && second == third && third == fourth {
      first.to_owned()
   } else if first == third && second == fourth {
      format!("{first} {second}")
   } else {
      format!("{first} {second} {third} {fourth}")
   })
}
