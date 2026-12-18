//! `.theme.css` metadata, selector-scoped custom properties, and recursive
//! `var(--name, fallback)` resolution.

use std::collections::{
   BTreeMap,
   HashSet,
};

use serde::{
   Deserialize,
   Serialize,
};

use crate::params::{
   self,
   Param,
};

/// Whether a theme or block targets Discord's dark or light mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
   Dark,
   Light,
}

/// Header metadata extracted from leading `/* ... */` comments in `.theme.css`
/// or from a JSON manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeMeta {
   #[serde(default)]
   pub name:        String,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub description: Option<String>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub author:      Option<String>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub version:     Option<String>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub source:      Option<String>,
   /// Its `@website` tag.
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub website:     Option<String>,
   /// Its `@invite` tag: a Discord invite code or link.
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub invite:      Option<String>,
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub mode:        Option<ThemeMode>,
   /// The settings its `@param` tags give.
   #[serde(default, skip_serializing_if = "Vec::is_empty")]
   pub params:      Vec<Param>,
}

/// Raw custom properties extracted from a `.theme.css` stylesheet, split by
/// `:root` vs `.theme-dark` vs `.theme-light` selector blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedCss {
   pub meta:       ThemeMeta,
   pub root:       BTreeMap<String, String>,
   pub dark:       BTreeMap<String, String>,
   pub light:      BTreeMap<String, String>,
   /// Its `@font-face` rules, nested ones and imported sheets' included.
   pub font_faces: Vec<FontFace>,
   /// Whether it holds an `@container ... style()` query, which needs the
   /// custom properties to evaluate.
   style_queries:  bool,
}

/// One `@font-face` rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontFace {
   pub family:        String,
   /// Every `url()` in its `src`, in order, unfiltered.
   pub sources:       Vec<String>,
   pub weight:        Option<String>,
   pub style:         Option<String>,
   pub unicode_range: Option<String>,
}

/// The most `@font-face` rules kept from one sheet; Google Fonts emits one
/// per weight, style and script subset.
const MAX_FONT_FACES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
   Both,
   Dark,
   /// Only `.theme-darker` / `.theme-midnight`: read into the dark block,
   /// but never over what a plain `.theme-dark` block set, since the native
   /// client has a single dark mode and themes order those blocks freely.
   DarkVariant,
   Light,
}

/// Returns whether a single simple selector token is a global/root or Discord
/// theme scope token (rejecting component selectors like `.sidebar`).
fn is_global_token(token: &str) -> bool {
   matches!(
      token,
      ":root"
         | "html"
         | "body"
         | "*"
         | "#app-mount"
         | ".theme-dark"
         | ".theme-light"
         | ".theme-darker"
         | ".theme-midnight"
         | ".visual-refresh"
         | ".app-focused"
   )
}

/// How deep `:is()` / `:where()` may nest before a selector is ignored.
const MAX_SELECTOR_DEPTH: usize = 4;

/// Splits `s` on top-level occurrences of `split`, keeping quoted text and
/// parenthesized groups such as `:is(a, b)` whole.
fn split_top_level(s: &str, split: impl Fn(u8) -> bool) -> Vec<&str> {
   let bytes = s.as_bytes();
   let mut parts = Vec::new();
   let mut depth = 0usize;
   let mut quote: Option<u8> = None;
   let mut start = 0;
   let mut i = 0;
   while i < bytes.len() {
      let b = bytes[i];
      if let Some(q) = quote {
         if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
         }
         if b == q {
            quote = None;
         }
      } else {
         match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && split(b) => {
               parts.push(&s[start..i]);
               start = i + 1;
            },
            _ => {},
         }
      }
      i += 1;
   }
   parts.push(&s[start..]);
   parts
}

