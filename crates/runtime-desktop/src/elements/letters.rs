//! Text laid out letter by letter, for `letter-spacing`, `text-transform` and
//! `text-shadow`, none of which GPUI has.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   rc::Rc,
};

use phoenix_themes::{
   decode::advance,
   elements::props::{
      Axis,
      Edges,
      Flex,
      Len,
      Placement,
      Prop,
      Shadow,
      Sizes,
   },
};

use super::layout::write;
use crate::{
   gpui::{
      self,
      RawAnyElement,
   },
   mana_theme::color_to_hsla,
   views,
};

/// Text of more letters is left as it is: each is an element.
const MOST: usize = 80;

/// `center` among [`Flex::keywords`].
const CENTER: u8 = 4;

/// The fewest and most copies a blurred shadow is made of.
const COPIES: [f32; 2] = [8.0, 96.0];
/// The most letters all copies of a shadow come to.
const LETTERS: usize = 1500;
/// The turn from one copy to the next that spreads them evenly over a disk.
const TURN: f32 = 2.399_963;

/// How rules set letters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lettering {
   spacing: Option<Len>,
   upper:   Option<bool>,
   shadows: Option<Vec<Shadow>>,
   /// How bold, for text that is set anew for one of the others.
   weight:  Option<f32>,
   /// The font and its size, for text whose own container sets them.
   family:  Option<String>,
   size:    Option<Len>,
}

/// What rules lay out beside a text: a row's first and last.
pub type Beside = [Option<gpui::RawDiv>; 2];

impl Lettering {
   /// Takes what `prop` says of letters.
   pub fn take(&mut self, prop: &Prop) {
      match prop {
         Prop::LetterSpacing(len) => self.spacing = Some(*len),
         Prop::Uppercase(upper) => self.upper = Some(*upper),
         Prop::TextShadow(shadows) => self.shadows = Some(shadows.clone()),
         Prop::FontWeight(weight) => self.weight = Some(*weight),
         Prop::FontFamily(family) => self.family = Some(family.clone()),
         Prop::FontSize(size) => self.size = Some(*size),
         _ => {},
      }
   }

   /// Whether it changes any text.
   pub fn is_plain(&self) -> bool {
      self.spacing.is_none()
         && self.weight.is_none()
         && self.upper != Some(true)
         && self.shadows.as_ref().is_none_or(Vec::is_empty)
   }

   /// Whether no rule set any of it.
   const fn says_nothing(&self) -> bool {
      self.spacing.is_none()
         && self.upper.is_none()
         && self.shadows.is_none()
         && self.weight.is_none()
   }

   /// `text` set this way, `None` when an element cannot be built.
   pub fn set(&self, text: &str) -> Option<RawAnyElement> {
      let text = if self.upper == Some(true) {
         text.to_uppercase()
      } else {
         text.to_owned()
      };
      let shadows = self
         .shadows
         .iter()
         .flatten()
         .filter(|shadow| shadow.color.a > 0);
      let most = LETTERS / text.chars().count().max(1);
      let copies = shadows
         .flat_map(|shadow| copies(shadow, most))
         .collect::<Vec<_>>();
      if copies.is_empty() {
         return self.line(&text);
      }
      let mut stack = gpui::raw_div()?;
      gpui::style_div(&mut stack, |style| {
         write(style, None, None, &[Prop::Position(Placement::Relative)]);
      });
      for (x, y, color) in copies {
         let mut copy = gpui::raw_div()?;
         gpui::style_div(&mut copy, |style| {
            write(style, None, None, &[
               Prop::Position(Placement::Absolute),
               Prop::Edge(Edges::Inset, 0, Len::Dpx(y)),
               Prop::Edge(Edges::Inset, 3, Len::Dpx(x)),
            ]);
            style.hsla(style.at.text_color, color);
         });
         gpui::push_any(&mut copy, &mut self.line(&text)?);
         gpui::push_any(&mut stack, &mut gpui::div_any(copy)?);
      }
      gpui::push_any(&mut stack, &mut self.line(&text)?);
      gpui::div_any(stack)
   }

