//! CSS colour functions past plain `rgb()`/`hsl()`: `calc()` channels,
//! relative colours (`hsl(from var(--x) h calc(1.2 * s) l / alpha)`),
//! `color-mix()` and `oklab()`/`oklch()`/`hwb()`.
//!
//! `AntiPops` and `ClearVision` build every status and shading colour with
//! `hsl(from ...)`, and system24 builds its mention fills with
//! `color-mix(in hsl, ...)`. Results are clamped to sRGB.

use crate::color::{
   Color,
   Hsla,
   clamp01,
   parse_css_color,
   parse_number,
   rgb_to_hsla,
};

/// How deep nested functions and colours may go.
const MAX_NEST: usize = 12;

/// A number and whether it was written as a percentage.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Val {
   v:   f32,
   pct: bool,
}

impl Val {
   const fn num(v: f32) -> Self {
      Self { v, pct: false }
   }
}

/// Floating sRGB, each channel `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgbf {
   r: f32,
   g: f32,
   b: f32,
   a: f32,
}

impl Rgbf {
   fn from_color(c: Color) -> Self {
      Self {
         r: f32::from(c.r) / 255.0,
         g: f32::from(c.g) / 255.0,
         b: f32::from(c.b) / 255.0,
         a: f32::from(c.a) / 255.0,
      }
   }

   fn to_color(self) -> Option<Color> {
      let ok = [self.r, self.g, self.b, self.a]
         .iter()
         .all(|v| v.is_finite());
      ok.then(|| {
         let ch = |v: f32| -> u8 {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
               (clamp01(v) * 255.0).round() as u8
            }
         };
         Color::rgba(ch(self.r), ch(self.g), ch(self.b), ch(self.a))
      })
   }
}

fn to_linear(c: f32) -> f32 {
   if c.abs() <= 0.04045 {
      c / 12.92
   } else {
      ((c.abs() + 0.055) / 1.055).powf(2.4).copysign(c)
   }
}

fn from_linear(c: f32) -> f32 {
   if c.abs() <= 0.003_130_8 {
      c * 12.92
   } else {
      1.055f32.mul_add(c.abs().powf(1.0 / 2.4), -0.055).copysign(c)
   }
}

/// Linear sRGB to Oklab.
#[expect(clippy::many_single_char_names, reason = "the colour-space formula's own component names")]
fn lin_to_oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
   let l = 0.051_457_565f32.mul_add(b, 0.412_221_47f32.mul_add(r, 0.536_332_55 * g));
   let m = 0.107_406_58f32.mul_add(b, 0.211_903_5f32.mul_add(r, 0.680_699_5 * g));
   let s = 0.629_978_7f32.mul_add(b, 0.088_302_46f32.mul_add(r, 0.281_718_85 * g));
   let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
   [
      0.210_454_26f32.mul_add(l, 0.793_617_8f32.mul_add(m, -0.004_072_047 * s)),
      1.977_998_5f32.mul_add(l, (-2.428_592_2f32).mul_add(m, 0.450_593_7 * s)),
      0.025_904_037f32.mul_add(l, 0.782_771_77f32.mul_add(m, -0.808_675_77 * s)),
   ]
}

/// Oklab to linear sRGB.
fn oklab_to_lin([l, a, b]: [f32; 3]) -> [f32; 3] {
   let l_ = 0.396_337_78f32.mul_add(a, 0.215_803_76f32.mul_add(b, l));
   let m_ = (-0.105_561_346f32).mul_add(a, (-0.063_854_17f32).mul_add(b, l));
   let s_ = (-0.089_484_18f32).mul_add(a, (-1.291_485_5f32).mul_add(b, l));
   let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
   [
      4.076_741_7f32.mul_add(l3, (-3.307_711_6f32).mul_add(m3, 0.230_969_94 * s3)),
      (-1.268_438f32).mul_add(l3, 2.609_757_4f32.mul_add(m3, -0.341_319_38 * s3)),
      (-0.004_196_086_3f32).mul_add(l3, (-0.703_418_6f32).mul_add(m3, 1.707_614_7 * s3)),
   ]
}