/// Classifies one compound selector (`:root.theme-dark`, `html`,
/// `:is(.theme-dark, .theme-light .theme-dark)`), or returns `None` if any of
/// its simple tokens targets a component.
fn classify_compound(compound: &str, depth: usize) -> Option<Scope> {
   let bytes = compound.as_bytes();
   let mut has_dark = false;
   let mut has_variant = false;
   let mut has_light = false;
   let mut start = 0usize;
   let mut paren = 0usize;
   let mut tokens = Vec::new();
   for (i, &b) in bytes.iter().enumerate() {
      match b {
         b'(' => paren += 1,
         b')' => paren = paren.saturating_sub(1),
         // `::` pseudo-elements stay one token.
         b'.' | b'#' | b':'
            if paren == 0 && i > start && !(b == b':' && bytes[i - 1] == b':' && i - 1 == start) =>
         {
            tokens.push(&compound[start..i]);
            start = i;
         },
         _ => {},
      }
   }
   if paren != 0 {
      return None;
   }
   tokens.push(&compound[start..]);
   for tok in tokens {
      let lower = tok.to_ascii_lowercase();
      let inner = lower
         .strip_prefix(":is(")
         .or_else(|| lower.strip_prefix(":where("))
         .or_else(|| lower.strip_prefix(":matches("))
         .and_then(|rest| rest.strip_suffix(')'));
      // `.theme-dark:not(.custom-user-profile-theme)` still scopes to dark.
      if lower.starts_with(":not(") && lower.ends_with(')') {
         continue;
      }
      if let Some(inner) = inner {
         match classify_list(inner, depth + 1)? {
            Scope::Dark => has_dark = true,
            Scope::DarkVariant => has_variant = true,
            Scope::Light => has_light = true,
            Scope::Both => {},
         }
         continue;
      }
      if !is_global_token(&lower) {
         return None;
      }
      has_dark |= lower == ".theme-dark";
      has_variant |= matches!(lower.as_str(), ".theme-darker" | ".theme-midnight");
      has_light |= lower == ".theme-light";
   }
   Some(match (has_dark, has_variant, has_light) {
      (true, _, false) => Scope::Dark,
      (false, true, false) => Scope::DarkVariant,
      (false, false, true) => Scope::Light,
      _ => Scope::Both,
   })
}

/// Classifies a single complex selector (no top-level commas). Descendant
/// chains of global wrappers are allowed (`html body.theme-dark`); the
/// innermost theme class decides the scope, so `.theme-light .theme-dark`
/// (a dark island inside light mode) is dark. Sibling and child combinators
/// target components and are rejected.
fn classify_single_selector(selector: &str, depth: usize) -> Option<Scope> {
   let trimmed = selector.trim();
   if trimmed.is_empty() || depth > MAX_SELECTOR_DEPTH {
      return None;
   }
   let mut scope = Scope::Both;
   let mut any_token = false;
   for part in split_top_level(trimmed, |b| b.is_ascii_whitespace()) {
      if part.is_empty() {
         continue;
      }
      if part.contains(['>', '+', '~']) && !part.contains('(') {
         return None;
      }
      match classify_compound(part, depth)? {
         Scope::Both => {},
         inner => scope = inner,
      }
      any_token = true;
   }
   any_token.then_some(scope)
}

/// Unions the scopes of every global/theme selector in a top-level
/// comma-separated list, skipping component-only entries.
fn classify_list(selector_list: &str, depth: usize) -> Option<Scope> {
   if depth > MAX_SELECTOR_DEPTH {
      return None;
   }
   let mut want_dark = false;
   let mut want_variant = false;
   let mut want_light = false;
   for part in split_top_level(selector_list, |b| b == b',') {
      match classify_single_selector(part, depth) {
         Some(Scope::Both) => {
            want_dark = true;
            want_light = true;
         },
         Some(Scope::Dark) => want_dark = true,
         Some(Scope::DarkVariant) => want_variant = true,
         Some(Scope::Light) => want_light = true,
         None => {},
      }
   }
   match (want_dark, want_variant, want_light) {
      (true, _, true) | (_, true, true) => Some(Scope::Both),
      (true, _, false) => Some(Scope::Dark),
      (false, true, false) => Some(Scope::DarkVariant),
      (false, false, true) => Some(Scope::Light),
      (false, false, false) => None,
   }
}

