//! The calculator that answers sums typed in the palette.

/// The most brackets, signs and powers in one sum.
const DEEPEST: usize = 200;

#[derive(Clone, Copy)]
struct Number {
   value:   f64,
   percent: bool,
}

impl Number {
   const fn plain(value: f64) -> Self {
      Self {
         value,
         percent: false,
      }
   }

   fn real(self) -> f64 {
      if self.percent {
         self.value / 100.0
      } else {
         self.value
      }
   }
}

fn function(name: &str) -> Option<fn(f64) -> f64> {
   Some(match name {
      "sqrt" => f64::sqrt,
      "abs" => f64::abs,
      // Halves go up, as JavaScript rounds them.
      "round" => |x| (x + 0.5).floor(),
      "floor" => f64::floor,
      "ceil" => f64::ceil,
      "sin" => f64::sin,
      "cos" => f64::cos,
      "tan" => f64::tan,
      "log" => f64::log10,
      "ln" => f64::ln,
      _ => return None,
   })
}

struct Parser<'a> {
   input: &'a [u8],
   at:    usize,
}

impl Parser<'_> {
   fn peek(&self) -> Option<u8> {
      self.input.get(self.at).copied()
   }

   fn spaces(&mut self) {
      while self.peek() == Some(b' ') {
         self.at += 1;
      }
   }

   fn take(&mut self, byte: u8) -> bool {
      self.spaces();
      let found = self.peek() == Some(byte);
      self.at += usize::from(found);
      found
   }

   /// Whether what comes after `skip` more bytes starts a number or a bracket.
   fn operand_after(&self, skip: usize) -> bool {
      self
         .input
         .get(self.at + skip..)
         .unwrap_or_default()
         .iter()
         .find(|byte| !byte.is_ascii_whitespace())
         .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'(')
   }

   fn parse(mut self) -> Option<f64> {
      let result = self.sum()?;
      self.spaces();
      (self.at == self.input.len()).then(|| result.real())
   }

   fn sum(&mut self) -> Option<Number> {
      let mut left = self.product()?;
      loop {
         let sign: f64 = if self.take(b'+') {
            1.0
         } else if self.take(b'-') {
            -1.0
         } else {
            return Some(left);
         };
         let right = self.product()?;
         let by = if right.percent {
            left.value * right.real()
         } else {
            right.value
         };
         left = Number::plain(sign.mul_add(by, left.value));
      }
   }

   fn product(&mut self) -> Option<Number> {
      let mut left = self.power()?;
      loop {
         self.spaces();
         let rest = &self.input[self.at..];
         let of = rest
            .get(..2)
            .is_some_and(|word| word.eq_ignore_ascii_case(b"of"))
            && !rest.get(2).is_some_and(u8::is_ascii_alphabetic);
         let (length, act): (_, fn(f64, f64) -> f64) = match rest.first() {
            Some(b'*') => (1, |a, b| a * b),
            Some(b'/') => (1, |a, b| a / b),
            Some(b'%') if self.operand_after(1) => (1, |a, b| a % b),
            _ if of => (2, |a, b| a * b),
            _ => return Some(left),
         };
         self.at += length;
         let right = self.power()?;
         left = Number::plain(act(left.real(), right.real()));
      }
   }

   fn power(&mut self) -> Option<Number> {
      let base = self.signed()?;
      if !self.take(b'^') {
         return Some(base);
      }
      let exponent = self.power()?;
      Some(Number::plain(base.real().powf(exponent.real())))
   }

   fn signed(&mut self) -> Option<Number> {
      if self.take(b'-') {
         let number = self.signed()?;
         return Some(Number {
            value: -number.value,
            ..number
         });
      }
      self.operand()
   }

   fn bracketed(&mut self) -> Option<f64> {
      let inner = self.sum()?;
      self.take(b')').then(|| inner.real())
   }

   fn operand(&mut self) -> Option<Number> {
      if self.take(b'(') {
         let inner = self.bracketed()?;
         return Some(self.percent(inner));
      }
      let rest = &self.input[self.at..];
      let letters = rest
         .iter()
         .take_while(|byte| byte.is_ascii_alphabetic())
         .count();
      if letters > 0 {
         let name = std::str::from_utf8(&rest[..letters])
            .ok()?
            .to_ascii_lowercase();
         self.at += letters;
         let value = match name.as_str() {
            "pi" => std::f64::consts::PI,
            "e" => std::f64::consts::E,
            name => {
               let function = function(name)?;
               if !self.take(b'(') {
                  return None;
               }
               function(self.bracketed()?)
            },
         };
         return Some(self.percent(value));
      }
      if !rest.first()?.is_ascii_digit() {
         return None;
      }
      let whole = rest
         .iter()
         .take_while(|byte| byte.is_ascii_digit() || **byte == b',')
         .count();
      let after = rest[whole..].strip_prefix(b".").map_or(0, |after| {
         after
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
      });
      let length = if after > 0 { whole + 1 + after } else { whole };
      let number = std::str::from_utf8(&rest[..length]).ok()?.replace(',', "");
      self.at += length;
      let value = number.parse().ok()?;
      Some(self.percent(value))
   }

   /// `value`, or that many percent when a `%` that is no remainder follows.
   fn percent(&mut self, value: f64) -> Number {
      self.spaces();
      let percent = self.peek() == Some(b'%') && !self.operand_after(1);
      self.at += usize::from(percent);
      Number { value, percent }
   }
}

