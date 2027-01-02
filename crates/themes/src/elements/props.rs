//! Properties, their values, and the one table of which target takes which.

use crate::{
   color::{
      Color,
      parse_css_color,
      parse_number,
   },
   elements::{
      calc,
      selector::Target,
   },
   images::ThemeImage,
   read::{
      list,
      words,
   },
   wallpaper::{
      WallpaperFilter,
      axis,
      parse_filter,
      parse_position,
   },
};

/// One property of a rule, as the runtime writes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
   Background(Color),
   /// `linear-gradient()`, painted instead of a color.
   Gradient(Gradient),
   /// The color of a solid background Discord set itself, its alpha times
   /// the tint's.
   BackgroundTint(Color),
   /// A color laid over a box, its background and its inset shadows.
   BackgroundOver(Color),
   /// A picture that covers an added `::before` or `::after`.
   Picture(ThemeImage),
   /// `filter` on that picture.
   PictureFilter(WallpaperFilter),
   /// `background-position`, the shares of the picture's overflow that are left
   /// out before it.
   PicturePosition([f32; 2]),
   /// A picture covering a container under its children: the file its `url()`
   /// names, relative to the theme file.
   BackgroundImage(String),
   TextColor(Color),
   /// The color of an icon Discord paints in its own blurple.
   BrandColor(Color),
   BorderColor(Color),
   /// `box-shadow`, the first on top; none for `none`.
   Shadow(Vec<Shadow>),
   /// `text-shadow`, or the glow of a `drop-shadow()`.
   TextShadow(Vec<Shadow>),
   /// The room after each letter.
   LetterSpacing(Len),
   /// `text-transform: uppercase`, or `none`.
   Uppercase(bool),
   /// `display: flex`.
   FlexBox,
   /// `join`: what a `::before` or `::after` goes along with.
   Join(Join),
   /// A length on one side or corner, numbered from 0: top, right, bottom,
   /// left, or top left clockwise.
   Edge(Edges, u8, Len),
   Opacity(f32),
   Gap(Len),
   /// The gap between rows ([`Axis::Height`]) or columns ([`Axis::Width`]).
   AxisGap(Axis, Len),
   FlexGrow(f32),
   FlexShrink(f32),
   Size(Sizes, Axis, Len),
   Position(Placement),
   /// A flexbox keyword, as its place in GPUI's copy of Taffy's enum.
   Flex(Flex, u8),
   Overflow(Overflow),
   /// `overflow-x` ([`Axis::Width`]) or `overflow-y` ([`Axis::Height`]).
   AxisOverflow(Axis, Overflow),
   Hidden,
   FontSize(Len),
   LineHeight(Len),
   FontWeight(f32),
   FontFamily(String),
   /// The text of an added `::before` or `::after`, which is added only
   /// with one.
   Content(String),
   Region(Region),
}

/// What a press on a container does to the window, CSS's `app-region`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
   /// It moves the window.
   Drag,
   /// It is the container's own, inside one that drags.
   NoDrag,
}

/// What an added `::before` or `::after` is laid out with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
   /// `join: before`: an `::after` goes inside the `::before`, after its text.
   Before,
   /// `join: text`: it goes beside the element's own text, in a row that fills
   /// the room the element's other children leave.
   Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edges {
   Padding,
   Margin,
   Inset,
   BorderWidth,
   Radius,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sizes {
   Size,
   Min,
   Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
   Width,
   Height,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
   Relative,
   Absolute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flex {
   Direction,
   AlignItems,
   AlignSelf,
   JustifyContent,
   Wrap,
}

impl Flex {
   const ALIGN: &'static [&'static str] = &["start", "end", "flex-start", "flex-end", "center", "baseline", "stretch"];

   /// The keywords it takes, each at the number GPUI has for it.
   #[must_use]
   pub const fn keywords(self) -> &'static [&'static str] {
      match self {
         Self::Direction => &["row", "column", "row-reverse", "column-reverse"],
         Self::AlignItems | Self::AlignSelf => Self::ALIGN,
         Self::JustifyContent => {
            &[
               "start",
               "end",
               "flex-start",
               "flex-end",
               "center",
               "stretch",
               "space-between",
               "space-evenly",
               "space-around",
            ]
         },
         Self::Wrap => &["nowrap", "wrap", "wrap-reverse"],
      }
   }

   /// `name` with the one keyword of `parts`, if it is a flexbox property.
   fn read(name: &str, parts: &[&str]) -> Option<Result<Prop, String>> {
      let flex = match name {
         "flex-direction" => Self::Direction,
         "align-items" => Self::AlignItems,
         "align-self" => Self::AlignSelf,
         "justify-content" => Self::JustifyContent,
         "flex-wrap" => Self::Wrap,
         _ => return None,
      };
      let keywords = flex.keywords();
      let at = match parts {
         [word] => keywords.iter().position(|keyword| keyword == word),
         _ => None,
      };
      let prop = at.and_then(|at| u8::try_from(at).ok()).map(|at| Prop::Flex(flex, at));
      Some(prop.ok_or_else(|| format!("{name} is one of {}", keywords.join(", "))))
   }
}

/// GPUI's `Overflow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
   Visible,
   Clip,
   Hidden,
}

impl Overflow {
   fn read(word: &str) -> Result<Self, String> {
      match word {
         "visible" => Ok(Self::Visible),
         "clip" => Ok(Self::Clip),
         "hidden" => Ok(Self::Hidden),
         _ => Err("overflow is visible, clip or hidden".to_owned()),
      }
   }
}

/// A `linear-gradient()` of two or three stops.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
   /// Degrees clockwise from up, as CSS has them.
   pub angle: f32,
   /// The color, none for `currentcolor`, and its share of the way.
   pub stops: Vec<(Option<Color>, f32)>,
}