/// Classifies a comma-separated selector list by unioning the scopes of all
/// global/theme selectors in the list (skipping component-only rules).
/// `:is()`, `:where()` and `:matches()` are unwrapped.
fn classify_selector(selector_list: &str) -> Option<Scope> {
   classify_list(selector_list, 0)
}
/// Strips `/* ... */` comments while reading `@name`, `@description`,
/// `@author`, `@version`, `@source`, `@website`, `@invite`, `@mode` and
/// `@param` tags.
fn strip_comments_and_meta(css: &str) -> (String, ThemeMeta) {
   let mut clean = String::with_capacity(css.len());
   let mut meta = ThemeMeta::default();
   let mut rest = css;
   while let Some(start) = rest.find("/*") {
      clean.push_str(&rest[..start]);
      let Some(len) = rest[start + 2..].find("*/") else {
         return (clean, meta);
      };
      let comment = &rest[start + 2..start + 2 + len];
      for raw_line in comment.lines() {
         let line = raw_line.trim().trim_start_matches('*').trim();
         let Some(tagged) = line.strip_prefix('@') else {
            continue;
         };
         let (tag, value) = tagged
            .split_once(|c: char| c.is_ascii_whitespace())
            .unwrap_or((tagged, ""));
         let value = value.trim();
         if value.is_empty() {
            continue;
         }
         match tag.to_ascii_lowercase().as_str() {
            "name" if meta.name.is_empty() => value.clone_into(&mut meta.name),
            "description" if meta.description.is_none() => {
               meta.description = Some(value.to_owned());
            },
            "author" if meta.author.is_none() => meta.author = Some(value.to_owned()),
            "version" if meta.version.is_none() => meta.version = Some(value.to_owned()),
            "website" => {
               if meta.website.is_none() {
                  meta.website = Some(value.to_owned());
               }
               if meta.source.is_none() {
                  meta.source = Some(value.to_owned());
               }
            },
            "source" if meta.source.is_none() => meta.source = Some(value.to_owned()),
            "invite" if meta.invite.is_none() => meta.invite = Some(value.to_owned()),
            "mode" if meta.mode.is_none() => {
               meta.mode = match value.to_ascii_lowercase().as_str() {
                  "dark" => Some(ThemeMode::Dark),
                  "light" => Some(ThemeMode::Light),
                  _ => None,
               };
            },
            "param" => {
               if let Some(param) = params::parse(value) {
                  params::push(&mut meta.params, param);
               }
            },
            _ => {},
         }
      }
      rest = &rest[start + 2 + len + 2..];
   }
   clean.push_str(rest);
   (clean, meta)
}

/// Extracts `--name: value` declarations from a single declaration block body.
fn parse_declarations(body: &str, out: &mut BTreeMap<String, String>) {
   for_each_declaration(body, |name, value| {
      if !name.starts_with("--") {
         return;
      }
      let val = strip_important(value);
      if !val.is_empty() {
         out.insert(name.to_ascii_lowercase(), val.to_owned());
      }
   });
}

/// Calls `found(name, value)` for each `name: value` declaration in a block
/// body, names trimmed and values raw.
fn for_each_declaration(body: &str, mut found: impl FnMut(&str, &str)) {
   let mut pos = 0;
   let bytes = body.as_bytes();
   while pos < bytes.len() {
      // Skip whitespace and semicolons.
      while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'\r' | b'\n' | b';') {
         pos += 1;
      }
      if pos >= bytes.len() {
         break;
      }
      // Scan to the end of this declaration, honoring quotes and parentheses so
      // `url("data:image/png;base64,...")` does not split on `;`.
      let start = pos;
      let mut paren = 0usize;
      let mut quote: Option<u8> = None;
      let mut colon = None;
      while pos < bytes.len() {
         let b = bytes[pos];
         if let Some(q) = quote {
            if b == b'\\' && pos + 1 < bytes.len() {
               pos += 2;
               continue;
            }
            if b == q {
               quote = None;
            }
         } else {
            match b {
               b'"' | b'\'' => quote = Some(b),
               b'(' => paren += 1,
               b')' => paren = paren.saturating_sub(1),
               b':' if paren == 0 && colon.is_none() => colon = Some(pos),
               b';' if paren == 0 => break,
               _ => {},
            }
         }
         pos += 1;
      }
      let end = pos;
      if pos < bytes.len() && bytes[pos] == b';' {
         pos += 1;
      }
      let Some(colon) = colon else {
         continue;
      };
      let name = body[start..colon].trim();
      if name.is_empty() || name.contains([' ', '\t', '\r', '\n', '{', '}', '(', ')']) {
         continue;
      }
      found(name, body[colon + 1..end].trim());
   }
}

