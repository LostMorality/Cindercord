//! `.theme.css` metadata, selector-scoped custom properties, and recursive
//! `var(--name, fallback)` resolution.

use std::collections::BTreeMap;

use serde::{
   Deserialize,
   Serialize,
};

use crate::{
   discord_vars::discord_var,
   params::{
      self,
      Param,
      ParamKind,
   },
   read::{
      Statement,
      bare,
      comments,
      declarations,
      list,
      split_once,
      statements,
   },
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
   /// Dark mode as Discord's own Dark (`.theme-darker`) and Onyx
   /// (`.theme-midnight`) look it up: plain dark's blocks with that look's,
   /// in the order they are written.
   pub darker:     BTreeMap<String, String>,
   pub midnight:   BTreeMap<String, String>,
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

const DARKER: &str = ".theme-darker";
const MIDNIGHT: &str = ".theme-midnight";

/// The setting [`look_param`] gives a theme.
pub(crate) const LOOK_PARAM: &str = "dark_look";

/// Which of Discord's dark looks a theme's dark mode shows, by the names
/// Discord's settings give them. The native client has the one dark mode, so
/// it is a setting of the theme here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DarkLook {
   /// Plain `.theme-dark`, with what only a darker look sets filled in.
   #[default]
   Ash,
   /// `.theme-darker`.
   Dark,
   /// `.theme-midnight`.
   Onyx,
}

impl DarkLook {
   const fn name(self) -> &'static str {
      match self {
         Self::Ash => "Ash",
         Self::Dark => "Dark",
         Self::Onyx => "Onyx",
      }
   }

   pub(crate) fn of(name: &str) -> Self {
      [Self::Dark, Self::Onyx]
         .into_iter()
         .find(|look| look.name() == name)
         .unwrap_or_default()
   }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
   Both,
   Dark,
   /// Only `.theme-darker` / `.theme-midnight`: read into the dark block,
   /// but never over what a plain `.theme-dark` block set, since the native
   /// client has a single dark mode and themes order those blocks freely.
   DarkVariant,
   Light,
}

impl Scope {
   pub(crate) const fn includes(self, mode: ThemeMode) -> bool {
      matches!(
         (self, mode),
         (Self::Both, _) | (Self::Dark, ThemeMode::Dark) | (Self::Light, ThemeMode::Light)
      )
   }