fn rgb_to_oklab(c: Rgbf) -> [f32; 3] {
   lin_to_oklab([to_linear(c.r), to_linear(c.g), to_linear(c.b)])
}

fn oklab_to_rgb(lab: [f32; 3], a: f32) -> Rgbf {
   let [r, g, b] = oklab_to_lin(lab);
   Rgbf {
      r: from_linear(r),
      g: from_linear(g),
      b: from_linear(b),
      a,
   }
}

#[expect(clippy::many_single_char_names, reason = "the colour-space formula's own component names")]
fn lab_to_lch([l, a, b]: [f32; 3]) -> [f32; 3] {
   let c = a.hypot(b);
   let h = b.atan2(a).to_degrees().rem_euclid(360.0);
   [l, c, h]
}

fn lch_to_lab([l, c, h]: [f32; 3]) -> [f32; 3] {
   let (sin, cos) = h.to_radians().sin_cos();
   [l, c * cos, c * sin]
}

/// `[h deg, s 0..100, l 0..100]`.
fn rgb_to_hsl(c: Rgbf) -> [f32; 3] {
   let Hsla { h, s, l, .. } = rgb_to_hsla(c.r, c.g, c.b, c.a);
   [h * 360.0, s * 100.0, l * 100.0]
}

fn hsl_to_rgb([h, s, l]: [f32; 3], a: f32) -> Rgbf {
   let color = Color::from_hsla(Hsla {
      h: (h / 360.0).rem_euclid(1.0),
      s: clamp01(s / 100.0),
      l: clamp01(l / 100.0),
      a: clamp01(a),
   });
   Rgbf::from_color(color)
}

/// `[h deg, w 0..100, b 0..100]`.
fn rgb_to_hwb(c: Rgbf) -> [f32; 3] {
   let [h, ..] = rgb_to_hsl(c);
   let white = c.r.min(c.g).min(c.b);
   let black = 1.0 - c.r.max(c.g).max(c.b);
   [h, white * 100.0, black * 100.0]
}

fn hwb_to_rgb([h, w, b]: [f32; 3], a: f32) -> Rgbf {
   let (mut w, mut b) = (clamp01(w / 100.0), clamp01(b / 100.0));
   if w + b >= 1.0 {
      let gray = w / (w + b);
      return Rgbf {
         r: gray,
         g: gray,
         b: gray,
         a,
      };
   }
   let pure = hsl_to_rgb([h, 100.0, 50.0], 1.0);
   let scale = 1.0 - w - b;
   w = w.max(0.0);
   b = b.max(0.0);
   let _ = b;
   Rgbf {
      r: pure.r.mul_add(scale, w),
      g: pure.g.mul_add(scale, w),
      b: pure.b.mul_add(scale, w),
      a,
   }
}

/// Splits `s` on top-level whitespace and commas; a top-level `/` becomes
/// its own `"/"` part and a top-level `,` its own `","` part.
fn split_args(s: &str) -> Vec<&str> {
   let bytes = s.as_bytes();
   let mut out = Vec::new();
   let mut depth = 0usize;
   let mut start = 0;
   for (i, &b) in bytes.iter().enumerate() {
      match b {
         b'(' => depth += 1,
         b')' => depth = depth.saturating_sub(1),
         _ if depth == 0 && (b.is_ascii_whitespace() || matches!(b, b',' | b'/')) => {
            if start < i {
               out.push(&s[start..i]);
            }
            if b == b'/' {
               out.push("/");
            } else if b == b',' {
               out.push(",");
            }
            start = i + 1;
         },
         _ => {},
      }
   }
   if start < s.len() {
      out.push(&s[start..]);
   }
   out
}

/// `name(inner)` split into the lowercase name and what is inside, when `s`
/// is exactly one call.
fn call(s: &str) -> Option<(&str, &str)> {
   let s = s.trim();
   let open = s.find('(')?;
   let inner = s.strip_suffix(')')?.get(open + 1..)?;
   let mut depth = 0i32;
   for b in inner.bytes() {
      match b {
         b'(' => depth += 1,
         b')' => {
            depth -= 1;
            if depth < 0 {
               return None;
            }
         },
         _ => {},
      }
   }
   (depth == 0).then(|| (s[..open].trim(), inner))
}