/// Strips a trailing `!important` token only when it appears outside quotes at
/// the end of `value`.
fn strip_important(value: &str) -> &str {
   let trimmed = value.trim();
   let bytes = trimmed.as_bytes();
   let mut quote: Option<u8> = None;
   let mut last_bang = None;
   let mut i = 0;
   while i < bytes.len() {
      let b = bytes[i];
      if let Some(q) = quote {
         if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
         }
         if b == q {
            quote = None;
         }
      } else if b == b'"' || b == b'\'' {
         quote = Some(b);
      } else if b == b'!' {
         last_bang = Some(i);
      }
      i += 1;
   }
   if let Some(bang) = last_bang {
      let tail = trimmed[bang + 1..].trim();
      if tail.eq_ignore_ascii_case("important") {
         return trimmed[..bang].trim();
      }
   }
   trimmed
}

fn classify_media(selector: &str) -> Option<Scope> {
   let lower = selector.to_ascii_lowercase();
   let rest = lower.strip_prefix("@media")?;
   if !rest.contains("prefers-color-scheme") {
      return None;
   }
   let wants_dark = rest.contains("dark");
   let wants_light = rest.contains("light");
   match (wants_dark, wants_light) {
      (true, false) => Some(Scope::Dark),
      (false, true) => Some(Scope::Light),
      _ => None,
   }
}

const MAX_MEDIA_DEPTH: usize = 8;

/// Whether `css` declares a `@shader background` block outside comments.
/// Strings and nested blocks aren't told apart, which only matters for a
/// sheet quoting that text.
#[must_use]
pub fn has_background_shader(css: &str) -> bool {
   let (clean, _) = strip_comments_and_meta(css);
   clean.match_indices("@shader").any(|(at, rule)| {
      let rest = &clean[at + rule.len()..];
      let name = rest.trim_start();
      name.len() < rest.len()
         && name
            .strip_prefix("background")
            .is_some_and(|after| after.starts_with(|c: char| c.is_ascii_whitespace() || c == '{'))
   })
}

/// Reads only `css`'s header metadata.
#[must_use]
pub fn parse_meta(css: &str) -> ThemeMeta {
   strip_comments_and_meta(css).1
}

/// Parses `.theme.css` into header metadata and scoped custom property maps.
#[must_use]
pub fn parse_css(css: &str) -> ParsedCss {
   let (clean, meta) = strip_comments_and_meta(css);
   let mut parsed = ParsedCss {
      meta,
      ..ParsedCss::default()
   };
   let found_block = parse_blocks(&clean, 0, None, None, &mut parsed);

   // Support bare `--var: val;` quick-css snippets without a selector block.
   if !found_block {
      parse_declarations(&clean, &mut parsed.root);
   }

   // `@container ... style(--colors: on)` rules (midnight and system24 keep
   // their whole Discord mapping behind one) read the first pass's values,
   // then the sheet is read again in order with the matching ones applied.
   if parsed.style_queries {
      let mut known = parsed.root.clone();
      known.extend(parsed.dark.iter().map(|(k, v)| (k.clone(), v.clone())));
      let mut second = ParsedCss {
         meta: std::mem::take(&mut parsed.meta),
         ..ParsedCss::default()
      };
      parse_blocks(&clean, 0, None, Some(&known), &mut second);
      second.style_queries = true;
      return second;
   }

   parsed
}

