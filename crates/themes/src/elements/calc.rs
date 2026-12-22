//! `calc()` over lengths of one unit: a theme's arithmetic comes down to
//! one length here, or is refused, as the layout engine takes no sums.

use crate::elements::props::Len;

/// A number, with the unit it is in.
#[derive(Clone, Copy, PartialEq)]
struct Value {
   number: f32,
   unit:   Unit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
   None,
   Px,
   Dpx,
   Percent,
}

/// How deep parentheses are read: a theme is untrusted input.
const DEEPEST: usize = 16;

/// The length `text` works out to, if it is a `calc()`.
pub(super) fn read(text: &str) -> Option<Result<Len, String>> {
   let inside = open(text)?;
   let mut reader = Reader { rest: inside, depth: 0 };
   let value = reader.sum().filter(|_| reader.rest.trim() == ")");
   let len = value.filter(|value| value.number.is_finite()).and_then(|Value { number, unit }| {
      match unit {
         Unit::Px => Some(Len::Px(Len::near(number))),
         Unit::Dpx => Some(Len::Dpx(Len::near(number))),
         Unit::Percent => Some(Len::Fraction((number / 100.0).clamp(-100.0, 100.0))),
         Unit::None => None,
      }
   });
   Some(len.ok_or_else(|| format!("{text:?} does not come down to one length: calc() takes one unit")))
}

/// What follows `calc(`.
fn open(text: &str) -> Option<&str> {
   let (word, rest) = text.split_at_checked(5)?;
   word.eq_ignore_ascii_case("calc(").then_some(rest)
}

/// Where the digits of `text` from `from` on end, points included if `points`.
fn digits(text: &str, from: usize, points: bool) -> usize {
   text[from..]
      .find(|c: char| !c.is_ascii_digit() && (!points || c != '.'))
      .map_or(text.len(), |at| at + from)
}

struct Reader<'a> {
   rest:  &'a str,
   depth: usize,
}

impl Reader<'_> {
   fn sum(&mut self) -> Option<Value> {
      let mut left = self.product()?;
      loop {
         // CSS wants space on both sides, which tells `1px - 2px` from `1px -2px`.
         let after = self.rest.trim_start();
         let sign = match after.as_bytes() {
            [b'+', space, ..] if space.is_ascii_whitespace() => 1.0,
            [b'-', space, ..] if space.is_ascii_whitespace() => -1.0,
            _ => return Some(left),
         };
         if after.len() == self.rest.len() {
            return None;
         }
         self.rest = &after[1..];
         let right = self.product()?;
         if left.unit != right.unit {
            return None;
         }
         left.number = f32::mul_add(sign, right.number, left.number);
      }
   }

   fn product(&mut self) -> Option<Value> {
      let mut left = self.value()?;
      loop {
         let after = self.rest.trim_start();
         let times = match after.as_bytes().first() {
            Some(b'*') => true,
            Some(b'/') => false,
            _ => return Some(left),
         };
         self.rest = &after[1..];
         let right = self.value()?;
         left = match (times, left.unit, right.unit) {
            (true, Unit::None, unit) | (true, unit, Unit::None) => {
               Value { number: left.number * right.number, unit }
            },
            (false, unit, Unit::None) if right.number != 0.0 => {
               Value { number: left.number / right.number, unit }
            },
            _ => return None,
         };
      }
   }

   fn value(&mut self) -> Option<Value> {
      self.rest = self.rest.trim_start();
      if let Some(inside) = self.rest.strip_prefix('(').or_else(|| open(self.rest)) {
         self.depth += 1;
         if self.depth > DEEPEST {
            return None;
         }
         self.rest = inside;
         let value = self.sum()?;
         self.rest = self.rest.trim_start().strip_prefix(')')?;
         self.depth -= 1;
         return Some(value);
      }
      let signed = usize::from(self.rest.starts_with(['+', '-']));
      let mut digits = digits(self.rest, signed, true);
      if let [b'e' | b'E', power @ ..] = &self.rest.as_bytes()[digits..] {
         let from = digits + 1 + usize::from(matches!(power, [b'+' | b'-', ..]));
         let to = self::digits(self.rest, from, false);
         if to > from {
            digits = to;
         }
      }
      let number = self.rest[..digits].parse().ok()?;
      let rest = &self.rest[digits..];
      let ends = rest.find(|c: char| !c.is_ascii_alphabetic() && c != '%').unwrap_or(rest.len());
      let unit = match &rest[..ends] {
         "" => Unit::None,
         "%" => Unit::Percent,
         unit if unit.eq_ignore_ascii_case("px") => Unit::Px,
         unit if unit.eq_ignore_ascii_case("dpx") => Unit::Dpx,
         _ => return None,
      };
      self.rest = &rest[ends..];
      Some(Value { number, unit })
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_sum_of_one_unit_is_a_length_and_the_rest_is_refused() {
      for (text, want) in [
         ("calc(12px + 4px)", Len::Px(16.0)),
         ("calc(12px - 4px * 2)", Len::Px(4.0)),
         ("calc((12px - 4px) * 2)", Len::Px(16.0)),
         ("calc(2 * calc(8px / 4))", Len::Px(4.0)),
         ("CALC(100%)", Len::Fraction(1.0)),
         ("calc(100% / 4)", Len::Fraction(0.25)),
         ("calc(-1 * 8px)", Len::Px(-8.0)),
         ("calc(1dpx * 2)", Len::Dpx(2.0)),
         ("calc(12px\t+\n4px)", Len::Px(16.0)),
         ("calc(12px\n-\t4px)", Len::Px(8.0)),
         ("calc(1e2px + 2.5E+1px)", Len::Px(125.0)),
         ("calc(50e-1px)", Len::Px(5.0)),
         ("calc(4PX * 2)", Len::Px(8.0)),
      ] {
         assert_eq!(read(text), Some(Ok(want)), "{text}");
      }
      let deep = format!("calc({}1px{})", "(".repeat(5000), ")".repeat(5000));
      for text in [
         "calc(100% - 4px)",
         "calc(4)",
         "calc(4px / 0)",
         "calc(4px * 4px)",
         "calc(4px -4px)",
         "calc(4px- 4px)",
         "calc(4em)",
         "calc(4e)",
         "calc(4e+px)",
         "calc(1e99px)",
         "calc()",
         "calc(4px",
         "calc(4px) 1",
         &deep,
      ] {
         assert!(matches!(read(text), Some(Err(_))), "{text:.40}");
      }
      assert_eq!(read("12px"), None);
      assert_eq!(read("é12p"), None);
   }
}