fn looks_like_sum(text: &str) -> bool {
   const WORDS: [&str; 11] = [
      "sqrt", "abs", "round", "floor", "ceil", "sin", "cos", "tan", "log", "ln", "of",
   ];
   text.contains(['+', '-', '*', '/', '^', '%'])
      || text
         .split(|letter: char| !letter.is_ascii_alphanumeric())
         .any(|word| WORDS.iter().any(|known| word.eq_ignore_ascii_case(known)))
}

/// `value` as JavaScript writes a number.
fn plain(value: f64) -> String {
   let size = value.abs();
   if size != 0.0 && !(1.0e-6..1.0e21).contains(&size) {
      let text = format!("{value:e}");
      return match text.split_once('e') {
         Some((number, power)) if !power.starts_with('-') => format!("{number}e+{power}"),
         _ => text,
      };
   }
   if value == 0.0 {
      return "0".to_owned();
   }
   value.to_string()
}

/// `value` with thousands apart and at most eight decimals.
fn formatted(value: f64) -> String {
   let text = format!("{:.8}", value.abs());
   let (whole, decimals) = text.split_once('.').unwrap_or((&text, ""));
   let mut out = String::new();
   if value.is_sign_negative() {
      out.push('-');
   }
   for (index, digit) in whole.chars().enumerate() {
      if index > 0 && (whole.len() - index).is_multiple_of(3) {
         out.push(',');
      }
      out.push(digit);
   }
   let decimals = decimals.trim_end_matches('0');
   if !decimals.is_empty() {
      out.push('.');
      out.push_str(decimals);
   }
   out
}

pub struct Answer {
   pub formatted: String,
   pub plain:     String,
}

/// The answer to `text`, none when it is no sum.
pub fn answer(text: &str) -> Option<Answer> {
   let text = text.trim();
   let allowed = |letter: char| {
      letter.is_ascii_alphanumeric() || letter.is_whitespace() || "+-*/^%().,".contains(letter)
   };
   if !text.contains(|letter: char| letter.is_ascii_digit())
      || !text.chars().all(allowed)
      || !looks_like_sum(text)
   {
      return None;
   }
   // Each of these can go one level deeper, and the stack only holds so many.
   if text.matches(['(', '-', '^']).count() > DEEPEST {
      return None;
   }
   let value = Parser {
      input: text.as_bytes(),
      at:    0,
   }
   .parse()
   .filter(|value| value.is_finite())?;
   // Twelve digits, which hides what binary fractions leave behind.
   let value: f64 = format!("{value:.11e}").parse().ok()?;
   Some(Answer {
      formatted: formatted(value),
      plain:     plain(value),
   })
}