/// A tiny `calc()` evaluator over numbers, percentages, angles and the
/// channel keywords of a relative colour.
struct Expr<'a> {
   s:   &'a [u8],
   src: &'a str,
   i:   usize,
   env: &'a [(&'a str, f32)],
   nest: usize,
}

impl Expr<'_> {
   const fn skip_ws(&mut self) {
      while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
         self.i += 1;
      }
   }

   fn expr(&mut self) -> Option<Val> {
      let mut left = self.term()?;
      loop {
         self.skip_ws();
         match self.s.get(self.i) {
            Some(b'+') => {
               self.i += 1;
               let right = self.term()?;
               left = Val {
                  v:   left.v + right.v,
                  pct: left.pct || right.pct,
               };
            },
            Some(b'-') => {
               self.i += 1;
               let right = self.term()?;
               left = Val {
                  v:   left.v - right.v,
                  pct: left.pct || right.pct,
               };
            },
            _ => return Some(left),
         }
      }
   }

   fn term(&mut self) -> Option<Val> {
      let mut left = self.factor()?;
      loop {
         self.skip_ws();
         match self.s.get(self.i) {
            Some(b'*') => {
               self.i += 1;
               let right = self.factor()?;
               left = Val {
                  v:   left.v * right.v,
                  pct: left.pct || right.pct,
               };
            },
            Some(b'/') => {
               self.i += 1;
               let right = self.factor()?;
               if right.v == 0.0 {
                  return None;
               }
               left = Val {
                  v:   left.v / right.v,
                  pct: left.pct && !right.pct,
               };
            },
            _ => return Some(left),
         }
      }
   }

   fn args(&mut self) -> Option<Vec<Val>> {
      let mut out = Vec::new();
      loop {
         out.push(self.expr()?);
         self.skip_ws();
         match self.s.get(self.i) {
            Some(b',') => self.i += 1,
            Some(b')') => {
               self.i += 1;
               return Some(out);
            },
            _ => return None,
         }
      }
   }

   fn factor(&mut self) -> Option<Val> {
      self.skip_ws();
      let b = *self.s.get(self.i)?;
      if b == b'(' {
         self.i += 1;
         let v = self.expr()?;
         self.skip_ws();
         (self.s.get(self.i) == Some(&b')')).then_some(())?;
         self.i += 1;
         return Some(v);
      }
      if b == b'-' && !self.s.get(self.i + 1).is_some_and(u8::is_ascii_digit) && self.s.get(self.i + 1) != Some(&b'.') {
         self.i += 1;
         let v = self.factor()?;
         return Some(Val { v: -v.v, ..v });
      }
      if b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+') {
         let rest = &self.src[self.i..];
         let (v, after) = parse_number(rest)?;
         let unit_len = after
            .bytes()
            .take_while(|c| c.is_ascii_alphabetic() || *c == b'%')
            .count();
         let unit = &after[..unit_len];
         self.i += rest.len() - after.len() + unit_len;
         return Some(match unit {
            "%" => Val { v, pct: true },
            "" | "deg" | "px" => Val::num(v),
            "turn" => Val::num(v * 360.0),
            "rad" => Val::num(v.to_degrees()),
            "grad" => Val::num(v * 0.9),
            _ => return None,
         });
      }
      if b.is_ascii_alphabetic() {
         let start = self.i;
         while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'-') {
            self.i += 1;
         }
         let word = &self.src[start..self.i];
         if self.s.get(self.i) == Some(&b'(') {
            self.i += 1;
            if self.nest >= MAX_NEST {
               return None;
            }
            self.nest += 1;
            let args = self.args()?;
            self.nest -= 1;
            return match (word, args.as_slice()) {
               ("calc", [v]) => Some(*v),
               ("min", [first, ..]) => {
                  Some(args.iter().copied().fold(*first, |a, b| if b.v < a.v { b } else { a }))
               },
               ("max", [first, ..]) => {
                  Some(args.iter().copied().fold(*first, |a, b| if b.v > a.v { b } else { a }))
               },
               ("clamp", [lo, v, hi]) => Some(Val { v: v.v.max(lo.v).min(hi.v), ..*v }),
               ("abs", [v]) => Some(Val { v: v.v.abs(), ..*v }),
               _ => None,
            };
         }
         return match word {
            "none" => Some(Val::num(0.0)),
            "pi" => Some(Val::num(std::f32::consts::PI)),
            "e" => Some(Val::num(std::f32::consts::E)),
            _ => {
               self
                  .env
                  .iter()
                  .find(|(name, _)| *name == word)
                  .map(|&(_, v)| Val::num(v))
            },
         };
      }
      None
   }
}