impl Gradient {
   fn read(text: &str) -> Option<Result<Self, String>> {
      let inside = text.strip_prefix("linear-gradient(")?.strip_suffix(')')?;
      Some(Self::stops(inside))
   }

   fn stops(inside: &str) -> Result<Self, String> {
      let mut items = list(inside).map(str::trim).peekable();
      let angle = items.peek().copied().and_then(Self::angle);
      if angle.is_some() {
         items.next();
      }
      let mut stops = Vec::new();
      for item in items {
         let (color, at) = match words(item)[..] {
            [color] => (color, None),
            [color, at] => {
               let at = at.strip_suffix('%').and_then(|n| n.parse::<f32>().ok());
               (
                  color,
                  Some(at.ok_or("a gradient's stop is at a share, such as 50%")? / 100.0),
               )
            },
            _ => return Err(format!("{item:?} is not a color and a share")),
         };
         let color = if color.eq_ignore_ascii_case("currentcolor") {
            None
         } else {
            let read = parse_css_color(color);
            Some(read.ok_or_else(|| format!("{color:?} is not a color a gradient reads"))?)
         };
         stops.push((color, at));
      }
      if !(2..=3).contains(&stops.len()) {
         return Err("a gradient has two or three colors".to_owned());
      }
      let last = stops.len() - 1;
      let places = [0.0, if last == 2 { 0.5 } else { 1.0 }, 1.0];
      let stops = stops
         .into_iter()
         .zip(places)
         .map(|((color, at), place)| (color, at.unwrap_or(place).clamp(0.0, 1.0)))
         .collect::<Vec<_>>();
      if !stops.is_sorted_by(|a, b| a.1 <= b.1) {
         return Err("a gradient's colors come in order".to_owned());
      }
      Ok(Self {
         angle: angle.unwrap_or(180.0),
         stops: Self::cleared(&stops),
      })
   }

   /// `transparent` is black to a painter that mixes colors before their
   /// alpha, so it takes the color beside it.
   fn cleared(stops: &[(Option<Color>, f32)]) -> Vec<(Option<Color>, f32)> {
      let shown = |at: usize| {
         stops
            .get(at)
            .and_then(|stop| stop.0)
            .filter(|color| color.a != 0)
      };
      let clear = |at: usize, color: Color| {
         let beside = shown(at + 1).or_else(|| at.checked_sub(1).and_then(shown));
         beside.map_or(color, |beside| Color { a: 0, ..beside })
      };
      stops
         .iter()
         .enumerate()
         .map(|(at, &(color, place))| {
            (
               color.map(|color| {
                  if color.a == 0 {
                     clear(at, color)
                  } else {
                     color
                  }
               }),
               place,
            )
         })
         .collect()
   }

   fn angle(text: &str) -> Option<f32> {
      Some(match words(text)[..] {
         ["to", "top"] => 0.0,
         ["to", "right"] => 90.0,
         ["to", "bottom"] => 180.0,
         ["to", "left"] => 270.0,
         [degrees] => {
            degrees
               .strip_suffix("deg")?
               .parse::<f32>()
               .ok()?
               .rem_euclid(360.0)
         },
         _ => return None,
      })
   }
}

/// One shadow of a box or of text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
   pub inset:  bool,
   pub x:      f32,
   pub y:      f32,
   pub blur:   f32,
   pub spread: f32,
   pub color:  Color,
   /// Whether its lengths are `dpx`, and not `px` at 100% zoom.
   pub device: bool,
}

impl Shadow {
   const MOST: usize = 4;

   fn all(name: &str, text: &str) -> Result<Vec<Self>, String> {
      if text == "none" {
         return Ok(Vec::new());
      }
      let shadows = list(text)
         .map(|one| Self::read(name, one))
         .collect::<Result<Vec<_>, _>>()?;
      if shadows.len() > Self::MOST {
         return Err(format!("{name} has up to {} shadows", Self::MOST));
      }
      Ok(shadows)
   }

   fn read(name: &str, text: &str) -> Result<Self, String> {
      let mut inset = false;
      let mut color = None;
      let mut device = false;
      let mut lengths = Vec::new();
      for word in words(text) {
         let len = Len::parse(word);
         if word == "inset" {
            inset = true;
         } else if let Ok(Len::Px(px) | Len::Dpx(px)) = len {
            device |= matches!(len, Ok(Len::Dpx(_)));
            lengths.push(px.clamp(-200.0, 200.0));
         } else {
            color = Some(
               parse_css_color(word)
                  .ok_or_else(|| format!("{word:?} is not a length or color {name} reads"))?,
            );
         }
      }
      let (&[x, y], more) = lengths
         .split_first_chunk::<2>()
         .filter(|(_, more)| more.len() <= 2)
         .ok_or_else(|| format!("{name} is two to four lengths and a color"))?;
      Ok(Self {
         inset,
         x,
         y,
         blur: more.first().copied().unwrap_or_default().max(0.0),
         spread: more.get(1).copied().unwrap_or_default(),
         color: color.ok_or_else(|| format!("{name} names its color"))?,
         device,
      })
   }
}

/// A rule's block: what always holds, or the look under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
   Set,
   Hover,
}

/// A length. Discord's zoom is no scale on the window but the size of a rem,
/// which its own sizes are given in, so a theme's `px` are at 100% and are
/// written as rems.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
   Px(f32),
   /// `dpx`: pixels at any zoom, for hairlines.
   Dpx(f32),
   /// Of the parent.
   Fraction(f32),
   Auto,
}

impl Len {
   const FARTHEST: f32 = 10_000.0;

