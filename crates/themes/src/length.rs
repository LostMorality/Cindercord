//! CSS lengths and the math functions around them, kept whole so that they
//! follow the window: `calc((100vw - 1920 * max(…)) / 2 + 12px)`.

/// The window a length is measured in, in real pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
   pub width:  f32,
   pub height: f32,
   /// Real pixels to a CSS `px`.
   pub scale:  f32,
}

/// What a value measures. Only alike ones add up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
   Number,
   Length,
   /// In seconds.
   Time,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
   One,
   Px,
   Vw,
   Vh,
   /// Of the window's side along the property's axis.
   Percent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
   Add,
   Sub,
   Mul,
   Div,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
   Value(f32, Unit),
   Two(Op, Box<Self>, Box<Self>),
   Min(Vec<Self>),
   Max(Vec<Self>),
}

impl Node {
   fn at(&self, window: Window, whole: f32) -> f32 {
      match self {
         Self::Value(value, unit) => {
            value
               * match unit {
                  Unit::One => 1.0,
                  Unit::Px => window.scale,
                  Unit::Vw => window.width / 100.0,
                  Unit::Vh => window.height / 100.0,
                  Unit::Percent => whole / 100.0,
               }
         },
         Self::Two(op, a, b) => {
            let (a, b) = (a.at(window, whole), b.at(window, whole));
            match op {
               Op::Add => a + b,
               Op::Sub => a - b,
               Op::Mul => a * b,
               Op::Div => a / b,
            }
         },
         Self::Min(all) => {
            all.iter()
               .map(|one| one.at(window, whole))
               .fold(f32::INFINITY, f32::min)
         },
         Self::Max(all) => {
            all.iter()
               .map(|one| one.at(window, whole))
               .fold(f32::NEG_INFINITY, f32::max)
         },
      }
   }
}

/// A length as the theme wrote it.
#[derive(Clone, Debug, PartialEq)]
pub struct Length(Node);

impl Length {
   pub(crate) const ZERO: Self = Self(Node::Value(0.0, Unit::Px));
   pub(crate) const WHOLE: Self = Self(Node::Value(100.0, Unit::Percent));

   /// A length or percentage with its `var()`s put in.
   pub(crate) fn parse(text: &str) -> Option<Self> {
      match parse(text)? {
         (node, Kind::Length) => Some(Self(node)),
         (Node::Value(0.0, _), Kind::Number) => Some(Self::ZERO),
         _ => None,
      }
   }

   /// What the window leaves between `before` and `after`.
   pub(crate) fn between(before: Self, after: Self) -> Self {
      let less = |a, b| Node::Two(Op::Sub, Box::new(a), Box::new(b));
      Self(less(less(Self::WHOLE.0, before.0), after.0))
   }

   /// Real pixels in `window`, a percentage being of `whole`.
   #[must_use]
   pub fn at(&self, window: Window, whole: f32) -> f32 {
      let px = self.0.at(window, whole);
      if px.is_finite() { px } else { 0.0 }
   }
}

/// What a plain number or time comes to, no window having a say.
fn plain(text: &str, wanted: Kind) -> Option<f32> {
   let (node, kind) = parse(text)?;
   let window = Window {
      width:  0.0,
      height: 0.0,
      scale:  1.0,
   };
   let value = node.at(window, 0.0);
   (kind == wanted && value.is_finite()).then_some(value)
}

/// A number, or what a `calc()` of numbers comes to.
pub(crate) fn number(text: &str) -> Option<f32> {
   plain(text, Kind::Number)
}

/// A time in seconds.
pub(crate) fn seconds(text: &str) -> Option<f32> {
   plain(text, Kind::Time)
}

fn parse(text: &str) -> Option<(Node, Kind)> {
   let mut parser = Parser {
      rest:  text.trim(),
      depth: 0,
      steps: 0,
   };
   let read = parser.factor()?;
   parser.rest.trim().is_empty().then_some(read)
}

struct Parser<'a> {
   rest:  &'a str,
   depth: usize,
   steps: usize,
}