/// Evaluates one channel argument.
fn eval(arg: &str, env: &[(&str, f32)]) -> Option<Val> {
   let mut expr = Expr {
      s: arg.as_bytes(),
      src: arg,
      i: 0,
      env,
      nest: 0,
   };
   let v = expr.expr()?;
   expr.skip_ws();
   (expr.i == arg.len() && v.v.is_finite()).then_some(v)
}

/// The three channels and the alpha of a colour function's arguments, any
/// `from <colour>` origin taken off first.
struct Channels<'a> {
   origin: Option<Rgbf>,
   chans:  Vec<&'a str>,
   alpha:  Option<&'a str>,
}

fn channels(inner: &str) -> Option<Channels<'_>> {
   let parts = split_args(inner);
   let mut rest: &[&str] = &parts;
   let mut origin = None;
   if rest.first().is_some_and(|p| p.eq_ignore_ascii_case("from")) {
      let color = parse_nested(rest.get(1)?)?;
      origin = Some(Rgbf::from_color(color));
      rest = &rest[2..];
   }
   let mut chans = Vec::new();
   let mut alpha = None;
   let mut iter = rest.iter().filter(|p| **p != ",");
   while let Some(&part) = iter.next() {
      if part == "/" {
         alpha = Some(*iter.next()?);
         if iter.next().is_some() {
            return None;
         }
         break;
      }
      chans.push(part);
   }
   if chans.len() == 4 && alpha.is_none() {
      alpha = chans.pop();
   }
   (chans.len() == 3).then_some(Channels {
      origin,
      chans,
      alpha,
   })
}

/// An alpha argument: `0..1`, or a percentage.
fn alpha_of(arg: Option<&str>, env: &[(&str, f32)], default: f32) -> Option<f32> {
   arg.map_or(Some(default), |arg| {
      let v = eval(arg, env)?;
      Some(clamp01(if v.pct { v.v / 100.0 } else { v.v }))
   })
}

thread_local! {
   #[allow(
      clippy::missing_const_for_thread_local,
      reason = "fires on Android only, where the initializer is already const"
   )]
   static DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Parses a colour inside another colour function, bounded so a hostile
/// value cannot recurse forever.
fn parse_nested(text: &str) -> Option<Color> {
   let depth = DEPTH.with(std::cell::Cell::get);
   if depth >= MAX_NEST {
      return None;
   }
   DEPTH.with(|d| d.set(depth + 1));
   let out = parse_css_color(text);
   DEPTH.with(|d| d.set(depth));
   out
}

fn parse_rgb(inner: &str) -> Option<Color> {
   let ch = channels(inner)?;
   let base = ch.origin;
   let env_vals = base.map(|c| [c.r * 255.0, c.g * 255.0, c.b * 255.0, c.a]);
   let env: Vec<(&str, f32)> = env_vals.map_or_else(Vec::new, |[r, g, b, a]| {
      vec![("r", r), ("g", g), ("b", b), ("alpha", a)]
   });
   let chan = |arg: &str| -> Option<f32> {
      let v = eval(arg, &env)?;
      Some(if v.pct { v.v / 100.0 } else { v.v / 255.0 })
   };
   let default_alpha = base.map_or(1.0, |c| c.a);
   Rgbf {
      r: chan(ch.chans[0])?,
      g: chan(ch.chans[1])?,
      b: chan(ch.chans[2])?,
      a: alpha_of(ch.alpha, &env, default_alpha)?,
   }
   .to_color()
}