   pub(super) const fn near(value: f32) -> f32 {
      value.clamp(-Self::FARTHEST, Self::FARTHEST)
   }

   fn parse(text: &str) -> Result<Self, String> {
      let number = |text: &str| text.parse::<f32>().ok().filter(|value| value.is_finite());
      let far = Self::near;
      if let Some(worked_out) = calc::read(text) {
         return worked_out;
      }
      let len = if text == "auto" {
         Self::Auto
      } else if let Some(percent) = text.strip_suffix('%').and_then(number) {
         Self::Fraction((percent / 100.0).clamp(-100.0, 100.0))
      } else if let Some(px) = text.strip_suffix("dpx").and_then(number) {
         Self::Dpx(far(px))
      } else if let Some(px) = text.strip_suffix("px").and_then(number) {
         Self::Px(far(px))
      } else if text == "0" {
         Self::Px(0.0)
      } else {
         return Err(format!("{text:?} is not a length: 12px, 1dpx, 50% or auto"));
      };
      Ok(len)
   }
}

/// The properties one declaration stands for, or why it stands for none.
/// `var()` has been put in already, and `!important` taken off.
#[expect(clippy::too_many_lines, reason = "one arm for each property")]
pub(crate) fn declaration(name: &str, text: &str) -> Result<Vec<Prop>, String> {
   let parts = words(text);
   let one = || match parts[..] {
      [one] => Ok(one),
      _ => Err(format!("{name} takes one value")),
   };
   let color = |text: &str| {
      parse_css_color(text).ok_or_else(|| format!("{text:?} is not a color {name} reads"))
   };
   let number = |unit: &str, least: f32, most: f32| {
      one()?
         .strip_suffix(unit)
         .and_then(|n| n.parse::<f32>().ok())
         .filter(|n| (least..=most).contains(n))
         .ok_or_else(|| format!("{name} is {least}{unit} to {most}{unit}"))
   };
   let len = Len::parse;
   if let Some((edges, set)) = edge(name) {
      return sides(edges, set, &parts, &len);
   }
   if let Some(props) = border(name, &parts, &color) {
      return props;
   }
   if let Some(flex) = Flex::read(name, &parts) {
      return flex.map(|prop| vec![prop]);
   }
   if let Some(props) = axes(name, &parts) {
      return props;
   }
   let prop = match name {
      "background" | "background-image" if text.starts_with("linear-gradient(") => {
         Prop::Gradient(Gradient::read(text).ok_or("a gradient ends with a parenthesis")??)
      },
      "background" if one()? == "none" => Prop::Background(Color::TRANSPARENT),
      "background" | "background-color" => Prop::Background(color(one()?)?),
      "background-tint" => Prop::BackgroundTint(color(one()?)?),
      "background-over" => Prop::BackgroundOver(color(one()?)?),
      "background-image" => Prop::BackgroundImage(url(text)?),
      "color" => Prop::TextColor(color(one()?)?),
      "brand-color" => Prop::BrandColor(color(one()?)?),
      "border-color" => Prop::BorderColor(color(one()?)?),
      "box-shadow" => Prop::Shadow(Shadow::all(name, text)?),
      "text-shadow" => Prop::TextShadow(Shadow::all(name, text)?),
      "filter" if !text.is_empty() && words(text).iter().all(|word| is_picture_filter(word)) => Prop::PictureFilter(parse_filter(text)),
      "background-position" if is_position(text) => {
         Prop::PicturePosition(parse_position(text))
      },
      "background-position" => {
         return Err("background-position is one or two of its keywords or %".to_owned());
      },
      "filter" => {
         let mut shadows = Vec::new();
         for word in words(text) {
            let inside = word
               .strip_prefix("drop-shadow(")
               .and_then(|rest| rest.strip_suffix(')'))
               .filter(|inside| list(inside).count() == 1 && !inside.contains("inset"))
               .ok_or(
                  "filter is drop-shadow()s, or blur() in px, brightness() and saturate()",
               )?;
            let shadow = Shadow::read(name, inside)?;
            // Its blur is a Gaussian's deviation, which is half that of the
            // other shadows.
            shadows.push(Shadow {
               blur: shadow.blur * 2.0,
               ..shadow
            });
         }
         if shadows.is_empty() || shadows.len() > Shadow::MOST {
            return Err(format!("filter has one to {} shadows", Shadow::MOST));
         }
         Prop::TextShadow(shadows)
      },
      "letter-spacing" if one()? == "normal" => Prop::LetterSpacing(Len::Px(0.0)),
      "letter-spacing" => {
         match Len::parse(one()?) {
            Ok(len @ (Len::Px(px) | Len::Dpx(px))) if (-100.0..=100.0).contains(&px) => {
               Prop::LetterSpacing(len)
            },
            _ => return Err("letter-spacing is -100px to 100px, in px or dpx".to_owned()),
         }
      },
      "text-transform" => {
         match one()? {
            "uppercase" => Prop::Uppercase(true),
            "none" => Prop::Uppercase(false),
            _ => return Err("text-transform is uppercase or none".to_owned()),
         }
      },
      "opacity" => Prop::Opacity(number("", 0.0, 1.0)?),
      "gap" if one()? == "auto" => return Err("gap cannot be auto".to_owned()),
      "gap" => Prop::Gap(len(one()?)?),
      "flex-grow" => Prop::FlexGrow(number("", 0.0, 1000.0)?),
      "flex-shrink" => Prop::FlexShrink(number("", 0.0, 1000.0)?),
      "width" => Prop::Size(Sizes::Size, Axis::Width, len(one()?)?),
      "height" => Prop::Size(Sizes::Size, Axis::Height, len(one()?)?),
      "min-width" => Prop::Size(Sizes::Min, Axis::Width, len(one()?)?),
      "min-height" => Prop::Size(Sizes::Min, Axis::Height, len(one()?)?),
      "max-width" => Prop::Size(Sizes::Max, Axis::Width, len(one()?)?),
      "max-height" => Prop::Size(Sizes::Max, Axis::Height, len(one()?)?),
      "position" => {
         match one()? {
            "absolute" => Prop::Position(Placement::Absolute),
            "relative" => Prop::Position(Placement::Relative),
            _ => return Err("position is absolute or relative".to_owned()),
         }
      },
      "display" if one()? == "none" => Prop::Hidden,
      "display" if one()? == "flex" => Prop::FlexBox,
      "join" => {
         match one()? {
            "before" => Prop::Join(Join::Before),
            "text" => Prop::Join(Join::Text),
            _ => return Err("join is before or text".to_owned()),
         }
      },
      "display" => return Err("display is flex or none".to_owned()),
      "overflow" => Prop::Overflow(Overflow::read(one()?)?),
      "font-size" => Prop::FontSize(letters(name, one()?)?),
      "line-height" => Prop::LineHeight(letters(name, one()?)?),
      "font-weight" => Prop::FontWeight(number("", 1.0, 1000.0)?),
      "font-family" => {
         let first = list(text).next().unwrap_or_default();
         Prop::FontFamily(
            quoted(first)
               .or_else(|| family(first))
               .ok_or("font-family names a family in quotes, such as \"DM Mono\"")?
               .to_owned(),
         )
      },
      "content" => {
         Prop::Content(
            quoted(text)
               .filter(|line| !line.contains(['\\', '\n']) && line.len() <= 200)
               .ok_or("content is one quoted line of up to 200 bytes, without escapes")?
               .to_owned(),
         )
      },
      "app-region" | "-webkit-app-region" => {
         match one()? {
            "drag" => Prop::Region(Region::Drag),
            "no-drag" => Prop::Region(Region::NoDrag),
            _ => return Err(format!("{name} is drag or no-drag")),
         }
      },
      _ => return Err(format!("unknown property {name:?}")),
   };
   Ok(vec![prop])
}