impl Parser<'_> {
   /// How deep parentheses may nest.
   const DEEPEST: usize = 32;
   /// How many operators one value may hold, as each nests the ones before.
   const MOST: usize = 256;

   fn step(&mut self) -> Option<()> {
      self.steps += 1;
      (self.steps <= Self::MOST).then_some(())
   }

   fn take(&mut self, wanted: char) -> bool {
      let Some(rest) = self.rest.trim_start().strip_prefix(wanted) else {
         return false;
      };
      self.rest = rest;
      true
   }

   fn sum(&mut self) -> Option<(Node, Kind)> {
      let mut left = self.product()?;
      loop {
         let op = if self.take('+') {
            Op::Add
         } else if self.take('-') {
            Op::Sub
         } else {
            return Some(left);
         };
         self.step()?;
         let right = self.product()?;
         if left.1 != right.1 {
            return None;
         }
         left = (Node::Two(op, Box::new(left.0), Box::new(right.0)), left.1);
      }
   }

   fn product(&mut self) -> Option<(Node, Kind)> {
      let mut left = self.factor()?;
      loop {
         let op = if self.take('*') {
            Op::Mul
         } else if self.take('/') {
            Op::Div
         } else {
            return Some(left);
         };
         self.step()?;
         let right = self.factor()?;
         let ((_, kind, Kind::Number) | (Op::Mul, Kind::Number, kind)) = (op, left.1, right.1)
         else {
            return None;
         };
         left = (Node::Two(op, Box::new(left.0), Box::new(right.0)), kind);
      }
   }

   fn factor(&mut self) -> Option<(Node, Kind)> {
      self.rest = self.rest.trim_start();
      let word = self
         .rest
         .find(|c: char| !c.is_ascii_alphabetic() && c != '-')
         .unwrap_or(self.rest.len());
      let name = self.rest[..word].to_ascii_lowercase();
      if !self.rest[word..].starts_with('(') {
         return self.value();
      }
      self.rest = &self.rest[word + 1..];
      self.depth += 1;
      if self.depth > Self::DEEPEST {
         return None;
      }
      let first = self.sum()?;
      let kind = first.1;
      let mut all = vec![first.0];
      while self.take(',') {
         let (node, other) = self.sum()?;
         if other != kind {
            return None;
         }
         all.push(node);
      }
      if !self.take(')') {
         return None;
      }
      self.depth -= 1;
      let node = match (name.as_str(), all.len()) {
         ("" | "calc", 1) => all.pop()?,
         ("min", _) => Node::Min(all),
         ("max", _) => Node::Max(all),
         ("clamp", 3) => {
            let most = all.pop()?;
            let value = all.pop()?;
            Node::Max(vec![all.pop()?, Node::Min(vec![value, most])])
         },
         _ => return None,
      };
      Some((node, kind))
   }

   fn value(&mut self) -> Option<(Node, Kind)> {
      let signed = self.rest.strip_prefix(['+', '-']).unwrap_or(self.rest);
      let digits = signed
         .find(|c: char| !c.is_ascii_digit() && c != '.')
         .unwrap_or(signed.len());
      let end = self.rest.len() - signed.len() + digits;
      let value: f32 = self.rest[..end].parse().ok()?;
      let rest = &self.rest[end..];
      let unit = rest
         .find(|c: char| !c.is_ascii_alphabetic() && c != '%')
         .unwrap_or(rest.len());
      self.rest = &rest[unit..];
      let (value, unit, kind) = match rest[..unit].to_ascii_lowercase().as_str() {
         "" => (value, Unit::One, Kind::Number),
         "px" => (value, Unit::Px, Kind::Length),
         "vw" => (value, Unit::Vw, Kind::Length),
         "vh" => (value, Unit::Vh, Kind::Length),
         "%" => (value, Unit::Percent, Kind::Length),
         "rem" | "em" => (value * 16.0, Unit::Px, Kind::Length),
         "s" => (value, Unit::One, Kind::Time),
         "ms" => (value / 1000.0, Unit::One, Kind::Time),
         _ => return None,
      };
      Some((Node::Value(value, unit), kind))
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_sum_only_grows_so_long() {
      let sum = |terms: usize| format!("calc({})", vec!["1"; terms].join(" + "));
      assert_eq!(number(&sum(200)), Some(200.0));
      assert_eq!(number(&sum(100_000)), None);
   }

   const WINDOW: Window = Window {
      width:  1920.0,
      height: 1040.0,
      scale:  1.5,
   };

   fn at(text: &str) -> Option<f32> {
      Length::parse(text).map(|length| length.at(WINDOW, 1040.0))
   }

   fn near(text: &str, wanted: f32) {
      let read = at(text);
      assert!(
         read.is_some_and(|px| (px - wanted).abs() < 0.01),
         "{text}: {read:?}"
      );
   }

   #[test]
   fn lengths_follow_the_window() {
      let scale = "max(100vw / 1920, 100vh / 1080)";
      assert_eq!(at("12px"), Some(18.0));
      assert_eq!(at("0"), Some(0.0));
      assert_eq!(at("-50%"), Some(-520.0));
      near(&format!("calc(1920 * {scale})"), 1920.0);
      near(
         &format!("calc((100vh - 1080 * {scale}) / 2 + 10 * {scale})"),
         -10.0,
      );
      assert_eq!(at("clamp(10px, 50vw, 100px)"), Some(150.0));
      assert_eq!(at("calc(1px / 0)"), Some(0.0));
      let between = Length::between(Length::ZERO, Length::WHOLE);
      assert!(between.at(WINDOW, 7.0).abs() < f32::EPSILON);
   }

   #[test]
   fn what_does_not_add_up_is_no_length() {
      for text in [
         "",
         "5",
         "auto",
         "1px + 1px",
         "calc(1px + 1)",
         "calc(1px * 1px)",
         "calc(2 / 1px)",
         "calc(1px",
         "2s",
      ] {
         assert_eq!(at(text), None, "{text}");
      }
      assert_eq!(
         at(&format!("{}1px{}", "(".repeat(40), ")".repeat(40))),
         None
      );
      assert_eq!(number("calc(1 * 0.45)"), Some(0.45));
      assert_eq!(number("1px"), None);
      assert_eq!(seconds("calc(4s * 1)"), Some(4.0));
      assert_eq!(seconds("250ms"), Some(0.25));
   }
}