fn parse_hsl(inner: &str) -> Option<Color> {
   let ch = channels(inner)?;
   let env: Vec<(&str, f32)> = ch.origin.map_or_else(Vec::new, |c| {
      let [h, s, l] = rgb_to_hsl(c);
      vec![("h", h), ("s", s), ("l", l), ("alpha", c.a)]
   });
   let hue = eval(ch.chans[0], &env)?.v;
   let s = eval(ch.chans[1], &env)?.v;
   let l = eval(ch.chans[2], &env)?.v;
   let a = alpha_of(ch.alpha, &env, ch.origin.map_or(1.0, |c| c.a))?;
   hsl_to_rgb([hue, s, l], a).to_color()
}

fn parse_hwb(inner: &str) -> Option<Color> {
   let ch = channels(inner)?;
   let env: Vec<(&str, f32)> = ch.origin.map_or_else(Vec::new, |c| {
      let [h, w, b] = rgb_to_hwb(c);
      vec![("h", h), ("w", w), ("b", b), ("alpha", c.a)]
   });
   let hue = eval(ch.chans[0], &env)?.v;
   let w = eval(ch.chans[1], &env)?.v;
   let b = eval(ch.chans[2], &env)?.v;
   let a = alpha_of(ch.alpha, &env, ch.origin.map_or(1.0, |c| c.a))?;
   hwb_to_rgb([hue, w, b], a).to_color()
}

fn parse_oklab(inner: &str, polar: bool) -> Option<Color> {
   let ch = channels(inner)?;
   let env: Vec<(&str, f32)> = ch.origin.map_or_else(Vec::new, |c| {
      let lab = rgb_to_oklab(c);
      if polar {
         let [l, c2, h] = lab_to_lch(lab);
         vec![("l", l), ("c", c2), ("h", h), ("alpha", c.a)]
      } else {
         vec![("l", lab[0]), ("a", lab[1]), ("b", lab[2]), ("alpha", c.a)]
      }
   });
   let l = eval(ch.chans[0], &env)?;
   let l = if l.pct { l.v / 100.0 } else { l.v };
   let second = eval(ch.chans[1], &env)?;
   let second = if second.pct { second.v * 0.004 } else { second.v };
   let third = eval(ch.chans[2], &env)?;
   let a = alpha_of(ch.alpha, &env, ch.origin.map_or(1.0, |c| c.a))?;
   let lab = if polar {
      lch_to_lab([l, second, third.v])
   } else {
      let third = if third.pct { third.v * 0.004 } else { third.v };
      [l, second, third]
   };
   oklab_to_rgb(lab, a).to_color()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
   Srgb,
   SrgbLinear,
   Hsl,
   Hwb,
   Oklab,
   Oklch,
}

impl Space {
   fn parse(name: &str) -> Option<Self> {
      Some(match name {
         "srgb" | "display-p3" | "a98-rgb" | "prophoto-rgb" | "rec2020" => Self::Srgb,
         "srgb-linear" | "xyz" | "xyz-d65" | "xyz-d50" => Self::SrgbLinear,
         "hsl" => Self::Hsl,
         "hwb" => Self::Hwb,
         "oklab" | "lab" => Self::Oklab,
         "oklch" | "lch" => Self::Oklch,
         _ => return None,
      })
   }

   /// Index of the hue component, for polar spaces.
   const fn hue(self) -> Option<usize> {
      match self {
         Self::Hsl | Self::Hwb => Some(0),
         Self::Oklch => Some(2),
         _ => None,
      }
   }

   fn to(self, c: Rgbf) -> [f32; 3] {
      match self {
         Self::Srgb => [c.r, c.g, c.b],
         Self::SrgbLinear => [to_linear(c.r), to_linear(c.g), to_linear(c.b)],
         Self::Hsl => rgb_to_hsl(c),
         Self::Hwb => rgb_to_hwb(c),
         Self::Oklab => rgb_to_oklab(c),
         Self::Oklch => lab_to_lch(rgb_to_oklab(c)),
      }
   }

   fn from(self, v: [f32; 3], a: f32) -> Rgbf {
      match self {
         Self::Srgb => {
            Rgbf {
               r: v[0],
               g: v[1],
               b: v[2],
               a,
            }
         },
         Self::SrgbLinear => {
            Rgbf {
               r: from_linear(v[0]),
               g: from_linear(v[1]),
               b: from_linear(v[2]),
               a,
            }
         },
         Self::Hsl => hsl_to_rgb(v, a),
         Self::Hwb => hwb_to_rgb(v, a),
         Self::Oklab => oklab_to_rgb(v, a),
         Self::Oklch => oklab_to_rgb(lch_to_lab(v), a),
      }
   }

