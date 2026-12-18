//! `data:` URIs inside a theme, decoded once at parse time.
//!
//! Themes like `AntiPops` and `SnepVision` inline their wallpaper, home icon
//! and cursors as `url("data:image/svg+xml,...")` or base64 `WebP` that runs to
//! megabytes. Each one is cut out of the stylesheet before parsing, decoded
//! into a [`DataImage`] and replaced by `url(sunbird-data:<key>)`, so custom
//! property resolution only ever moves a short key around. The host draws the
//! bytes; nothing here rasterizes them.

use std::{
   collections::BTreeMap,
   fmt,
   sync::Arc,
};

use base64::{
   Engine as _,
   alphabet,
   engine::{
      DecodePaddingMode,
      GeneralPurpose,
      GeneralPurposeConfig,
   },
};

/// The scheme a cut-out `data:` URI is replaced with.
pub const DATA_SCHEME: &str = "sunbird-data:";
/// The largest decoded `data:` payload kept. Bigger ones become `none`.
pub const MAX_DATA_BYTES: usize = 32 << 20;
/// The most `data:` URIs taken from one stylesheet.
const MAX_DATA_URIS: usize = 512;
/// The longest `https` image URL kept.
const MAX_URL_LEN: usize = 2048;

/// Standard and URL-safe alphabets both show up in themes, padded or not.
const B64: GeneralPurpose = GeneralPurpose::new(
   &alphabet::STANDARD,
   GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);
const B64_URL: GeneralPurpose = GeneralPurpose::new(
   &alphabet::URL_SAFE,
   GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// What the payload holds, from its bytes first and its MIME type second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageKind {
   Svg,
   Png,
   Jpeg,
   Webp,
   Gif,
   Avif,
   /// A font file (`font/woff2`, `font/ttf`, ...) used by `@font-face`.
   Font,
   Other,
}

impl ImageKind {
   /// Whether it is a raster or vector picture a backdrop can draw.
   #[must_use]
   pub const fn is_image(self) -> bool {
      !matches!(self, Self::Font | Self::Other)
   }
}

/// One decoded `data:` URI.
#[derive(Clone, PartialEq, Eq)]
pub struct DataImage {
   /// Lowercased MIME type without parameters, `text/plain` when missing.
   pub mime:     String,
   pub kind:     ImageKind,
   pub bytes:    Vec<u8>,
   /// Pixel size read from the header (or an SVG's `width`/`height`, else
   /// its `viewBox`), when it states one.
   pub size:     Option<(u32, u32)>,
   /// An animated `WebP` or a `GIF` with more than one frame.
   pub animated: bool,
}

impl fmt::Debug for DataImage {
   fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
      f.debug_struct("DataImage")
         .field("mime", &self.mime)
         .field("kind", &self.kind)
         .field("bytes", &self.bytes.len())
         .field("size", &self.size)
         .field("animated", &self.animated)
         .finish()
   }
}

/// A picture a custom property points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeImage {
   /// An `https` URL the host downloads.
   Url(String),
   /// Bytes the theme carried inline.
   Data(Arc<DataImage>),
}

/// Decoded images by the key their `sunbird-data:` URL names.
pub type ImageTable = BTreeMap<String, Arc<DataImage>>;

const fn hex_value(b: u8) -> Option<u8> {
   match b {
      b'0'..=b'9' => Some(b - b'0'),
      b'a'..=b'f' => Some(b - b'a' + 10),
      b'A'..=b'F' => Some(b - b'A' + 10),
      _ => None,
   }
}

/// Decodes `%XX` escapes; a stray `%` stays as it is.
fn percent_decode(text: &str) -> Vec<u8> {
   let bytes = text.as_bytes();
   let mut out = Vec::with_capacity(bytes.len());
   let mut i = 0;
   while i < bytes.len() {
      if bytes[i] == b'%'
         && i + 2 < bytes.len()
         && let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2]))
      {
         out.push(hi << 4 | lo);
         i += 3;
         continue;
      }
      out.push(bytes[i]);
      i += 1;
   }
   out
}

