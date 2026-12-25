//! A theme's window wallpaper and font families, from its custom properties.
//!
//! The wallpaper is `--background-image`, `--background-filter`,
//! `--background-position` and `--background-size`, the fonts `--main-font`
//! and `--code-font`. A picture may also be `--app-bg` or the page's own
//! `background`.
//!
//! `BetterDiscord` themes like `ClearVision` paint the whole app over a picture
//! and lay translucent shading over it. The native client has no element to
//! put that picture in, so the parsed wallpaper says what the theme wants and
//! the host decides whether it can show it.

use std::{
   collections::BTreeMap,
   sync::Arc,
};

use crate::{
   color::parse_number,
   css::PAGE_BACKGROUND,
   images::{
      DataImage,
      ImageTable,
      ThemeImage,
      first_image,
   },
   layers::Layer,
};

/// The longest wallpaper URL kept, so a `data:` blob or junk never travels.
const MAX_URL_LEN: usize = 2048;
/// The most families kept from one `font-family` list.
const MAX_FAMILIES: usize = 8;

/// CSS `background-filter` adjustments, each `1.0` (or `0.0` for blur) when
/// the theme leaves it alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallpaperFilter {
   /// Gaussian blur radius in CSS pixels.
   pub blur:       f32,
   pub brightness: f32,
   pub saturate:   f32,
}

impl Default for WallpaperFilter {
   fn default() -> Self {
      Self {
         blur:       0.0,
         brightness: 1.0,
         saturate:   1.0,
      }
   }
}

/// How the picture fills the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WallpaperSize {
   /// Scaled to cover the window, cropping what overflows.
   #[default]
   Cover,
   /// Scaled to fit inside the window.
   Contain,
}

/// A theme's window wallpaper.
#[derive(Clone, Debug, PartialEq)]
pub struct Wallpaper {
   /// An `https` URL; other schemes are never kept. Empty when the picture
   /// came inline as [`Wallpaper::data`].
   pub url:      String,
   /// The picture's bytes when the theme inlined it as a `data:` URI.
   pub data:     Option<Arc<DataImage>>,
   pub filter:   WallpaperFilter,
   pub size:     WallpaperSize,
   /// Which point of the picture stays in view when it is cropped, each axis
   /// `0.0` (left/top) to `1.0` (right/bottom).
   pub position: [f32; 2],
   /// The pictures laid over it, the lowest first.
   pub layers:   Vec<Layer>,
}

/// A theme's font families in preference order, generic families and
/// Discord's own dropped. Empty keeps Discord's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeFonts {
   pub main: Vec<String>,
   pub code: Vec<String>,
}

impl ThemeFonts {
   #[must_use]
   pub const fn is_empty(&self) -> bool {
      self.main.is_empty() && self.code.is_empty()
   }
}

fn first<'a>(vars: &'a BTreeMap<String, String>, keys: &[&str]) -> Option<&'a str> {
   keys
      .iter()
      .find_map(|key| vars.get(*key).map(String::as_str))
}

/// The `https` URL inside `url(...)`, quoted or not.
fn https_url(value: &str) -> Option<String> {
   let trimmed = value.trim();
   let lower = trimmed.to_ascii_lowercase();
   let start = lower.find("url(")? + 4;
   let close = start + trimmed[start..].find(')')?;
   let inner = trimmed[start..close]
      .trim()
      .trim_matches(|c| c == '"' || c == '\'')
      .trim();
   let ok = inner.len() <= MAX_URL_LEN
      && inner
         .get(..8)
         .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
      && inner.len() > 8
      && !inner.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\''));
   ok.then(|| inner.to_owned())
}

/// A filter amount: a number or percentage, `calc()` and `var()` left at
/// `fallback`.
fn amount(arg: &str, fallback: f32) -> f32 {
   let arg = arg.trim();
   if arg.is_empty() {
      return fallback;
   }
   match parse_number(arg) {
      Some((v, unit)) if unit.trim().is_empty() => v,
      Some((v, unit)) if unit.trim() == "%" => v / 100.0,
      _ => fallback,
   }
   .clamp(0.0, 10.0)
}