   /// Whether the hue of `v` carries no meaning (grey or no chroma).
   fn hue_powerless(self, v: [f32; 3]) -> bool {
      match self {
         Self::Hsl => v[1].abs() < 1.0e-3,
         Self::Hwb => v[1] + v[2] >= 99.999,
         Self::Oklch => v[1].abs() < 1.0e-4,
         _ => false,
      }
   }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HueMethod {
   Shorter,
   Longer,
   Increasing,
   Decreasing,
}

/// A `color-mix()` operand: the colour and its percentage, if given.
fn mix_operand(part: &str) -> Option<(Color, Option<f32>)> {
   let mut pct = None;
   let mut color_parts = Vec::new();
   for token in split_args(part) {
      if token == "," {
         return None;
      }
      if pct.is_none()
         && let Some(v) = eval(token, &[])
         && v.pct
      {
         pct = Some(v.v);
         continue;
      }
      color_parts.push(token);
   }
   let text = color_parts.join(" ");
   Some((parse_nested(&text)?, pct))
}

fn parse_color_mix(inner: &str) -> Option<Color> {
   let mut parts = Vec::new();
   let mut depth = 0usize;
   let mut start = 0;
   for (i, b) in inner.bytes().enumerate() {
      match b {
         b'(' => depth += 1,
         b')' => depth = depth.saturating_sub(1),
         b',' if depth == 0 => {
            parts.push(inner[start..i].trim());
            start = i + 1;
         },
         _ => {},
      }
   }
   parts.push(inner[start..].trim());
   let [method, first, second] = parts.as_slice() else {
      return None;
   };
   let words: Vec<&str> = method.split_whitespace().collect();
   let (space, hue_method) = match words.as_slice() {
      ["in", space] => (Space::parse(space)?, HueMethod::Shorter),
      ["in", space, how, "hue"] => {
         let how = match *how {
            "shorter" => HueMethod::Shorter,
            "longer" => HueMethod::Longer,
            "increasing" => HueMethod::Increasing,
            "decreasing" => HueMethod::Decreasing,
            _ => return None,
         };
         (Space::parse(space)?, how)
      },
      _ => return None,
   };
   let (c1, p1) = mix_operand(first)?;
   let (c2, p2) = mix_operand(second)?;
   let (p1, p2) = match (p1, p2) {
      (None, None) => (50.0, 50.0),
      (Some(p), None) => (p, 100.0 - p),
      (None, Some(p)) => (100.0 - p, p),
      (Some(a), Some(b)) => (a, b),
   };
   if p1 < 0.0 || p2 < 0.0 {
      return None;
   }
   let sum = p1 + p2;
   if sum <= 0.0 {
      return None;
   }
   let alpha_mult = if sum < 100.0 { sum / 100.0 } else { 1.0 };
   let (w1, w2) = (p1 / sum, p2 / sum);
   let (a, b) = (Rgbf::from_color(c1), Rgbf::from_color(c2));
   let (mut va, mut vb) = (space.to(a), space.to(b));
   if let Some(h) = space.hue() {
      let a_none = a.a == 0.0 || space.hue_powerless(va);
      let b_none = b.a == 0.0 || space.hue_powerless(vb);
      if a_none && !b_none {
         va[h] = vb[h];
      } else if b_none && !a_none {
         vb[h] = va[h];
      }
      // A transparent operand has no saturation or chroma of its own either,
      // the second channel in every polar space here.
      let chroma = 1;
      if a.a == 0.0 && b.a != 0.0 && space != Space::Hwb {
         va[chroma] = vb[chroma];
      } else if b.a == 0.0 && a.a != 0.0 && space != Space::Hwb {
         vb[chroma] = va[chroma];
      }
      let (h1, mut h2) = (va[h].rem_euclid(360.0), vb[h].rem_euclid(360.0));
      let diff = h2 - h1;
      match hue_method {
         HueMethod::Shorter if diff > 180.0 => h2 -= 360.0,
         HueMethod::Shorter if diff < -180.0 => h2 += 360.0,
         HueMethod::Longer if (0.0..180.0).contains(&diff) => h2 -= 360.0,
         HueMethod::Longer if (-180.0..=0.0).contains(&diff) => h2 += 360.0,
         HueMethod::Increasing if diff < 0.0 => h2 += 360.0,
         HueMethod::Decreasing if diff > 0.0 => h2 -= 360.0,
         _ => {},
      }
      va[h] = h1;
      vb[h] = h2;
   }
   let alpha = a.a.mul_add(w1, b.a * w2);
   let mut out = [0.0f32; 3];
   for i in 0..3 {
      out[i] = if Some(i) == space.hue() {
         va[i].mul_add(w1, vb[i] * w2).rem_euclid(360.0)
      } else if alpha > 0.0 {
         (va[i] * a.a).mul_add(w1, vb[i] * b.a * w2) / alpha
      } else {
         va[i].mul_add(w1, vb[i] * w2)
      };
   }
   space.from(out, alpha * alpha_mult).to_color()
}

/// Parses a lowercase colour function this module knows, `None` when `lower`
/// is not one of them or does not evaluate.
#[must_use]
pub fn parse_function(lower: &str) -> Option<Color> {
   let (name, inner) = call(lower)?;
   match name {
      "rgb" | "rgba" => parse_rgb(inner),
      "hsl" | "hsla" => parse_hsl(inner),
      "hwb" => parse_hwb(inner),
      "oklab" => parse_oklab(inner, false),
      "oklch" => parse_oklab(inner, true),
      "color-mix" => parse_color_mix(inner),
      _ => None,
   }
}

#[cfg(test)]
mod tests {
   use crate::{
      Color,
      parse_css_color,
   };