   /// `text` with its letters spaced, each followed by its space as in CSS.
   fn line(&self, text: &str) -> Option<RawAnyElement> {
      let spacing = self.spacing.filter(|_| text.chars().count() <= MOST);
      if spacing.is_none() && self.weight.is_none() {
         return gpui::str_to_any(text);
      }
      let mut row = gpui::raw_div()?;
      gpui::style_div(&mut row, |style| {
         let weight = self.weight.map(Prop::FontWeight);
         write(style, None, None, weight.as_ref());
         if let Some(spacing) = spacing {
            write(style, None, None, &[
               Prop::FlexBox,
               Prop::FlexShrink(0.0),
               Prop::Gap(spacing),
               Prop::Edge(Edges::Padding, 1, spacing),
            ]);
         }
      });
      if spacing.is_some() {
         let mut letter = [0; 4];
         for char in text.chars() {
            let mut set = gpui::str_to_any(char.encode_utf8(&mut letter))?;
            if let Some(width) = self.width(char) {
               let mut exact = gpui::raw_div()?;
               gpui::style_div(&mut exact, |style| {
                  write(style, None, None, &[
                     Prop::Size(Sizes::Size, Axis::Width, width),
                     Prop::FlexShrink(0.0),
                  ]);
               });
               gpui::push_any(&mut exact, &mut set);
               set = gpui::div_any(exact)?;
            }
            gpui::push_any(&mut row, &mut set);
         }
      } else {
         gpui::push_any(&mut row, &mut gpui::str_to_any(text)?);
      }
      gpui::div_any(row)
   }

   /// How wide `letter` is, when that is known: GPUI rounds the width of each
   /// text up to a whole pixel, which adds up over letters.
   fn width(&self, letter: char) -> Option<Len> {
      let share = advance(self.family.as_ref()?, self.weight.unwrap_or(400.0), letter)?;
      match self.size? {
         Len::Px(size) => Some(Len::Px(size * share)),
         Len::Dpx(size) => Some(Len::Dpx(size * share)),
         _ => None,
      }
   }

   /// These letters, with what `own` says over them.
   fn under(&self, own: Self) -> Self {
      Self {
         spacing: own.spacing.or(self.spacing),
         upper:   own.upper.or(self.upper),
         shadows: own.shadows.or_else(|| self.shadows.clone()),
         weight:  own.weight.or(self.weight),
         family:  own.family.or_else(|| self.family.clone()),
         size:    own.size.or(self.size),
      }
   }
}

thread_local! {
   /// The letters set on the containers being laid out, by the depth of each,
   /// outermost first: what is inside inherits them.
   static SET: RefCell<Vec<(usize, Rc<Lettering>)>> = const { RefCell::new(Vec::new()) };
   /// The `Interactivity` of each text set here, which is not to be set again.
   static MADE: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
   /// What goes beside the first text in the container at this depth, which
   /// had none outside the containers in it.
   static WAITING: Cell<Option<(usize, Beside)>> = const { Cell::new(None) };
}