/// Whether `@container` prelude `prelude` holds and the body applies: a plain
/// size query never matches the client, a `style()` query is evaluated
/// against `known` and needs every `and`-joined test to hold.
fn container_matches(prelude: &str, known: &BTreeMap<String, String>) -> bool {
   let lower = prelude.to_ascii_lowercase();
   if lower.contains(" or ") || lower.contains("not ") || !lower.contains("style(") {
      return false;
   }
   let mut rest = lower.as_str();
   let mut tested = false;
   while let Some(at) = rest.find("style(") {
      let after = &rest[at + 6..];
      let Some(close) = after.find(')') else {
         return false;
      };
      let test = &after[..close];
      rest = &after[close + 1..];
      let Some((name, want)) = test.split_once(':') else {
         return false;
      };
      let have = known
         .get(name.trim())
         .map(|value| value.trim().trim_matches(['"', '\'']).to_ascii_lowercase());
      if have.as_deref() != Some(want.trim().trim_matches(['"', '\''])) {
         return false;
      }
      tested = true;
   }
   tested
}

/// Reads one `@font-face` body.
fn parse_font_face(body: &str) -> Option<FontFace> {
   let mut face = FontFace::default();
   for_each_declaration(body, |name, value| {
      match name.to_ascii_lowercase().as_str() {
         "font-family" => {
            value.trim().trim_matches(['"', '\'']).trim().clone_into(&mut face.family);
         },
         "src" => {
            let mut rest = value;
            while let Some(at) = rest.to_ascii_lowercase().find("url(") {
               let after = &rest[at + 4..];
               let Some(close) = after.find(')') else {
                  break;
               };
               let url = after[..close].trim().trim_matches(['"', '\'']).trim();
               if !url.is_empty() && face.sources.len() < 8 {
                  face.sources.push(url.to_owned());
               }
               rest = &after[close + 1..];
            }
         },
         "font-weight" => face.weight = Some(value.trim().to_owned()),
         "font-style" => face.style = Some(value.trim().to_owned()),
         "unicode-range" => face.unicode_range = Some(value.trim().to_owned()),
         _ => {},
      }
   });
   let ok = !face.family.is_empty()
      && face.family.len() <= 128
      && !face.family.chars().any(char::is_control)
      && !face.sources.is_empty();
   ok.then_some(face)
}

/// From `pos`, where the next selector starts and the `{` that ends it (or
/// the end of `bytes`).
const fn selector_span(bytes: &[u8], mut pos: usize) -> (usize, usize) {
   let mut sel_start = pos;
   let mut paren = 0usize;
   let mut quote: Option<u8> = None;
   while pos < bytes.len() {
      let b = bytes[pos];
      if let Some(q) = quote {
         if b == b'\\' && pos + 1 < bytes.len() {
            pos += 2;
            continue;
         }
         if b == q {
            quote = None;
         }
      } else {
         match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            // Skip top-level semicolon-terminated statements (`@import`,
            // `@charset`, etc.) so they never swallow the next selector.
            b';' if paren == 0 => sel_start = pos + 1,
            b'{' => break,
            _ => {},
         }
      }
      pos += 1;
   }
   (sel_start, pos)
}

/// From `pos`, just inside a block's `{`, the position after its `}` (or the
/// end of `bytes`) and how many braces are still open there.
const fn block_close(bytes: &[u8], mut pos: usize) -> (usize, usize) {
   let mut quote: Option<u8> = None;
   let mut brace_depth = 1usize;
   while pos < bytes.len() && brace_depth > 0 {
      let b = bytes[pos];
      if let Some(q) = quote {
         if b == b'\\' && pos + 1 < bytes.len() {
            pos += 2;
            continue;
         }
         if b == q {
            quote = None;
         }
      } else {
         match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => brace_depth += 1,
            b'}' => brace_depth -= 1,
            _ => {},
         }
      }
      pos += 1;
   }
   (pos, brace_depth)
}