   fn c(text: &str) -> Color {
      parse_css_color(text).unwrap_or_else(|| panic!("{text} did not parse"))
   }

   #[test]
   fn keeps_plain_functions() {
      assert_eq!(c("rgba(0, 0, 0, .4)"), Color::rgba(0, 0, 0, 102));
      assert_eq!(c("rgb(100% 0% 0% / 50%)"), Color::rgba(255, 0, 0, 128));
      assert_eq!(c("hsl(120deg, 100%, 50%)"), Color::rgb(0, 255, 0));
      assert_eq!(c("hsl(0.5turn 100 50)"), Color::rgb(0, 255, 255));
   }

   #[test]
   fn evaluates_calc_channels() {
      assert_eq!(c("hsl(calc(60 * 2) calc(1 * 100%) 50%)"), Color::rgb(0, 255, 0));
      assert_eq!(c("rgb(255 0 0 / calc(100% * 0.1))").a, 26);
   }

   #[test]
   fn evaluates_relative_colours() {
      let shaded = c("hsl(from #ff0000 h calc(1 * s) l/alpha)");
      assert_eq!(shaded, Color::rgb(255, 0, 0));
      let faded = c("hsl(from rgba(0, 0, 0, 0.4) h s l / calc(100% * 0.2))");
      assert_eq!(faded, Color::rgba(0, 0, 0, 51));
      let darker = c("hsl(from hsl(210 50% 40%) h s calc(l - 10))");
      assert_eq!(darker, c("hsl(210 50% 30%)"));
      assert_eq!(c("rgb(from #102030 b g r)"), Color::rgb(0x30, 0x20, 0x10));
   }

   #[test]
   fn mixes_colours() {
      assert_eq!(c("color-mix(in srgb, #ff0000, #0000ff)"), Color::rgb(128, 0, 128));
      let mention = c("color-mix(in hsl, hsl(351deg, 74%, 73%), transparent 90%)");
      assert_eq!(mention.with_alpha(255), c("hsl(351deg, 74%, 73%)"));
      assert_eq!(mention.a, 26);
      let half = c("color-mix(in oklab, white 50%, black)");
      assert!((i32::from(half.r) - 99).abs() <= 2, "{half:?}");
      assert_eq!(c("color-mix(in srgb, red 30%, blue 30%)").a, 153);
   }
}