/// Whether `word` is a filter a picture is drawn with.
fn is_picture_filter(word: &str) -> bool {
   let Some((name, arg)) = word.strip_suffix(')').and_then(|word| word.split_once('(')) else {
      return false;
   };
   let units: &[&str] = match name.to_ascii_lowercase().as_str() {
      "blur" => &["px"],
      "brightness" | "saturate" => &["", "%"],
      _ => return false,
   };
   let arg = arg.trim().to_ascii_lowercase();
   arg.is_empty()
      || parse_number(&arg).is_some_and(|(value, unit)| {
         value >= 0.0 && (units.contains(&unit.trim()) || value == 0.0 && unit.trim().is_empty())
      })
}

/// Whether `text` is one word of a `background-position`, or one for each
/// axis. Only keywords can come in either order.
fn is_position(text: &str) -> bool {
   let text = text.to_ascii_lowercase();
   let said = text
      .split_ascii_whitespace()
      .map(|word| Some((axis(word)?.0, word.ends_with('%'))))
      .collect::<Option<Vec<_>>>();
   match said.as_deref() {
      Some([_]) => true,
      Some(&[(first, share), (second, other)]) => {
         let in_order = first != Some(false) && second != Some(true);
         in_order || !share && !other && first != Some(true) && second != Some(false)
      },
      _ => false,
   }
}

/// Where a `background` with a picture puts it, unless that is its middle.
pub(super) fn picture_position(background: &str) -> Option<Prop> {
   let said = words(background)
      .into_iter()
      .flat_map(|word| word.split_once('/').map_or(word, |(before, _)| before).split_whitespace())
      .filter(|word| axis(word).is_some())
      .take(2)
      .collect::<Vec<_>>()
      .join(" ");
   (!said.is_empty()).then(|| Prop::PicturePosition(parse_position(&said)))
}

/// A family written without quotes, which is not one of CSS's own words for a
/// kind of family.
fn letters(name: &str, value: &str) -> Result<Len, String> {
   match Len::parse(value) {
      Ok(len @ (Len::Px(px) | Len::Dpx(px))) if (1.0..=1000.0).contains(&px) => Ok(len),
      _ => Err(format!("{name} is 1px to 1000px, in px or dpx")),
   }
}

fn family(name: &str) -> Option<&str> {
   const KINDS: [&str; 13] = [
      "serif",
      "sans-serif",
      "monospace",
      "cursive",
      "fantasy",
      "system-ui",
      "ui-serif",
      "ui-sans-serif",
      "ui-monospace",
      "ui-rounded",
      "math",
      "inherit",
      "initial",
   ];
   let name = name.trim();
   let plain = name.starts_with(|c: char| c.is_ascii_alphabetic())
      && name
         .chars()
         .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'));
   (plain && !KINDS.iter().any(|kind| kind.eq_ignore_ascii_case(name))).then_some(name)
}