fn parse_blocks(
   clean: &str,
   depth: usize,
   forced_scope: Option<Scope>,
   known: Option<&BTreeMap<String, String>>,
   parsed: &mut ParsedCss,
) -> bool {
   if depth > MAX_MEDIA_DEPTH {
      return false;
   }
   let bytes = clean.as_bytes();
   let mut pos = 0;
   let mut found_block = false;
   while pos < bytes.len() {
      let sel_start;
      (sel_start, pos) = selector_span(bytes, pos);
      if pos >= bytes.len() {
         break;
      }
      let selector = clean[sel_start..pos].trim();
      let body_start = pos + 1;
      pos += 1;
      let brace_depth;
      (pos, brace_depth) = block_close(bytes, pos);
      let body_end = if brace_depth == 0 { pos - 1 } else { pos };
      let body = &clean[body_start..body_end];
      found_block = true;

      // Honor `@media (prefers-color-scheme: dark|light)` up to `MAX_MEDIA_DEPTH`
      // without re-stripping comments, and skip other at-rules.
      if selector.starts_with('@') {
         let lower = selector.to_ascii_lowercase();
         if lower.starts_with("@font-face") {
            if parsed.font_faces.len() < MAX_FONT_FACES
               && let Some(face) = parse_font_face(body)
            {
               parsed.font_faces.push(face);
            }
            continue;
         }
         if depth >= MAX_MEDIA_DEPTH || !body.contains('{') {
            continue;
         }
         if lower.starts_with("@supports") || lower.starts_with("@layer") {
            parse_blocks(body, depth + 1, forced_scope, known, parsed);
            continue;
         }
         if lower.starts_with("@container") {
            if lower.contains("style(") {
               parsed.style_queries = true;
               if known.is_some_and(|known| container_matches(&selector[10..], known)) {
                  parse_blocks(body, depth + 1, forced_scope, known, parsed);
               }
            }
            continue;
         }
         if let Some(media_scope) = classify_media(selector) {
            let combined = match (forced_scope, media_scope) {
               (None, s) => Some(s),
               (Some(prev), s) if prev == s => Some(s),
               _ => None,
            };
            if let Some(next_scope) = combined {
               parse_blocks(body, depth + 1, Some(next_scope), known, parsed);
            }
         }
         continue;
      }

      let Some(sel_scope) = classify_selector(selector) else {
         continue;
      };
      let effective = match (forced_scope, sel_scope) {
         (None, s) => Some(s),
         (Some(f), Scope::Both) => Some(f),
         (Some(Scope::Dark), Scope::DarkVariant) => Some(Scope::DarkVariant),
         (Some(f), s) if f == s => Some(f),
         _ => None,
      };
      let Some(scope) = effective else {
         continue;
      };
      read_scoped(body, scope, parsed);
   }
   found_block
}

/// Reads a rule's declarations into the map for `scope`. A darker or
/// midnight variant only fills what plain `.theme-dark` left unset.
fn read_scoped(body: &str, scope: Scope, parsed: &mut ParsedCss) {
   let target = match scope {
      Scope::Both => &mut parsed.root,
      Scope::Dark => &mut parsed.dark,
      Scope::Light => &mut parsed.light,
      Scope::DarkVariant => {
         let mut variant = BTreeMap::new();
         parse_declarations(body, &mut variant);
         for (name, value) in variant {
            parsed.dark.entry(name).or_insert(value);
         }
         return;
      },
   };
   parse_declarations(body, target);
}

const MAX_VAR_DEPTH: usize = 16;
const MAX_VAR_EXPANSIONS: usize = 4096;
const MAX_VAR_BYTES: usize = 16_384;

/// Finds the first ASCII-case-insensitive `var(` call in `s`.
fn find_var_call(s: &str) -> Option<usize> {
   let bytes = s.as_bytes();
   bytes
      .windows(4)
      .position(|w| w.eq_ignore_ascii_case(b"var("))
}