/// Reads `blur()`, `brightness()` and `saturate()` from a CSS filter list.
/// Other functions are skipped.
#[must_use]
pub fn parse_filter(value: &str) -> WallpaperFilter {
   let mut filter = WallpaperFilter::default();
   let lower = value.to_ascii_lowercase();
   let bytes = lower.as_bytes();
   let mut pos = 0;
   while pos < bytes.len() {
      let Some(open) = lower[pos..].find('(').map(|at| pos + at) else {
         break;
      };
      let name_start = lower[..open]
         .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
         .map_or(0, |at| at + 1);
      let name = &lower[name_start..open];
      let mut depth = 0usize;
      let mut close = None;
      for (i, &b) in bytes.iter().enumerate().skip(open) {
         match b {
            b'(' => depth += 1,
            b')' => {
               depth -= 1;
               if depth == 0 {
                  close = Some(i);
                  break;
               }
            },
            _ => {},
         }
      }
      let Some(close) = close else {
         break;
      };
      let arg = &lower[open + 1..close];
      match name {
         "blur" => {
            filter.blur = match parse_number(arg.trim()) {
               Some((v, unit)) if matches!(unit.trim(), "px" | "") => v.clamp(0.0, 200.0),
               _ => 0.0,
            };
         },
         "brightness" => filter.brightness = amount(arg, 1.0),
         "saturate" => filter.saturate = amount(arg, 1.0),
         _ => {},
      }
      pos = close + 1;
   }
   filter
}

/// Which side of an axis a word of a `background-position` names, if it is one,
/// and how far along it that is.
pub(crate) fn axis(word: &str) -> Option<(Option<bool>, f32)> {
   // `Some(true)` for a horizontal keyword, `Some(false)` for a vertical one.
   Some(match word {
      "left" => (Some(true), 0.0),
      "right" => (Some(true), 1.0),
      "top" => (Some(false), 0.0),
      "bottom" => (Some(false), 1.0),
      "center" => (None, 0.5),
      _ => {
         let (v, unit) = parse_number(word)?;
         if unit != "%" {
            return None;
         }
         (None, (v / 100.0).clamp(0.0, 1.0))
      },
   })
}

/// Reads keyword and percentage `background-position` values. Lengths fall
/// back to the center.
#[must_use]
pub fn parse_position(value: &str) -> [f32; 2] {
   let mut out = [0.5, 0.5];
   let lower = value.to_ascii_lowercase();
   let words: Vec<&str> = lower.split_ascii_whitespace().take(2).collect();
   let parsed: Vec<_> = words.iter().map(|w| axis(w)).collect();
   match parsed.as_slice() {
      [Some((Some(false), v))] => out[1] = *v,
      [Some((_, v))] => out[0] = *v,
      [Some(a), Some(b)] => {
         // A vertical keyword first swaps the pair, as in `top left`.
         let (x, y) = if a.0 == Some(false) || b.0 == Some(true) { (b, a) } else { (a, b) };
         out = [x.1, y.1];
      },
      _ => {},
   }
   out
}

/// The wallpaper a theme's resolved custom properties ask for, if it names an
/// `https` picture.
#[must_use]
pub fn parse_wallpaper(vars: &BTreeMap<String, String>) -> Option<Wallpaper> {
   parse_wallpaper_with(vars, &ImageTable::new())
}