/// Drops CSS escapes (`\` before a line break or a character) that a quoted
/// CSS string may hold.
fn css_unescape(text: &str) -> std::borrow::Cow<'_, str> {
   if !text.contains('\\') {
      return std::borrow::Cow::Borrowed(text);
   }
   let mut out = String::with_capacity(text.len());
   let mut chars = text.chars().peekable();
   while let Some(c) = chars.next() {
      if c != '\\' {
         out.push(c);
         continue;
      }
      match chars.next() {
         Some('\n') | None => {},
         Some('\r') => {
            if chars.peek() == Some(&'\n') {
               chars.next();
            }
         },
         Some(next) => out.push(next),
      }
   }
   std::borrow::Cow::Owned(out)
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
   Some(u32::from(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

fn le16(b: &[u8], at: usize) -> Option<u32> {
   Some(u32::from(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

fn le24(b: &[u8], at: usize) -> Option<u32> {
   let s = b.get(at..at + 3)?;
   Some(u32::from(s[0]) | u32::from(s[1]) << 8 | u32::from(s[2]) << 16)
}

fn png_size(b: &[u8]) -> Option<(u32, u32)> {
   let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
   let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
   Some((w, h))
}

fn gif_info(b: &[u8]) -> (Option<(u32, u32)>, bool) {
   let size = le16(b, 6).zip(le16(b, 8));
   // More than one image descriptor after a graphic control block is
   // animation; counting `0x21 0xF9` blocks is enough to tell.
   let controls = b.windows(2).filter(|w| w == &[0x21, 0xF9]).take(2).count();
   (size, controls > 1)
}

fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
   let mut i = 2;
   while i + 9 < b.len() {
      if b[i] != 0xFF {
         i += 1;
         continue;
      }
      let marker = b[i + 1];
      if marker == 0xFF {
         i += 1;
         continue;
      }
      let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
      if is_sof {
         let h = be16(b, i + 5)?;
         let w = be16(b, i + 7)?;
         return Some((w, h));
      }
      if matches!(marker, 0xD0..=0xD9 | 0x01) {
         i += 2;
         continue;
      }
      i += 2 + usize::try_from(be16(b, i + 2)?).ok()?;
   }
   None
}

fn webp_info(b: &[u8]) -> (Option<(u32, u32)>, bool) {
   let chunk = b.get(12..16).unwrap_or_default();
   match chunk {
      b"VP8X" => {
         let animated = b.get(20).is_some_and(|flags| flags & 0x02 != 0);
         let size = le24(b, 24)
            .zip(le24(b, 27))
            .map(|(w, h)| (w + 1, h + 1));
         (size, animated)
      },
      b"VP8L" => {
         let size = b.get(21..25).map(|s| {
            let bits = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
            ((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1)
         });
         (size, false)
      },
      b"VP8 " => {
         let size = le16(b, 26)
            .zip(le16(b, 28))
            .map(|(w, h)| (w & 0x3FFF, h & 0x3FFF));
         (size, false)
      },
      _ => (None, false),
   }
}

/// The value of attribute `name` on the root `<svg>` tag.
fn svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
   let mut from = 0;
   while let Some(at) = tag[from..].find(name) {
      let start = from + at;
      from = start + name.len();
      let before_ok = tag[..start]
         .chars()
         .next_back()
         .is_some_and(char::is_whitespace);
      let rest = tag[from..].trim_start();
      let Some(rest) = rest.strip_prefix('=') else {
         continue;
      };
      if !before_ok {
         continue;
      }
      let rest = rest.trim_start();
      let quote = rest.chars().next()?;
      if quote != '"' && quote != '\'' {
         continue;
      }
      let body = &rest[1..];
      return body.find(quote).map(|end| &body[..end]);
   }
   None
}

fn svg_length(value: &str) -> Option<f32> {
   let value = value.trim();
   let number = value.strip_suffix("px").unwrap_or(value);
   number
      .parse::<f32>()
      .ok()
      .filter(|v| v.is_finite() && *v > 0.0)
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
const fn round_px(v: f32) -> u32 {
   v.round().clamp(1.0, 65_535.0) as u32
}

fn svg_size(b: &[u8]) -> Option<(u32, u32)> {
   let text = std::str::from_utf8(b).ok()?;
   let start = text.find("<svg")?;
   let end = start + text[start..].find('>')?;
   let tag = &text[start..end];
   let width = svg_attr(tag, "width").and_then(svg_length);
   let height = svg_attr(tag, "height").and_then(svg_length);
   if let (Some(w), Some(h)) = (width, height) {
      return Some((round_px(w), round_px(h)));
   }
   let view: Vec<f32> = svg_attr(tag, "viewBox")?
      .split([' ', ',', '\t', '\n'])
      .filter(|part| !part.is_empty())
      .filter_map(|part| part.parse().ok())
      .collect();
   match view.as_slice() {
      [_, _, w, h] if *w > 0.0 && *h > 0.0 => Some((round_px(*w), round_px(*h))),
      _ => None,
   }
}

fn sniff(mime: &str, bytes: &[u8]) -> ImageKind {
   if bytes.starts_with(b"\x89PNG\r\n\x1A\n") {
      return ImageKind::Png;
   }
   if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
      return ImageKind::Jpeg;
   }
   if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
      return ImageKind::Webp;
   }
   if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
      return ImageKind::Gif;
   }
   if bytes.get(4..12) == Some(b"ftypavif") {
      return ImageKind::Avif;
   }
   if bytes.starts_with(b"wOF2")
      || bytes.starts_with(b"wOFF")
      || bytes.starts_with(&[0, 1, 0, 0])
      || bytes.starts_with(b"OTTO")
   {
      return ImageKind::Font;
   }
   match mime {
      "image/svg+xml" => ImageKind::Svg,
      "image/png" => ImageKind::Png,
      "image/jpeg" | "image/jpg" => ImageKind::Jpeg,
      "image/webp" => ImageKind::Webp,
      "image/gif" => ImageKind::Gif,
      "image/avif" => ImageKind::Avif,
      m if m.starts_with("font/") || m.contains("font") => ImageKind::Font,
      _ if bytes.trim_ascii_start().starts_with(b"<svg")
         || bytes.trim_ascii_start().starts_with(b"<?xml") =>
      {
         ImageKind::Svg
      },
      _ => ImageKind::Other,
   }
}

/// Decodes the text after `data:` (header, comma, payload), or `None` when
/// it is malformed or larger than [`MAX_DATA_BYTES`].
#[must_use]
pub fn decode_data_uri(after_scheme: &str) -> Option<DataImage> {
   let comma = after_scheme.find(',')?;
   let header = &after_scheme[..comma];
   let payload = &after_scheme[comma + 1..];
   let mut parts = header.split(';').map(str::trim);
   let mime = parts
      .next()
      .filter(|m| !m.is_empty())
      .unwrap_or("text/plain")
      .to_ascii_lowercase();
   let base64 = parts.any(|p| p.eq_ignore_ascii_case("base64"));
   let bytes = if base64 {
      let clean: String = percent_decode(payload)
         .into_iter()
         .filter(|b| !b.is_ascii_whitespace())
         .map(char::from)
         .collect();
      if clean.len() / 4 * 3 > MAX_DATA_BYTES {
         return None;
      }
      B64.decode(clean.as_bytes())
         .or_else(|_| B64_URL.decode(clean.as_bytes()))
         .ok()?
   } else {
      if payload.len() > MAX_DATA_BYTES {
         return None;
      }
      percent_decode(payload)
   };
   if bytes.is_empty() || bytes.len() > MAX_DATA_BYTES {
      return None;
   }
   let kind = sniff(&mime, &bytes);
   let (size, animated) = match kind {
      ImageKind::Png => (png_size(&bytes), bytes.windows(4).any(|w| w == b"acTL")),
      ImageKind::Jpeg => (jpeg_size(&bytes), false),
      ImageKind::Webp => webp_info(&bytes),
      ImageKind::Gif => gif_info(&bytes),
      ImageKind::Svg => (svg_size(&bytes), false),
      _ => (None, false),
   };
   Some(DataImage {
      mime,
      kind,
      bytes,
      size,
      animated,
   })
}

/// FNV-1a over the MIME type and bytes, so the same picture used twice (or
/// by a merged quick-css) shares one key.
fn key_of(image: &DataImage) -> String {
   let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
   for &b in image.mime.as_bytes().iter().chain(std::iter::once(&0u8)).chain(&image.bytes) {
      hash ^= u64::from(b);
      hash = hash.wrapping_mul(0x0100_0000_01B3);
   }
   format!("{hash:016x}")
}

/// Where the `url(` at `open` (index of `u`) ends and what it holds:
/// `(end exclusive, inner text, quoted)`.
fn url_call(css: &str, open: usize) -> Option<(usize, &str)> {
   let bytes = css.as_bytes();
   let mut i = open + 4;
   while i < bytes.len() && bytes[i].is_ascii_whitespace() {
      i += 1;
   }
   let quote = match bytes.get(i) {
      Some(&q @ (b'"' | b'\'')) => Some(q),
      _ => None,
   };
   if let Some(q) = quote {
      let start = i + 1;
      let mut j = start;
      while j < bytes.len() {
         match bytes[j] {
            b'\\' => j += 2,
            b if b == q => break,
            _ => j += 1,
         }
      }
      if j >= bytes.len() {
         return None;
      }
      let inner = &css[start..j];
      let mut k = j + 1;
      while k < bytes.len() && bytes[k].is_ascii_whitespace() {
         k += 1;
      }
      (bytes.get(k) == Some(&b')')).then_some((k + 1, inner))
   } else {
      let close = i + css[i..].find(')')?;
      Some((close + 1, css[i..close].trim()))
   }
}

/// Cuts every `url(data:...)` out of `css`, returning the stylesheet with
/// `url(sunbird-data:<key>)` in their place and the decoded payloads. A
/// payload that does not decode becomes `none`.
#[must_use]
pub fn extract(css: &str) -> (String, ImageTable) {
   let mut table = ImageTable::new();
   if !css.contains("data:") {
      return (css.to_owned(), table);
   }
   let mut out = String::with_capacity(css.len().min(1 << 20));
   let lower_bytes = css.as_bytes();
   let mut copied = 0;
   let mut search = 0;
   let mut taken = 0usize;
   while let Some(found) = find_url_open(lower_bytes, search) {
      search = found + 4;
      let Some((end, inner)) = url_call(css, found) else {
         continue;
      };
      let unescaped = css_unescape(inner);
      let trimmed = unescaped.trim();
      let Some(after) = trimmed
         .get(..5)
         .filter(|scheme| scheme.eq_ignore_ascii_case("data:"))
         .map(|_| &trimmed[5..])
      else {
         continue;
      };
      out.push_str(&css[copied..found]);
      let decoded = (taken < MAX_DATA_URIS)
         .then(|| decode_data_uri(after))
         .flatten();
      if let Some(image) = decoded {
         taken += 1;
         let key = key_of(&image);
         out.push_str("url(");
         out.push_str(DATA_SCHEME);
         out.push_str(&key);
         out.push(')');
         table.entry(key).or_insert_with(|| Arc::new(image));
      } else {
         out.push_str("none");
      }
      copied = end;
      search = end;
   }
   out.push_str(&css[copied..]);
   (out, table)
}

fn find_url_open(bytes: &[u8], from: usize) -> Option<usize> {
   let mut i = from;
   while i + 4 <= bytes.len() {
      if bytes[i..i + 4].eq_ignore_ascii_case(b"url(")
         && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'-' | b'_')))
      {
         return Some(i);
      }
      i += 1;
   }
   None
}