/// `border`, `border-left`, `border-inline` and the like, in any order as CSS
/// has them, and `border-style`. A border has one color for all its sides.
fn border(
   name: &str,
   parts: &[&str],
   color: &impl Fn(&str) -> Result<Color, String>,
) -> Option<Result<Vec<Prop>, String>> {
   let style = name.strip_suffix("-style");
   let (_, set) = edge(&format!("{}-width", style.unwrap_or(name)))
      .filter(|&(edges, _)| edges == Edges::BorderWidth)?;
   let wide = |width| set.iter().map(move |&side| Prop::Edge(Edges::BorderWidth, side, width));
   let gone = matches!(parts, ["none" | "hidden"]);
   if gone || (style.is_none() && matches!(parts, ["0" | "0px"])) {
      return Some(Ok(wide(Len::Px(0.0)).collect()));
   }
   if style.is_some() {
      return Some(match parts {
         ["solid"] => Ok(Vec::new()),
         _ => Err(format!("{name} is solid or none")),
      });
   }
   let said = parts.iter().filter(|&&part| part != "solid").copied().collect::<Vec<_>>();
   let (&[first, second], true) = (&said[..], said.len() + 1 >= parts.len()) else {
      return Some(Err(format!("{name} is `<width> solid <color>` or none")));
   };
   let (width, color_text) = match Len::parse(first) {
      Ok(width) => (Ok(width), second),
      Err(why) => (Len::parse(second).map_err(|_| why), first),
   };
   let read = || {
      let mut props = wide(plain(width?, name)?).collect::<Vec<_>>();
      props.push(Prop::BorderColor(color(color_text)?));
      Ok(props)
   };
   Some(read())
}

/// The file of a quoted `url()`.
fn url(text: &str) -> Result<String, String> {
   text
      .strip_prefix("url(")
      .and_then(|rest| rest.strip_suffix(')'))
      .and_then(quoted)
      .map(str::to_owned)
      .ok_or_else(|| "background-image is one url(\"file\"), quoted".to_owned())
}

/// `gap` and `overflow` given an axis each, and their one-axis forms: `gap`'s
/// rows then columns, `overflow`'s x then y.
fn axes(name: &str, parts: &[&str]) -> Option<Result<Vec<Prop>, String>> {
   let gap = |axis, text: &str| match Len::parse(text)? {
      Len::Auto => Err(format!("{name} cannot be auto")),
      len => Ok(Prop::AxisGap(axis, len)),
   };
   let overflow = |axis, text: &str| Overflow::read(text).map(|value| Prop::AxisOverflow(axis, value));
   let read = |one: &dyn Fn(Axis, &str) -> Result<Prop, String>, axes: &[Axis]| {
      if parts.len() != axes.len() {
         return Err(format!("{name} takes one value"));
      }
      axes.iter().zip(parts).map(|(&axis, text)| one(axis, text)).collect()
   };
   Some(match name {
      "gap" if parts.len() == 2 => read(&gap, &[Axis::Height, Axis::Width]),
      "row-gap" => read(&gap, &[Axis::Height]),
      "column-gap" => read(&gap, &[Axis::Width]),
      "overflow" if parts.len() == 2 => read(&overflow, &[Axis::Width, Axis::Height]),
      "overflow-x" => read(&overflow, &[Axis::Width]),
      "overflow-y" => read(&overflow, &[Axis::Height]),
      _ => return None,
   })
}

/// What is between the quotes of `text`, which holds no other of that quote.
pub(crate) fn quoted(text: &str) -> Option<&str> {
   let text = text.trim();
   ['"', '\''].into_iter().find_map(|quote| {
      text.strip_prefix(quote)?.strip_suffix(quote).filter(|inside| !inside.contains(quote))
   })
}

/// A border width or radius is a plain length.
fn plain(len: Len, name: &str) -> Result<Len, String> {
   match len {
      Len::Px(_) | Len::Dpx(_) => Ok(len),
      _ => Err(format!("{name} is a length in px")),
   }
}

/// The property a name stands for and the sides or corners it sets, in the
/// order its values come: `padding`, `padding-top`, `padding-inline`,
/// `padding-inline-start`, `top`, `border-top-left-radius`,
/// `border-block-width`. Logical sides are those of left-to-right text.
fn edge(name: &str) -> Option<(Edges, &'static [u8])> {
   const ALL: &[u8] = &[0, 1, 2, 3];
   const ONE: [&[u8]; 4] = [&[0], &[1], &[2], &[3]];
   let one = |list: [&str; 4], word: &str| list.iter().position(|&at| at == word).map(|at| ONE[at]);
   let two = |word: &str| -> Option<&'static [u8]> {
      match word {
         "inline" => Some(&[3, 1]),
         "block" => Some(&[0, 2]),
         _ => one(["block-start", "inline-end", "block-end", "inline-start"], word),
      }
   };
   let side = |word: &str| two(word).or_else(|| one(["top", "right", "bottom", "left"], word));
   let corner = |word: &str| one(["top-left", "top-right", "bottom-right", "bottom-left"], word);
   if let Some(sides) = one(["top", "right", "bottom", "left"], name) {
      return Some((Edges::Inset, sides));
   }
   for (prefix, edges) in [("padding", Edges::Padding), ("margin", Edges::Margin), ("inset", Edges::Inset)] {
      match name.strip_prefix(prefix) {
         Some("") => return Some((edges, ALL)),
         Some(rest) if edges == Edges::Inset => return Some((edges, two(rest.strip_prefix('-')?)?)),
         Some(rest) => return Some((edges, side(rest.strip_prefix('-')?)?)),
         None => {},
      }
   }
   match name.strip_prefix("border")? {
      "-width" => Some((Edges::BorderWidth, ALL)),
      "-radius" => Some((Edges::Radius, ALL)),
      rest => {
         let rest = rest.strip_prefix('-')?;
         let width = rest.strip_suffix("-width").and_then(side).map(|set| (Edges::BorderWidth, set));
         width.or_else(|| Some((Edges::Radius, corner(rest.strip_suffix("-radius")?)?)))
      },
   }
}