/// [`parse_wallpaper`] that also takes an inlined picture from `images`, and
/// system24's `--background-image: on` switch with its
/// `--background-image-url`. The page's own `background` comes last.
#[must_use]
pub fn parse_wallpaper_with(
   vars: &BTreeMap<String, String>,
   images: &ImageTable,
) -> Option<Wallpaper> {
   let value = first(vars, &["--background-image", "--app-background-image"]).or_else(|| {
      // A theme may use these for a plain colour.
      ["--app-bg", PAGE_BACKGROUND]
         .iter()
         .find_map(|key| vars.get(*key).filter(|value| first_image(value, images).is_some()))
         .map(String::as_str)
   })?;
   let value = if value.trim().eq_ignore_ascii_case("on") {
      first(vars, &["--background-image-url"])?
   } else {
      value
   };
   let (url, data) = match first_image(value, images)? {
      ThemeImage::Url(url) => (https_url(&format!("url({url})"))?, None),
      ThemeImage::Data(image) if image.kind.is_image() => (String::new(), Some(image)),
      ThemeImage::Data(_) => return None,
   };
   let filter = first(vars, &["--background-filter"]).map_or_else(WallpaperFilter::default, parse_filter);
   let size = match first(vars, &["--background-size"]).map(str::trim) {
      Some(size) if size.eq_ignore_ascii_case("contain") => WallpaperSize::Contain,
      _ => WallpaperSize::Cover,
   };
   let position = first(vars, &["--background-position"]).map_or([0.5, 0.5], parse_position);
   Some(Wallpaper {
      url,
      data,
      filter,
      size,
      position,
      layers: Vec::new(),
   })
}

fn is_generic_or_discord(family: &str) -> bool {
   let lower = family.to_ascii_lowercase();
   matches!(
      lower.as_str(),
      "serif"
         | "sans-serif"
         | "monospace"
         | "cursive"
         | "fantasy"
         | "system-ui"
         | "ui-sans-serif"
         | "ui-monospace"
         | "ui-serif"
         | "emoji"
         | "math"
         | "inherit"
         | "initial"
         | "unset"
   ) || lower.starts_with("gg sans")
      || lower.starts_with("gg mono")
      || lower.starts_with("abc ginto")
}

/// The families in a CSS `font-family` list, unquoted, in order. A list
/// starting with Discord's own family keeps Discord's, so it reads empty.
#[must_use]
pub fn parse_families(value: &str) -> Vec<String> {
   let mut out = Vec::new();
   for (index, raw) in value.split(',').enumerate() {
      let family = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
      if family.is_empty()
         || family.len() > 128
         || family.contains(['(', ')', ';', '{', '}'])
         || family.chars().any(char::is_control)
      {
         continue;
      }
      if is_generic_or_discord(family) {
         if index == 0 {
            return Vec::new();
         }
         continue;
      }
      if out.len() < MAX_FAMILIES && !out.iter().any(|known: &String| known.eq_ignore_ascii_case(family)) {
         out.push(family.to_owned());
      }
   }
   out
}