struct VarResolver<'a> {
   vars:       &'a BTreeMap<String, String>,
   memo:       BTreeMap<String, String>,
   visiting:   HashSet<String>,
   expansions: usize,
}

impl<'a> VarResolver<'a> {
   fn new(vars: &'a BTreeMap<String, String>) -> Self {
      Self {
         vars,
         memo: BTreeMap::new(),
         visiting: HashSet::new(),
         expansions: 0,
      }
   }

   fn resolve_key(&mut self, key: &str, depth: usize) -> String {
      if let Some(cached) = self.memo.get(key) {
         return cached.clone();
      }
      let Some(raw) = self.vars.get(key) else {
         return String::new();
      };
      if depth >= MAX_VAR_DEPTH || self.expansions >= MAX_VAR_EXPANSIONS {
         return raw.clone();
      }
      self.visiting.insert(key.to_owned());
      let resolved = self.expand_str(raw, depth + 1);
      self.visiting.remove(key);
      self.memo.insert(key.to_owned(), resolved.clone());
      resolved
   }

   fn expand_str(&mut self, input: &str, depth: usize) -> String {
      if depth >= MAX_VAR_DEPTH
         || self.expansions >= MAX_VAR_EXPANSIONS
         || find_var_call(input).is_none()
      {
         return input.to_owned();
      }
      let mut out = String::with_capacity(input.len().min(MAX_VAR_BYTES));
      let mut rest = input;
      while let Some(idx) = find_var_call(rest) {
         push_capped(&mut out, &rest[..idx]);
         if out.len() >= MAX_VAR_BYTES || self.expansions >= MAX_VAR_EXPANSIONS {
            return out;
         }
         self.expansions += 1;
         let after = &rest[idx + 4..];
         let Some((inner, tail)) = split_balanced_paren(after) else {
            push_capped(&mut out, &rest[idx..]);
            return out;
         };
         let (raw_name, fallback) = split_top_level_comma(inner);
         let key = raw_name.trim().to_ascii_lowercase();
         if key.starts_with("--") && self.vars.contains_key(&key) && !self.visiting.contains(&key) {
            let resolved = self.resolve_key(&key, depth);
            push_capped(&mut out, &resolved);
         } else if let Some(fb) = fallback {
            let resolved = self.expand_str(fb.trim(), depth + 1);
            push_capped(&mut out, &resolved);
         }
         rest = tail;
      }
      push_capped(&mut out, rest);
      out
   }
}

fn push_capped(out: &mut String, piece: &str) {
   let remain = MAX_VAR_BYTES.saturating_sub(out.len());
   if remain == 0 {
      return;
   }
   if piece.len() <= remain {
      out.push_str(piece);
   } else {
      let mut end = remain;
      while end > 0 && !piece.is_char_boundary(end) {
         end -= 1;
      }
      out.push_str(&piece[..end]);
   }
}

/// Resolves every custom property in `vars` once using memoized DFS with
/// cycle detection and expansion/size budgets.
#[must_use]
pub fn resolve_all_vars(vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
   let mut resolver = VarResolver::new(vars);
   let mut out = BTreeMap::new();
   for key in vars.keys() {
      let value = resolver.resolve_key(key, 0);
      out.insert(key.clone(), value);
   }
   out
}

fn split_balanced_paren(s: &str) -> Option<(&str, &str)> {
   let bytes = s.as_bytes();
   let mut depth = 1usize;
   let mut quote: Option<u8> = None;
   let mut i = 0;
   while i < bytes.len() {
      let b = bytes[i];
      if let Some(q) = quote {
         if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
         }
         if b == q {
            quote = None;
         }
      } else {
         match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => depth += 1,
            b')' => {
               depth -= 1;
               if depth == 0 {
                  return Some((&s[..i], &s[i + 1..]));
               }
            },
            _ => {},
         }
      }
      i += 1;
   }
   None
}