/// Values over the sides or corners `set` names, as CSS spreads them: one
/// to four over all four, one or two over two, one for one.
fn sides(
   edges: Edges,
   set: &[u8],
   parts: &[&str],
   len: &impl Fn(&str) -> Result<Len, String>,
) -> Result<Vec<Prop>, String> {
   let picks: &[usize] = match (set.len(), parts.len()) {
      (1, 1) => &[0],
      (2, 1) => &[0, 0],
      (2, 2) => &[0, 1],
      (4, 1) => &[0, 0, 0, 0],
      (4, 2) => &[0, 1, 0, 1],
      (4, 3) => &[0, 1, 2, 1],
      (4, 4) => &[0, 1, 2, 3],
      _ => return Err("one to four lengths for four sides, one or two for two, one for one".to_owned()),
   };
   set.iter()
      .zip(picks)
      .map(|(&side, &pick)| {
         let value = len(parts[pick])?;
         let fits = match value {
            Len::Fraction(_) => !matches!(edges, Edges::BorderWidth | Edges::Radius),
            Len::Auto => matches!(edges, Edges::Margin | Edges::Inset),
            Len::Px(_) | Len::Dpx(_) => true,
         };
         if !fits {
            return Err(format!("{} cannot be {}", edges.name(), parts[pick]));
         }
         Ok(Prop::Edge(edges, side, value))
      })
      .collect()
}

impl Edges {
   const fn name(self) -> &'static str {
      match self {
         Self::Padding => "padding",
         Self::Margin => "margin",
         Self::Inset => "inset",
         Self::BorderWidth => "border-width",
         Self::Radius => "border-radius",
      }
   }
}

/// Whether `prop` is a filter for what GPUI paints itself, which can be blurred
/// and darkened but keeps its colors.
const fn is_veil(prop: &Prop) -> bool {
   matches!(prop, Prop::PictureFilter(filter) if filter.saturate.to_bits() == 1.0_f32.to_bits())
}