   /// The scope of a block for `inner` inside one of this scope, if any mode
   /// has both.
   fn and(self, inner: Self) -> Option<Self> {
      match (self, inner) {
         (Self::Both, scope) | (scope, Self::Both) => Some(scope),
         (Self::Dark, Self::DarkVariant) => Some(Self::DarkVariant),
         _ => (self == inner).then_some(self),
      }
   }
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
pub(crate) fn classify_compound(compound: &str, depth: usize) -> Option<Scope> {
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

/// The scope of a block the token reader takes, one whose every selector is
/// a global or theme scope.
pub(crate) fn global_scope(selector_list: &str) -> Option<Scope> {
   split_top_level(selector_list, |b| b == b',')
      .into_iter()
      .all(|selector| classify_single_selector(selector, 0).is_some())
      .then(|| classify_selector(selector_list))
      .flatten()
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

/// Where a global block's own `background` is kept, for the wallpaper. No
/// custom property can have this name.
pub(crate) const PAGE_BACKGROUND: &str = "--:background";

/// Whether a global block's declaration `name: value` may hold the picture the
/// wallpaper is read from.
pub(crate) fn may_be_page_picture(name: &str, value: &str) -> bool {
   let value = value.to_ascii_lowercase();
   is_page_background(name) && (value.contains("url(") || value.contains("var("))
}

fn is_page_background(name: &str) -> bool {
   let name = name.trim();
   name.eq_ignore_ascii_case("background") || name.eq_ignore_ascii_case("background-image")
}

/// Strips `/* ... */` comments while reading `@name`, `@description`,
/// `@author`, `@version`, `@source`, `@website`, `@invite`, `@mode` and
/// `@param` tags.
fn strip_comments_and_meta(css: &str) -> (String, ThemeMeta) {
   let mut clean = String::with_capacity(css.len());
   let mut meta = ThemeMeta::default();
   let mut kept = 0;
   for at in comments(css) {
      clean.push_str(&css[kept..at.start]);
      kept = at.end;
      let Some(comment) = css[at]
         .strip_prefix("/*")
         .and_then(|inside| inside.strip_suffix("*/"))
      else {
         continue;
      };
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
   }
   clean.push_str(&css[kept..]);
   if let Some(param) = look_param(&clean) {
      params::push(&mut meta.params, param);
   }
   (clean, meta)
}

/// The setting for which of Discord's dark looks a theme shows, for one that
/// has a block of variables for more than plain dark.
fn look_param(clean: &str) -> Option<Param> {
   let own = |class: &str| {
      clean.match_indices(class).any(|(at, _)| {
         let start = clean[..at].rfind(['{', '}', ';']).map_or(0, |at| at + 1);
         let end = clean[at..].find('{').map_or(clean.len(), |end| at + end);
         classify_selector(clean[start..end].trim()) == Some(Scope::DarkVariant)
      })
   };
   let looks = [
      Some(DarkLook::Ash),
      own(DARKER).then_some(DarkLook::Dark),
      own(MIDNIGHT).then_some(DarkLook::Onyx),
   ];
   let options = looks
      .into_iter()
      .flatten()
      .map(|look| look.name().to_owned())
      .collect::<Vec<_>>();
   (options.len() > 1).then(|| {
      Param {
         name:  LOOK_PARAM.to_owned(),
         label: "Dark look".to_owned(),
         kind:  ParamKind::Select { options },
      }
   })
}

/// Extracts `--name: value` declarations from a single declaration block body.
fn parse_declarations(body: &str, out: &mut BTreeMap<String, String>) {
   let mut picture = None;
   let mut firm = false;
   for (name, raw_val) in declarations(body, 0).filter_map(|declaration| declaration.said.ok()) {
      if is_page_background(name) {
         // Without a picture it takes back the one above it in this block. In
         // another block it may be another element's, over this one's.
         let value = strip_important(raw_val);
         let important = value != raw_val.trim();
         if important || !firm {
            picture = may_be_page_picture(name, raw_val).then_some(value);
            firm = important;
         }
         continue;
      }
      if !name.starts_with("--") || name.contains([' ', '\t', '\r', '\n', '{', '}', '(', ')']) {
         continue;
      }
      let val = strip_important(raw_val);
      if !val.is_empty() {
         out.insert(name.to_ascii_lowercase(), val.to_owned());
      }
   }
   if let Some(picture) = picture {
      out.insert(PAGE_BACKGROUND.to_owned(), picture.to_owned());
   }
}

/// `value` without a trailing `!important` outside quotes and parentheses.
pub(crate) fn strip_important(value: &str) -> &str {
   let value = value.trim();
   bare(value)
      .filter(|&(_, byte)| byte == b'!')
      .last()
      .filter(|&(bang, _)| value[bang + 1..].trim().eq_ignore_ascii_case("important"))
      .map_or(value, |(bang, _)| value[..bang].trim())
}

/// The mode of an `@media` that asks for one color scheme and nothing else,
/// which would apply it in that mode whatever else it asks.
pub(crate) fn classify_media(selector: &str) -> Option<Scope> {
   let query = selector.to_ascii_lowercase();
   let query = query.strip_prefix("@media")?.replace(|c: char| c.is_ascii_whitespace(), "");
   match query.as_str() {
      "(prefers-color-scheme:dark)" => Some(Scope::Dark),
      "(prefers-color-scheme:light)" => Some(Scope::Light),
      _ => None,
   }
}

pub(crate) const MAX_MEDIA_DEPTH: usize = 8;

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
   for (name, value) in declarations(body, 0).filter_map(|declaration| declaration.said.ok()) {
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
   }
   let ok = !face.family.is_empty()
      && face.family.len() <= 128
      && !face.family.chars().any(char::is_control)
      && !face.sources.is_empty();
   ok.then_some(face)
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
   let mut found_block = false;
   for Statement { head, body, .. } in statements(clean, 0).0 {
      let (selector, Some((body, _))) = (head, body) else {
         // A variable outside every block, or in an at-rule alone.
         if head.starts_with("--") {
            read_scoped("", head, forced_scope.unwrap_or(Scope::Both), parsed);
         }
         continue;
      };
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
         if depth >= MAX_MEDIA_DEPTH {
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
         if list(selector).any(names_links) {
            read_link_color(body, parsed);
         }
         continue;
      };
      let Some(scope) = forced_scope.unwrap_or(Scope::Both).and(sel_scope) else {
         continue;
      };
      read_scoped(selector, body, scope, parsed);
      read_nested(body, scope, depth + 1, parsed);
   }
   found_block
}

/// Reads the variables in the blocks of a mode inside the body of a block of
/// `scope`. One only a dark look has is left at its own variables: a block in
/// it doesn't say which look it is for.
fn read_nested(body: &str, scope: Scope, depth: usize, parsed: &mut ParsedCss) {
   if depth > MAX_MEDIA_DEPTH || scope == Scope::DarkVariant {
      return;
   }
   for Statement { head, body, .. } in statements(body, 0).0 {
      let Some((body, _)) = body else {
         continue;
      };
      let inner = if head.starts_with('@') {
         classify_media(head)
      } else {
         classify_selector(head)
      };
      if let Some(scope) = inner.and_then(|inner| scope.and(inner)) {
         read_scoped(head, body, scope, parsed);
         read_nested(body, scope, depth + 1, parsed);
      }
   }
}

/// The variable that stands for the color a theme's own rule gives the links
/// in messages.
pub(crate) const LINKS: &str = "--sunbird-message-links";

/// Whether `selector` names the links in messages, in every mode and state:
/// `[class*="markup_"] a[class*="anchor_"]`.
fn names_links(selector: &str) -> bool {
   let mut parts = selector.split_ascii_whitespace();
   let (Some(front), Some(link), None) = (parts.next(), parts.next(), parts.next()) else {
      return false;
   };
   let holds = |part: &str, word| {
      let part = part.strip_prefix('a').unwrap_or(part);
      let name = part.strip_prefix('.').or_else(|| {
         let name = part
            .strip_prefix("[class*=")
            .or_else(|| part.strip_prefix("[class^="))?;
         Some(name.strip_suffix(']')?.trim_matches(['"', '\'']))
      });
      name
         .and_then(|name| name.strip_prefix(word))
         .is_some_and(|hash| {
            hash
               .bytes()
               .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
         })
   };
   holds(front, "markup_") && holds(link, "anchor_")
}

fn read_link_color(body: &str, parsed: &mut ParsedCss) {
   for (name, value) in declarations(body, 0).filter_map(|declaration| declaration.said.ok()) {
      if name.eq_ignore_ascii_case("color") {
         parsed
            .root
            .insert(LINKS.to_owned(), strip_important(value).to_owned());
      }
   }
}

/// Reads a rule's declarations into the map for `scope`. A darker or
/// midnight variant only fills what plain `.theme-dark` left unset, and takes
/// its place in its own look.
fn read_scoped(selector: &str, body: &str, scope: Scope, parsed: &mut ParsedCss) {
   let variant = scope == Scope::DarkVariant;
   if variant || scope == Scope::Dark {
      if !variant || selector.contains(DARKER) {
         parse_declarations(body, &mut parsed.darker);
      }
      if !variant || selector.contains(MIDNIGHT) {
         parse_declarations(body, &mut parsed.midnight);
      }
   }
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
const MAX_VAR_BYTES: usize = 16_384;

/// Finds the first ASCII-case-insensitive `var(` call in `s`.
fn find_var_call(s: &str) -> Option<usize> {
   let bytes = s.as_bytes();
   bytes
      .windows(4)
      .position(|w| w.eq_ignore_ascii_case(b"var("))
}

/// Why a `var()` has no value.
enum Unread {
   Why(String),
   /// More than `MAX_VAR_DEPTH` variables deep from where it was read, which
   /// a read from nearer the top may not be, so it is not kept and takes no
   /// fallback.
   Deep,
}

impl Unread {
   fn why(self) -> String {
      match self {
         Self::Why(why) => why,
         Self::Deep => format!("var() is not read more than {MAX_VAR_DEPTH} deep"),
      }
   }
}

/// A mode's variables with `var()` put in, as CSS reads them: one that refers
/// to itself or to one without a value has none, so `var()` takes its
/// fallback. One the theme does not set has Discord's own value.
pub(crate) struct Vars<'a> {
   raw:  &'a BTreeMap<String, String>,
   mode: ThemeMode,
   look: DarkLook,
   read: BTreeMap<String, Result<String, String>>,
   /// The least number of variables above it each was too deep under.
   deep: BTreeMap<String, usize>,
   /// The variables being read, each for the one before it.
   open: Vec<String>,
}

impl<'a> Vars<'a> {
   pub(crate) const fn new(raw: &'a BTreeMap<String, String>, mode: ThemeMode) -> Self {
      Self {
         raw,
         mode,
         look: DarkLook::Ash,
         read: BTreeMap::new(),
         deep: BTreeMap::new(),
         open: Vec::new(),
      }
   }

   /// These with what Discord itself sets in `look`.
   pub(crate) const fn in_look(mut self, look: DarkLook) -> Self {
      self.look = look;
      self
   }

   /// `text` with each `var(--name, fallback)` put in.
   pub(crate) fn expand(&mut self, text: &str) -> Result<String, String> {
      self.text(text, 0).map_err(Unread::why)
   }

   pub(crate) fn get(&mut self, name: &str) -> Result<String, String> {
      self.value(name).map_err(Unread::why)
   }

   fn value(&mut self, name: &str) -> Result<String, Unread> {
      if let Some(at) = self.open.iter().position(|open| open == name) {
         for name in &self.open[at..] {
            self.read.insert(name.clone(), Err(format!("{name} refers to itself")));
         }
      }
      if let Some(read) = self.read.get(name) {
         return read.clone().map_err(Unread::Why);
      }
      let raw = self
         .raw
         .get(name)
         .cloned()
         .or_else(|| discord_var(name, self.mode, self.look))
         .ok_or_else(|| Unread::Why(format!("no :root defines {name}")))?;
      let above = self.open.len();
      if above >= self.deep.get(name).copied().unwrap_or(MAX_VAR_DEPTH) {
         return Err(Unread::Deep);
      }
      self.open.push(name.to_owned());
      let value = self.text(&raw, 0);
      self.open.pop();
      match value {
         Err(Unread::Deep) => {
            self.deep.insert(name.to_owned(), above);
            Err(Unread::Deep)
         },
         value => {
            let value = value.map_err(Unread::why);
            self.read.entry(name.to_owned()).or_insert(value).clone().map_err(Unread::Why)
         },
      }
   }

   /// `text`, inside `nest` fallbacks.
   fn text(&mut self, text: &str, nest: usize) -> Result<String, Unread> {
      if nest == MAX_VAR_DEPTH {
         return Err(Unread::Why(Unread::Deep.why()));
      }
      let mut out = String::with_capacity(text.len());
      let mut rest = text;
      while let Some(at) = find_var_call(rest) {
         out.push_str(&rest[..at]);
         let (inside, after) = split_once(&rest[at + 4..], b')')
            .ok_or_else(|| Unread::Why("`var(` without its `)`".to_owned()))?;
         let (name, fallback) = split_once(inside, b',')
            .map_or((inside, None), |(name, fallback)| (name, Some(fallback)));
         let value = self.value(&name.trim().to_ascii_lowercase());
         out.push_str(&match (value, fallback) {
            (Err(Unread::Why(_)), Some(fallback)) => self.text(fallback.trim(), nest + 1)?,
            (value, _) => value?,
         });
         if out.len() > MAX_VAR_BYTES {
            return Err(Unread::Why(format!("a value longer than {} KB", MAX_VAR_BYTES / 1024)));
         }
         rest = after;
      }
      out.push_str(rest);
      Ok(out)
   }
}

/// Resolves every custom property in `vars` for `mode`, one without a value as
/// empty.
#[must_use]
pub fn resolve_all_vars(
   vars: &BTreeMap<String, String>,
   mode: ThemeMode,
) -> BTreeMap<String, String> {
   resolve_in_look(vars, mode, DarkLook::Ash)
}

/// [`resolve_all_vars`], with what Discord itself sets in `look`.
pub(crate) fn resolve_in_look(
   vars: &BTreeMap<String, String>,
   mode: ThemeMode,
   look: DarkLook,
) -> BTreeMap<String, String> {
   let mut resolver = Vars::new(vars, mode).in_look(look);
   vars.keys().map(|key| (key.clone(), resolver.get(key).unwrap_or_default())).collect()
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
   fn a_dark_look_is_a_setting_that_reads_its_own_blocks_in_order() {
      let css = ".theme-midnight { --a: early; } .theme-dark { --a: ash; --b: ash; } \
                 :is(.theme-darker, .theme-light .theme-darker) { --a: dark; } .theme-midnight { \
                 --b: onyx; }";
      let parsed = parse_css(css);
      let options = |css: &str| {
         parse_meta(css).params.into_iter().find_map(|param| {
            match param.kind {
               ParamKind::Select { options } if param.name == LOOK_PARAM => Some(options),
               _ => None,
            }
         })
      };
      assert_eq!(options(css).unwrap(), ["Ash", "Dark", "Onyx"]);
      assert_eq!(options(".theme-midnight { --a: #fff; }").unwrap(), [
         "Ash", "Onyx"
      ]);
      assert_eq!(
         options(":is(.theme-dark, .theme-midnight) { --a: #fff; }"),
         None
      );
      let read = |map: &BTreeMap<String, String>| [map["--a"].clone(), map["--b"].clone()];
      assert_eq!(read(&parsed.dark), ["ash", "ash"]);
      assert_eq!(read(&parsed.darker), ["dark", "ash"]);
      assert_eq!(read(&parsed.midnight), ["ash", "onyx"]);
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