/// The picture a resolved custom property value names: the first `url()` in
/// it, `https` or a cut-out `data:` key found in `table`.
#[must_use]
pub fn first_image(value: &str, table: &ImageTable) -> Option<ThemeImage> {
   let bytes = value.as_bytes();
   let mut search = 0;
   while let Some(open) = find_url_open(bytes, search) {
      search = open + 4;
      let Some((_, inner)) = url_call(value, open) else {
         continue;
      };
      let inner = inner.trim();
      if let Some(key) = inner.strip_prefix(DATA_SCHEME) {
         if let Some(image) = table.get(key) {
            return Some(ThemeImage::Data(Arc::clone(image)));
         }
         continue;
      }
      let https = inner
         .get(..8)
         .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
         && inner.len() > 8
         && inner.len() <= MAX_URL_LEN
         && !inner.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\''));
      if https {
         return Some(ThemeImage::Url(inner.to_owned()));
      }
   }
   None
}

/// Every resolved custom property holding a picture, by name: wallpaper,
/// `--home-icon`, cursors, popout and modal images.
#[must_use]
pub fn images_by_var(
   vars: &BTreeMap<String, String>,
   table: &ImageTable,
) -> BTreeMap<String, ThemeImage> {
   vars
      .iter()
      .filter(|(_, value)| value.len() < 4096 && value.to_ascii_lowercase().contains("url("))
      .filter_map(|(name, value)| first_image(value, table).map(|image| (name.clone(), image)))
      .collect()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn cuts_quoted_svg_and_base64_webp_out() {
      let css = concat!(
         ":root { --a: url(\"data:image/svg+xml,%3Csvg xmlns=%27http://www.w3.org/2000/svg%27 ",
         "viewBox=%270 0 1920 1080%27%3E%3C/svg%3E\"); ",
         "--b: url('data:image/webp;base64,UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==');",
         " --c: url(https://example.com/x.png); }"
      );
      let (out, table) = extract(css);
      assert_eq!(table.len(), 2);
      assert!(!out.contains("base64") && !out.contains("(\"data:"), "{out}");
      assert!(out.contains("--c: url(https://example.com/x.png)"));
      let svg = table
         .values()
         .find(|i| i.kind == ImageKind::Svg)
         .unwrap();
      assert_eq!(svg.size, Some((1920, 1080)));
      let webp = table
         .values()
         .find(|i| i.kind == ImageKind::Webp)
         .unwrap();
      assert_eq!(webp.size, Some((1, 1)));
      let vars = BTreeMap::from([("--a".to_owned(), out[out.find("url(").unwrap()..].to_owned())]);
      assert!(matches!(
         images_by_var(&vars, &table).get("--a"),
         Some(ThemeImage::Data(_))
      ));
   }

   #[test]
   fn bad_payloads_become_none() {
      let (out, table) = extract(":root{--a:url(data:image/png;base64,@@@@)}");
      assert!(table.is_empty());
      assert_eq!(out, ":root{--a:none}");
   }
}