/// Whether `prop`, in `block` of a rule whose selector ends in `target`, can
/// do anything. The loader leaves out the rest.
#[expect(clippy::too_many_lines, reason = "one arm for each target")]
pub(crate) const fn accepts(target: Target, block: Block, prop: &Prop) -> bool {
   use Prop::{
      AxisGap,
      Background,
      BackgroundImage,
      BackgroundOver,
      BackgroundTint,
      BorderColor,
      BrandColor,
      Content,
      Edge,
      FlexBox,
      FlexGrow,
      FontFamily,
      FontSize,
      FontWeight,
      Gap,
      Gradient,
      Hidden,
      LetterSpacing,
      LineHeight,
      Picture,
      PictureFilter,
      PicturePosition,
      Position,
      Shadow,
      Size,
      TextColor,
      TextShadow,
      Uppercase,
   };
   let rectangle = matches!(
      prop,
      Background(_) | BorderColor(_) | Edge(Edges::BorderWidth | Edges::Radius, ..)
   );
   let font = matches!(prop, FontFamily(_) | FontSize(_) | FontWeight(_) | LineHeight(_));
   let two = match prop {
      Gradient(gradient) => gradient.stops.len() == 2,
      _ => false,
   };
   match (target, block) {
      (Target::Div, _) => {
         match prop {
            Gradient(_) => two,
            LetterSpacing(_) | Uppercase(_) | FontWeight(_) | BackgroundImage(_)
            | Prop::Region(_) => {
               matches!(block, Block::Set)
            },
            _ => {
               !font
                  && !matches!(
                     prop,
                     Content(_)
                        | Shadow(_)
                        | TextShadow(_)
                        | BackgroundOver(_)
                        | BrandColor(_)
                        | Picture(_)
                        | PictureFilter(_)
                        | PicturePosition(_)
                        | Prop::Join(_)
                  )
            },
         }
      },
      (Target::Svg, Block::Set) => {
         matches!(prop, TextColor(_) | Size(Sizes::Size, ..) | Prop::Opacity(_) | Hidden)
      },
      (Target::Node, Block::Set) => {
         matches!(
            prop,
            Edge(Edges::Padding | Edges::Margin | Edges::Inset, ..)
               | Size(..)
               | Gap(_)
               | AxisGap(..)
               | Position(_)
               | Hidden
         )
      },
      (Target::Text, Block::Set) => {
         matches!(
            prop,
            TextColor(_) | LetterSpacing(_) | Uppercase(_) | FontWeight(_)
         ) || is_veil(prop)
      },
      (Target::Icon, Block::Set) => matches!(prop, TextColor(_) | BrandColor(_)),
      (Target::Image, Block::Set) => {
         matches!(prop, Edge(Edges::Radius, ..) | Hidden) || is_veil(prop)
      },
      (Target::Box, Block::Set) => {
         rectangle
            || matches!(
               prop,
               BackgroundTint(_) | BackgroundOver(_) | Gradient(_) | Shadow(_) | Size(Sizes::Size, ..)
            )
      },
      (Target::Before | Target::After, Block::Set) => {
         rectangle
            || matches!((target, prop), (Target::After, Prop::Join(_)) | (_, Prop::Join(Join::Text)))
            || font
            || two
            || matches!(
               prop,
               Edge(Edges::Inset | Edges::Padding | Edges::Margin, ..)
                  | FlexGrow(_)
                  | FlexBox
                  | LetterSpacing(_)
                  | TextShadow(_)
                  | Uppercase(_)
                  | Size(Sizes::Size | Sizes::Max, ..)
                  | Prop::Overflow(_)
                  | Content(_)
                  | Picture(_)
                  | PictureFilter(_)
                  | PicturePosition(_)
                  | BackgroundOver(_)
                  | TextColor(_)
                  | Prop::Opacity(_)
                  | Position(_)
            )
      },
      _ => false,
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn shorthands_spread_over_sides_and_corners_as_css_does() {
      let px = Len::Px;
      let padding = |side, value| Prop::Edge(Edges::Padding, side, px(value));
      assert_eq!(declaration("padding", "4px 8px").expect("padding"), vec![
         padding(0, 4.0),
         padding(1, 8.0),
         padding(2, 4.0),
         padding(3, 8.0),
      ]);
      assert_eq!(declaration("top", "100%").expect("top"), vec![Prop::Edge(
         Edges::Inset,
         0,
         Len::Fraction(1.0)
      )]);
      assert_eq!(declaration("border-top-left-radius", "15px").expect("corner"), vec![
         Prop::Edge(Edges::Radius, 0, px(15.0))
      ]);
      assert_eq!(declaration("border-left-width", "0").expect("side"), vec![Prop::Edge(
         Edges::BorderWidth,
         3,
         px(0.0)
      )]);
      let border = declaration("border", "2px solid rgb(111 111 111 / 20%)").expect("border");
      assert_eq!(border[3], Prop::Edge(Edges::BorderWidth, 3, px(2.0)));
      assert_eq!(border[4], Prop::BorderColor(Color::rgba(111, 111, 111, 51)));
      let sides = |name, text| {
         let props = declaration(name, text).expect(name);
         props.iter().map(|prop| match prop {
            Prop::Edge(_, side, Len::Px(value) | Len::Dpx(value)) => (*side, *value),
            _ => unreachable!(),
         }).collect::<Vec<_>>()
      };
      assert_eq!(sides("padding-inline", "4px 8px"), [(3, 4.0), (1, 8.0)]);
      assert_eq!(sides("margin-block", "2px"), [(0, 2.0), (2, 2.0)]);
      assert_eq!(sides("inset-inline", "0"), [(3, 0.0), (1, 0.0)]);
      assert_eq!(sides("border-block-width", "1dpx 0"), [(0, 1.0), (2, 0.0)]);
      assert_eq!(sides("padding-inline-start", "4px"), [(3, 4.0)]);
      assert_eq!(sides("inset-block-end", "0"), [(2, 0.0)]);
      assert_eq!(sides("border-inline-end-width", "1px"), [(1, 1.0)]);
      assert_eq!(declaration("gap", "4px 8px").expect("gap"), vec![
         Prop::AxisGap(Axis::Height, px(4.0)),
         Prop::AxisGap(Axis::Width, px(8.0)),
      ]);
      assert_eq!(declaration("overflow", "hidden visible").expect("overflow"), vec![
         Prop::AxisOverflow(Axis::Width, Overflow::Hidden),
         Prop::AxisOverflow(Axis::Height, Overflow::Visible),
      ]);
   }

   #[test]
   fn a_border_is_read_in_any_order_on_any_side_and_can_be_none() {
      let width = |side, px| Prop::Edge(Edges::BorderWidth, side, Len::Px(px));
      let red = Prop::BorderColor(Color::rgb(0xFF, 0, 0));
      for (name, text, want) in [
         ("border-left", "3px solid #f00", vec![width(3, 3.0), red.clone()]),
         ("border-inline", "#f00 solid 1px", vec![width(3, 1.0), width(1, 1.0), red]),
         ("border", "none", (0..4).map(|side| width(side, 0.0)).collect()),
         ("border-top", "0", vec![width(0, 0.0)]),
         ("border-style", "solid", Vec::new()),
         ("border-bottom-style", "none", vec![width(2, 0.0)]),
         ("background", "none", vec![Prop::Background(Color::TRANSPARENT)]),
         ("width", "calc(100% / 4)", vec![Prop::Size(Sizes::Size, Axis::Width, Len::Fraction(0.25))]),
      ] {
         assert_eq!(declaration(name, text), Ok(want), "{name}: {text}");
      }
   }

   #[test]
   fn gradients_and_shadows_are_read_as_css_writes_them() {
      let read = |name: &str, text: &str| declaration(name, text).expect(name).remove(0);
      let solid = Color::rgb(255, 0, 0);
      let gone = Color { a: 0, ..solid };
      let gradient = |angle, stops: &[(Option<Color>, f32)]| {
         Prop::Gradient(Gradient {
            angle,
            stops: stops.to_vec(),
         })
      };
      assert_eq!(
         read(
            "background",
            "linear-gradient(90deg, transparent, #f00, transparent)"
         ),
         gradient(90.0, &[
            (Some(gone), 0.0),
            (Some(solid), 0.5),
            (Some(gone), 1.0)
         ]),
      );
      assert_eq!(
         read(
            "background-image",
            "linear-gradient(to left, currentColor 50%, #f000)"
         ),
         gradient(270.0, &[(None, 0.5), (Some(gone), 1.0)]),
      );
      let shadow = Shadow {
         inset:  false,
         x:      0.0,
         y:      0.0,
         blur:   5.0,
         spread: 0.0,
         color:  solid,
         device: false,
      };
      let thin = Shadow {
         blur: 2.0,
         device: true,
         ..shadow
      };
      assert_eq!(
         read(
            "filter",
            "drop-shadow(0 0 2.5px #f00) drop-shadow(0 0 1dpx #f00)"
         ),
         Prop::TextShadow(vec![shadow, thin]),
      );
      assert_eq!(
         read("box-shadow", "inset 2px 0 #f00, 0 0 5px 1px rgb(255, 0, 0)"),
         Prop::Shadow(vec![
            Shadow {
               inset: true,
               x: 2.0,
               blur: 0.0,
               ..shadow
            },
            Shadow {
               spread: 1.0,
               ..shadow
            },
         ]),
      );
   }

   #[test]
   fn a_background_image_is_a_quoted_file() {
      for text in ["url(\"pics/my sky.jpg\")", "url('pics/my sky.jpg')"] {
         assert_eq!(declaration("background-image", text).expect(text), vec![
            Prop::BackgroundImage("pics/my sky.jpg".to_owned())
         ]);
      }
   }

   #[test]
   fn what_a_declaration_cannot_say_is_refused_with_why() {
      for (name, text, why) in [
         ("font-family", "monospace", "in quotes"),
         ("border-radius", "50%", "border-radius cannot be"),
         ("padding", "auto", "padding cannot be"),
         ("gap", "auto", "gap cannot be"),
         ("row-gap", "auto", "row-gap cannot be"),
         ("gap", "1px 2px 3px", "gap takes one value"),
         ("flex-grow", "-1", "0 to 1000"),
         ("flex-wrap", "balance", "flex-wrap is one of"),
         ("overflow", "scroll", "visible, clip or hidden"),
         ("border", "1px dashed #333", "solid"),
         ("border", "1px solid solid #333", "solid"),
         ("border-style", "dashed", "solid or none"),
         ("border-left", "50% solid #333", "length in px"),
         ("width", "calc(100% - 4px)", "one unit"),
         ("opacity", "1px", "0 to 1"),
         ("background-image", "url(sky.png)", "quoted"),
         ("background-image", "none", "one url"),
         ("font-weight", "500px", "1 to 1000"),
         ("content", "attr(title)", "quoted line"),
         ("background", "rgb(1, 2)", "not a color"),
         ("background", "linear-gradient(red)", "two or three"),
         ("background", "linear-gradient(red 60%, blue 20%)", "in order"),
         ("background", "linear-gradient(red 6px, blue)", "at a share"),
         ("box-shadow", "1px red", "two to four"),
         ("box-shadow", "0 0 3px", "names its color"),
         ("filter", "hue-rotate(3deg)", "drop-shadow()s"),
         ("filter", "blur(bogus)", "blur() in px"),
         ("filter", "brightness(0.5) blur(3em)", "blur() in px"),
         ("filter", "saturate(-1)", "saturate()"),
         ("background-position", "3px 4px", "keywords or %"),
         ("background-position", "left right", "keywords or %"),
         ("background-position", "top bottom", "keywords or %"),
         ("background-position", "50% left", "keywords or %"),
         ("background-position", "top 50%", "keywords or %"),
         ("background-position", "left top 3%", "keywords or %"),
         ("letter-spacing", "1em", "px"),
         ("text-transform", "capitalize", "uppercase or none"),
         ("display", "grid", "flex or none"),
         ("inset-top", "0", "unknown property"),
         ("padding-inline", "1px 2px 3px", "one or two for two"),
      ] {
         let err = declaration(name, text).expect_err(name);
         assert!(err.contains(why), "{name}: {text}: {err}");
      }
   }

   /// The one table of which target takes which property, in full.
   #[test]
   fn each_target_takes_what_it_can_do_and_refuses_the_rest() {
      let said = [
         ('b', "background", "#000"),
         ('T', "background-tint", "#fff"),
         ('O', "background-over", "#fff"),
         ('c', "color", "#fff"),
         ('k', "border-color", "#fff"),
         ('w', "border-width", "1px"),
         ('r', "border-radius", "4px"),
         ('p', "padding", "1px"),
         ('m', "margin", "1px"),
         ('i', "inset", "0"),
         ('g', "gap", "1px"),
         ('s', "width", "1px"),
         ('n', "min-width", "1px"),
         ('o', "opacity", "0.5"),
         ('a', "position", "absolute"),
         ('x', "align-items", "center"),
         ('v', "overflow", "hidden"),
         ('d', "display", "none"),
         ('f', "font-size", "12px"),
         ('t', "content", "\"x\""),
         ('G', "flex-grow", "1"),
         ('W', "flex-wrap", "wrap"),
         ('R', "row-gap", "1px"),
         ('X', "overflow-x", "hidden"),
         ('2', "background", "linear-gradient(red, blue)"),
         ('3', "background", "linear-gradient(red, blue, red)"),
         ('S', "box-shadow", "0 0 3px red"),
         ('h', "text-shadow", "0 0 3px red"),
         ('l', "letter-spacing", "2px"),
         ('u', "text-transform", "uppercase"),
         ('f', "font-weight", "700"),
         ('F', "display", "flex"),
         ('B', "brand-color", "red"),
         ('L', "filter", "brightness(0.5) blur(3px)"),
         ('P', "background-position", "77% 42%"),
         ('A', "app-region", "drag"),
         ('V', "filter", "blur(3px) saturate(0)"),
      ];
      for (target, set, hover) in [
         (Target::Div, "bTckwrpmigsnoaxvdGWRX2lufFA", "bTckwrpmigsnoaxvdGWRX2F"),
         (Target::Svg, "csod", ""),
         (Target::Node, "pmigsnadR", ""),
         (Target::Text, "clufL", ""),
         (Target::Icon, "cB", ""),
         (Target::Image, "rdL", ""),
         (Target::Box, "bTOkwrs23S", ""),
         (Target::Before, "bOckwrpmisoavftG2hlufFLPV", ""),
         (Target::After, "bOckwrpmisoavftG2hlufFLPV", ""),
      ] {
         for (block, want) in [(Block::Set, set), (Block::Hover, hover)] {
            let taken = said
               .iter()
               .filter(|(_, name, text)| {
                  let props = declaration(name, text).expect(name);
                  props.iter().all(|prop| accepts(target, block, prop))
               })
               .map(|&(letter, ..)| letter)
               .collect::<String>();
            assert_eq!(taken, want, "{target:?} {block:?}");
         }
      }
   }
}