/// A theme's `--main-font` and `--code-font` (or Discord's `--font-primary`
/// and `--font-code`).
#[must_use]
pub fn parse_fonts(vars: &BTreeMap<String, String>) -> ThemeFonts {
   ThemeFonts {
      main: first(vars, &["--main-font", "--font", "--font-primary"]).map_or_else(Vec::new, parse_families),
      code: first(vars, &["--code-font", "--font-code"]).map_or_else(Vec::new, parse_families),
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
      pairs
         .iter()
         .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
         .collect()
   }

   #[test]
   fn reads_the_pages_own_picture() {
      let wallpaper = |css: &str| {
         crate::ThemeSpec::parse_css(css)
            .resolve(crate::ThemeMode::Dark)
            .wallpaper
            .map(|wallpaper| wallpaper.url)
      };
      let url = |url: &str| Some(url.to_owned());
      let app = ":root { --app-bg: url(https://a.b/app.png); } ";
      let body = "body { background: #000 url('https://a.b/body.png') center / cover !important; }";
      assert_eq!(wallpaper(app), url("https://a.b/app.png"));
      assert_eq!(wallpaper(body), url("https://a.b/body.png"));
      assert_eq!(wallpaper(&format!("{app}{body}")), url("https://a.b/app.png"));
      assert_eq!(wallpaper(&format!(":root {{ --app-bg: #111; }} {body}")), url("https://a.b/body.png"));
      assert_eq!(wallpaper(&format!(":root {{ --background-image: none; }} {app}{body}")), None);
      assert_eq!(
         wallpaper(":root { --pic: url(https://a.b/v.png); } html { background-image: var(--pic); }"),
         url("https://a.b/v.png")
      );
      assert_eq!(wallpaper("body { background: #000; }"), None);
      let reset = "body { background: url(https://a.b/x.png); background-image: none; }";
      assert_eq!(wallpaper(reset), None, "taken back in its own block");
      let kept = "body { background: url(https://a.b/x.png) !important; background-image: none; }";
      assert_eq!(wallpaper(kept), url("https://a.b/x.png"), "a plain reset yields to it");
      let taken = kept.replace("none;", "none !important;");
      assert_eq!(wallpaper(&taken), None);
      let holder = "#app-mount { background: transparent; }";
      assert_eq!(wallpaper(&format!("{body} {holder}")), url("https://a.b/body.png"));
      assert_eq!(wallpaper(".card { background: url(https://a.b/card.png); }"), None);
   }

   #[test]
   fn reads_an_https_wallpaper_only() {
      let found = parse_wallpaper(&vars(&[
         ("--background-image", "url(https://clearvision.github.io/images/sapphire.jpg)"),
         ("--background-filter", "blur(8px) brightness(80%) saturate(1.5)"),
         ("--background-position", "top right"),
         ("--background-size", "cover"),
      ]))
      .unwrap();
      assert_eq!(found.url, "https://clearvision.github.io/images/sapphire.jpg");
      assert_eq!(found.filter, WallpaperFilter {
         blur:       8.0,
         brightness: 0.8,
         saturate:   1.5,
      });
      assert_eq!(found.position, [1.0, 0.0]);
      assert_eq!(found.size, WallpaperSize::Cover);
      let quoted = parse_wallpaper(&vars(&[("--background-image", "url('https://a.b/c.png')")]));
      assert_eq!(quoted.unwrap().url, "https://a.b/c.png");
      for refused in [
         "url(http://a.b/c.png)",
         "url(data:image/png;base64,AAAA)",
         "url(file:///c/x.png)",
         "none",
         "url(https://)",
      ] {
         assert!(parse_wallpaper(&vars(&[("--background-image", refused)])).is_none(), "{refused}");
      }
   }

   #[test]
   fn leaves_calc_filters_at_their_defaults() {
      let filter = parse_filter("saturate(calc(var(--saturation-factor, 1) * 1))");
      assert_eq!(filter, WallpaperFilter::default());
      assert_eq!(parse_filter("brightness(250)").brightness, 10.0);
      assert_eq!(parse_filter("blur(2em)").blur, 0.0);
      assert_eq!(parse_position("25% 75%"), [0.25, 0.75]);
      assert_eq!(parse_position("bottom"), [0.5, 1.0]);
      assert_eq!(parse_position("10px 20px"), [0.5, 0.5]);
   }

   #[test]
   fn reads_font_lists_past_generic_and_discord_families() {
      let fonts = parse_fonts(&vars(&[
         ("--main-font", "\"gg sans\", \"Helvetica Neue\", Helvetica, Arial, sans-serif"),
         (
            "--code-font",
            "Consolas, \"gg mono\", \"Liberation Mono\", Menlo, Courier, monospace",
         ),
      ]));
      assert_eq!(fonts.main, Vec::<String>::new());
      assert_eq!(fonts.code, ["Consolas", "Liberation Mono", "Menlo", "Courier"]);
      assert!(parse_fonts(&vars(&[("--main-font", "var(--x)")])).is_empty());
   }
}