fn split_top_level_comma(s: &str) -> (&str, Option<&str>) {
   let bytes = s.as_bytes();
   let mut depth = 0usize;
   let mut quote: Option<u8> = None;
   let mut i = 0;
   while i < bytes.len() {
      let b = bytes[i];
      if let Some(q) = quote {
         if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
         }
         if b == q {
            quote = None;
         }
      } else {
         match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => return (&s[..i], Some(&s[i + 1..])),
            _ => {},
         }
      }
      i += 1;
   }
   (s, None)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn reads_website_and_invite_tags() {
      let meta = parse_meta(
         "/**\n * @name Mica\n * @website https://example.com/mica\n * @invite abc123\n */",
      );
      assert_eq!(meta.website.as_deref(), Some("https://example.com/mica"));
      assert_eq!(meta.source.as_deref(), Some("https://example.com/mica"));
      assert_eq!(meta.invite.as_deref(), Some("abc123"));
      let meta = parse_meta("/* @source https://git.example/s\n @website https://w.example */");
      assert_eq!(meta.source.as_deref(), Some("https://git.example/s"));
      assert_eq!(meta.website.as_deref(), Some("https://w.example"));
   }

   #[test]
   fn is_blocks_split_on_top_level_commas() {
      let parsed = parse_css(
         ":is(.theme-dark, .theme-light .theme-dark) { --normal-text: #dcddde; }
          :is(.theme-light, .theme-dark .theme-light) { --normal-text: #2e3338; }",
      );
      assert_eq!(parsed.dark.get("--normal-text").map(String::as_str), Some("#dcddde"));
      assert_eq!(parsed.light.get("--normal-text").map(String::as_str), Some("#2e3338"));
      assert!(parsed.root.is_empty());
   }

   #[test]
   fn darker_and_midnight_never_override_plain_dark() {
      let parsed = parse_css(
         ":is(.theme-dark, .theme-light .theme-dark) { --shade: #111; }
          :is(.theme-darker, .theme-light .theme-darker) { --shade: #222; --only: #333; }
          .theme-midnight { --shade: #444; }",
      );
      assert_eq!(parsed.dark.get("--shade").map(String::as_str), Some("#111"));
      assert_eq!(parsed.dark.get("--only").map(String::as_str), Some("#333"));
      let first = parse_css(".theme-midnight { --shade: #444; } .theme-dark { --shade: #111; }");
      assert_eq!(first.dark.get("--shade").map(String::as_str), Some("#111"));
      let alone = parse_css(".theme-darker { --shade: #222; }");
      assert_eq!(alone.dark.get("--shade").map(String::as_str), Some("#222"));
   }

   #[test]
   fn where_and_compound_wrappers_unwrap() {
      assert_eq!(classify_selector(":where(:root)"), Some(Scope::Both));
      assert_eq!(classify_selector("html:is(.theme-dark)"), Some(Scope::Dark));
      assert_eq!(classify_selector(":root, :is(.theme-light)"), Some(Scope::Both));
      assert_eq!(classify_selector(":is(.theme-light, .theme-dark .theme-light)"), Some(Scope::Light));
      assert_eq!(classify_selector(".theme-dark, .theme-light"), Some(Scope::Both));
   }

   #[test]
   fn component_selectors_stay_rejected() {
      assert_eq!(classify_selector(".sidebar"), None);
      assert_eq!(classify_selector(":is(.sidebar, .chat)"), None);
      assert_eq!(classify_selector(".theme-dark .sidebar"), None);
      assert_eq!(classify_selector("html > body"), None);
      assert_eq!(classify_selector(":is(.theme-dark"), None);
      // A component entry in the list doesn't hide the global one.
      assert_eq!(classify_selector(".chat, :is(.theme-dark)"), Some(Scope::Dark));
   }

   #[test]
   fn nesting_depth_is_bounded() {
      let deep = format!("{}:root{}", ":is(".repeat(12), ")".repeat(12));
      assert_eq!(classify_selector(&deep), None);
      assert_eq!(classify_selector(":is(:is(:root))"), Some(Scope::Both));
   }
}