/// Sets the plain text among the children of the `Div` at `div` as its `own`
/// rules and those of the containers around it say, the first of it with
/// `beside` around it, which waits for the first in the containers it holds if
/// it has none. Its frame is `depth` and its `Interactivity` is at `id`.
/// `component` if it is the one of Discord's own texts, which hold no plain
/// text. Whether `beside` went around all its children, for want of a text to
/// be set with it.
///
/// # Safety
/// `div` is a live `Div` whose children are not laid out yet.
pub unsafe fn inherit(
   depth: usize,
   id: usize,
   own: Lettering,
   beside: Beside,
   component: bool,
   div: *mut u8,
) -> [bool; 2] {
   if depth == 0 {
      let _ = MADE.try_with(|made| made.try_borrow_mut().map(|mut made| made.clear()));
   }
   let waiting = WAITING
      .try_with(Cell::take)
      .ok()
      .flatten()
      .filter(|&(at, _)| at < depth);
   let letters = SET.try_with(|set| {
      let mut set = set.try_borrow_mut().ok()?;
      while set.last().is_some_and(|(at, _)| *at >= depth) {
         set.pop();
      }
      if own.says_nothing() && set.is_empty() {
         return None;
      }
      if MADE
         .try_with(|made| made.borrow().contains(&id))
         .unwrap_or_default()
      {
         set.push((depth, Rc::default()));
         return None;
      }
      if !own.says_nothing() {
         let whole = match set.last() {
            Some((_, around)) => around.under(own),
            None => own,
         };
         set.push((depth, Rc::new(whole)));
      }
      set.last().map(|(_, letters)| Rc::clone(letters))
   });
   let letters = letters.ok().flatten().unwrap_or_default();
   let own = Some(beside).filter(|beside| beside.iter().any(Option::is_some));
   let lent = own.is_none() && waiting.is_some();
   let (from, beside) = own
      .map(|own| (depth, own))
      .or(waiting)
      .map_or((depth, None), |(from, beside)| (from, Some(beside)));
   if letters.is_plain() && beside.is_none() {
      return [false; 2];
   }
   let beside = Cell::new(beside);
   let with = |text: &str| {
      let set = letters.set(text)?;
      match beside.take() {
         Some(beside) => row(beside, set),
         None => Some(set),
      }
   };
   let filled = Cell::new(beside_waits(&beside));
   let made = |holder: &mut gpui::RawDiv| {
      if filled.replace(false) {
         gpui::style_div(holder, |style| write(style, None, None, &FILL));
      }
      made(holder);
   };
   // SAFETY: the caller's `Div`.
   let swapped = unsafe {
      views::swap_text(div, &with, &made) > 0
         || component && views::swap_styled_text(div, &with, &made)
   };
   // SAFETY: the caller's live `Div`, at its own `Interactivity`.
   let style = || unsafe { super::layout::base_style(id as *mut u8) };
   if swapped || !component {
      if let Some(beside) = beside.take() {
         let _ = WAITING.try_with(|waiting| waiting.set(Some((from, beside))));
      } else if lent && let Some(style) = style() {
         write(&style, None, None, &FILL);
      }
      return [false; 2];
   }
   let style = style();
   if let Some(style) = &style {
      let weight = letters.weight.map(Prop::FontWeight);
      write(style, None, None, weight.as_ref());
   }
   let Some(beside) = beside.take() else {
      return [false; 2];
   };
   if let Some(style) = &style {
      write(style, None, None, &[
         Prop::FlexBox,
         Prop::Flex(Flex::AlignItems, CENTER),
      ]);
   }
   let [before, after] = beside.map(|side| side.and_then(gpui::div_any));
   let added = [before.is_some(), after.is_some()];
   // SAFETY: the caller's `Div`, whose children are not read yet.
   unsafe {
      views::fill(
         div,
         before.into_iter().collect(),
         after.into_iter().collect(),
         false,
      );
   }
   added
}

/// Whether there is something to lay out beside a text yet.
fn beside_waits(beside: &Cell<Option<Beside>>) -> bool {
   let waiting = beside.take();
   let waits = waiting.is_some();
   beside.set(waiting);
   waits
}

/// `text` in a row with `beside` around it.
fn row([before, after]: Beside, mut text: RawAnyElement) -> Option<RawAnyElement> {
   let mut row = gpui::raw_div()?;
   gpui::style_div(&mut row, |style| {
      write(style, None, None, &[
         Prop::FlexBox,
         Prop::Flex(Flex::AlignItems, CENTER),
      ]);
   });
   if let Some(mut before) = before.and_then(gpui::div_any) {
      gpui::push_any(&mut row, &mut before);
   }
   gpui::push_any(&mut row, &mut text);
   if let Some(mut after) = after.and_then(gpui::div_any) {
      gpui::push_any(&mut row, &mut after);
   }
   gpui::div_any(row)
}

/// What has a text with something beside it takes the room there is.
const FILL: [Prop; 2] = [
   Prop::FlexGrow(1.0),
   Prop::Size(Sizes::Min, Axis::Width, Len::Dpx(0.0)),
];

/// Notes the `Div` built here to hold a text that is already set.
fn made(holder: &mut gpui::RawDiv) {
   // SAFETY: a live `Div` no one else has yet.
   let id = unsafe { views::interactivity(holder.as_mut_ptr().cast_const().cast()) };
   if let Some(id) = id {
      let _ = MADE.try_with(|made| made.try_borrow_mut().map(|mut made| made.push(id)));
   }
}

/// Where the copies of a text that make `shadow` go, `most` at best, and their
/// color. They lie as close as a blur of the web is dense, whose deviation is
/// half of its length, so that each counts the same.
fn copies(shadow: &Shadow, most: usize) -> Vec<(f32, f32, [f32; 4])> {
   let [hue, saturation, lightness, alpha] = color_to_hsla(shadow.color, None);
   if shadow.blur <= 0.0 {
      return vec![(shadow.x, shadow.y, [hue, saturation, lightness, alpha])];
   }
   let deviation = shadow.blur / 2.0;
   // Next to each other they are at most a letter's stroke apart.
   let count = (deviation * deviation * 3.7).clamp(COPIES[0], COPIES[1]);
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "between the two of COPIES"
   )]
   let count = (count as u16).min(u16::try_from(most).unwrap_or(u16::MAX).max(8));
   let color = [hue, saturation, lightness, alpha / f32::from(count)];
   (0..count)
      .map(|index| {
         let outside = 1.0 - (f32::from(index) + 0.5) / f32::from(count);
         let far = deviation * (-2.0 * outside.ln()).sqrt();
         let (sin, cos) = (TURN * f32::from(index)).sin_cos();
         (
            far.mul_add(cos, shadow.x),
            far.mul_add(sin, shadow.y),
            color,
         )
      })
      .collect()
}

#[cfg(test)]
mod tests {
   use phoenix_themes::Color;

   use super::*;

   #[test]
   fn a_shadow_is_spread_over_its_copies() {
      let shadow = Shadow {
         inset:  false,
         x:      1.0,
         y:      0.0,
         blur:   5.0,
         spread: 0.0,
         color:  Color::rgb(0xFF, 0, 0),
         device: false,
      };
      let made = copies(&shadow, 100);
      let sum = |part: fn(&(f32, f32, [f32; 4])) -> f32| made.iter().map(part).sum::<f32>();
      assert_eq!(made.len(), 23);
      assert_eq!(copies(&shadow, 1).len(), 8);
      assert!((sum(|copy| copy.2[3]) - 1.0).abs() < 1.0e-4);
      assert!((sum(|copy| copy.0) / 23.0 - 1.0).abs() < 0.2);
      let sharp = Shadow {
         blur: 0.0,
         ..shadow
      };
      assert_eq!(copies(&sharp, 100).len(), 1);
   }

   #[test]
   fn the_last_rule_sets_the_letters() {
      let mut lettering = Lettering::default();
      assert!(lettering.is_plain());
      for prop in [
         Prop::LetterSpacing(Len::Px(1.0)),
         Prop::Uppercase(true),
         Prop::LetterSpacing(Len::Px(2.0)),
         Prop::Hidden,
      ] {
         lettering.take(&prop);
      }
      assert_eq!(lettering.spacing, Some(Len::Px(2.0)));
      assert!(lettering.upper == Some(true) && !lettering.is_plain());
   }
}
