//! `@import` follow.
//!
//! A theme's imported stylesheets (`ClearVision`'s
//! `main.css`, system24's `midnight.css`, Google Fonts) fetched once over
//! `https` into a cache folder beside the themes, then inlined where each
//! `@import` stood whenever the theme is read, without touching the network.
//!
//! The fetch is the caller's, so this crate never opens a socket. Imports
//! nest at most [`MAX_DEPTH`] deep and a loop is cut where it closes.

use std::{
   borrow::Cow,
   fmt::Write as _,
   fs,
   io::Write as _,
   path::{
      Path,
      PathBuf,
   },
   time::{
      Duration,
      SystemTime,
   },
};

use crate::store;

/// The cache folder inside the themes folder. The dot keeps it out of the
/// theme list.
pub const CACHE_DIR: &str = ".imports";
/// How deep imports may nest.
pub const MAX_DEPTH: usize = 4;
/// The largest imported stylesheet kept.
pub const MAX_IMPORT_BYTES: usize = 4 << 20;
/// The most stylesheets one theme may pull in, nested ones included.
pub const MAX_IMPORTS: usize = 32;
/// A cached copy older than this is fetched again when the caller refreshes.
pub const STALE_AFTER: Duration = Duration::from_hours(24);

/// What a theme's own folder is called while its relative imports resolve.
/// No real host has the name.
const FOLDER_BASE: &str = "https://theme-folder.invalid/";

/// One `@import` statement: where it sits in the sheet and what it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportRule {
   /// Byte range of the whole statement, `;` included.
   pub span: (usize, usize),
   /// The absolute `https` URL, or `None` for another scheme.
   pub url:  Option<String>,
}

/// What fetching a theme's imports did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchReport {
   /// URLs downloaded now.
   pub fetched: Vec<String>,
   /// URLs already cached and fresh.
   pub cached:  Vec<String>,
   /// URLs that failed, with why. A stale copy, if any, stays in use.
   pub failed:  Vec<(String, String)>,
}

/// Skips a `/* ... */` comment or whitespace run at `i`.
fn skip_trivia(bytes: &[u8], mut i: usize) -> usize {
   loop {
      while i < bytes.len() && bytes[i].is_ascii_whitespace() {
         i += 1;
      }
      if bytes.get(i..i + 2) == Some(b"/*") {
         i = bytes[i + 2..]
            .windows(2)
            .position(|w| w == b"*/")
            .map_or(bytes.len(), |at| i + 2 + at + 2);
         continue;
      }
      return i;
   }
}

/// The end (exclusive, after `;`) of the statement starting at `i`, honoring
/// quotes and parentheses so a Google Fonts URL's `;` does not end it.
const fn statement_end(bytes: &[u8], mut i: usize) -> usize {
   let mut quote = None;
   let mut paren = 0usize;
   while i < bytes.len() {
      let b = bytes[i];
      if let Some(q) = quote {
         if b == b'\\' {
            i += 2;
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
            b';' if paren == 0 => return i + 1,
            b'{' if paren == 0 => return i,
            _ => {},
         }
      }
      i += 1;
   }
   bytes.len()
}

/// The URL an `@import` names: `url("x")`, `url(x)` or `"x"`.
fn import_target(rule: &str) -> Option<&str> {
   let rest = rule.trim_start();
   let lower = rest.get(..4).map(str::to_ascii_lowercase);
   let rest = if lower.as_deref() == Some("url(") {
      let inner = rest[4..].trim_start();
      let close = if inner.starts_with(['"', '\'']) {
         let q = inner.as_bytes()[0] as char;
         let end = inner[1..].find(q)? + 1;
         return Some(&inner[1..end]);
      } else {
         inner.find(')')?
      };
      return Some(inner[..close].trim());
   } else {
      rest
   };
   let q = rest.chars().next()?;
   if q != '"' && q != '\'' {
      return None;
   }
   let end = rest[1..].find(q)? + 1;
   Some(&rest[1..end])
}

/// Resolves `target` against `base` (an `https` URL), for nested imports
/// that name a path relative to their sheet.
#[must_use]
pub fn resolve_url(base: Option<&str>, target: &str) -> Option<String> {
   let target = target.trim();
   if target.len() > 2048 || target.contains(|c: char| c.is_whitespace() || c.is_control()) {
      return None;
   }
   let lower = target.to_ascii_lowercase();
   if lower.starts_with("https://") {
      return Some(target.to_owned());
   }
   if lower.contains("://") || lower.starts_with("data:") || lower.starts_with("javascript:") {
      return None;
   }
   let base = base?;
   let after_scheme = base.strip_prefix("https://")?;
   let host_end = after_scheme.find('/').unwrap_or(after_scheme.len());
   let origin = &base[..8 + host_end];
   if let Some(rest) = target.strip_prefix("//") {
      return Some(format!("https://{rest}"));
   }
   if target.starts_with('/') {
      return Some(format!("{origin}{target}"));
   }
   let path = &after_scheme[host_end..];
   let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
   let dir = &path[..path.rfind('/').map_or(0, |at| at + 1)];
   let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
   let (rel, tail) = target
      .find(['?', '#'])
      .map_or((target, ""), |at| target.split_at(at));
   for part in rel.split('/') {
      match part {
         "" | "." => {},
         ".." => {
            parts.pop();
         },
         other => parts.push(other),
      }
   }
   let joined = parts.join("/");
   let slash = if rel.ends_with('/') { "/" } else { "" };
   Some(format!("{origin}/{joined}{slash}{tail}"))
}

/// The `@import` statements at the top of `css` (CSS only honors them
/// before the first rule). `base` resolves relative ones.
#[must_use]
pub fn find_imports(css: &str, base: Option<&str>) -> Vec<ImportRule> {
   let bytes = css.as_bytes();
   let mut out = Vec::new();
   let mut i = 0;
   loop {
      i = skip_trivia(bytes, i);
      if i >= bytes.len() || bytes[i] != b'@' {
         break;
      }
      let end = statement_end(bytes, i);
      let rule = &css[i..end];
      let lower = rule.get(..7).map(str::to_ascii_lowercase);
      if lower.as_deref() == Some("@import") {
         let url = import_target(&rule[7..]).and_then(|target| resolve_url(base, target));
         out.push(ImportRule {
            span: (i, end),
            url,
         });
      } else if !(rule
         .get(..8)
         .is_some_and(|at| at.eq_ignore_ascii_case("@charset"))
         || rule
            .get(..10)
            .is_some_and(|at| at.eq_ignore_ascii_case("@namespace"))
         || (rule
            .get(..6)
            .is_some_and(|at| at.eq_ignore_ascii_case("@layer"))
            && rule.ends_with(';')))
      {
         break;
      }
      if end <= i {
         break;
      }
      i = end;
   }
   out
}

/// The cache file for `url`: an FNV-1a hash, so any URL makes a safe name.
#[must_use]
pub fn cache_path(cache: &Path, url: &str) -> PathBuf {
   let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
   for &b in url.as_bytes() {
      hash ^= u64::from(b);
      hash = hash.wrapping_mul(0x0100_0000_01B3);
   }
   cache.join(format!("{hash:016x}.css"))
}

fn is_fresh(path: &Path) -> bool {
   fs::metadata(path)
      .and_then(|meta| meta.modified())
      .ok()
      .and_then(|at| SystemTime::now().duration_since(at).ok())
      .is_some_and(|age| age < STALE_AFTER)
}

/// Writes `bytes` to `path` through a temporary file beside it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
   if let Some(parent) = path.parent() {
      fs::create_dir_all(parent)?;
   }
   let name = path
      .file_name()
      .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
   let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
   let written = fs::File::create(&tmp).and_then(|mut out| {
      out.write_all(bytes)?;
      out.sync_all()
   });
   if let Err(err) = written.and_then(|()| fs::rename(&tmp, path)) {
      let _ = fs::remove_file(&tmp);
      return Err(err);
   }
   Ok(())
}

/// The theme folder `file` names, whose sheets it may import.
fn folder_of(dir: &Path, file: &str) -> Option<PathBuf> {
   file.split_once('/').map(|(folder, _)| dir.join(folder))
}

/// The sheet at `path` in `folder`, never one outside it.
fn read_local(folder: &Path, path: &str) -> Result<String, String> {
   let path = path.split(['?', '#']).next().unwrap_or_default();
   if !path.to_ascii_lowercase().ends_with(".css") || !path.split('/').all(store::safe_part) {
      return Err("not a CSS file of the theme's folder".to_owned());
   }
   let text = |err: std::io::Error| err.to_string();
   let path = folder.join(path).canonicalize().map_err(text)?;
   if !path.starts_with(folder.canonicalize().map_err(text)?) {
      return Err("outside the theme's folder".to_owned());
   }
   if fs::metadata(&path).map_err(text)?.len() > MAX_IMPORT_BYTES as u64 {
      return Err(format!("larger than {MAX_IMPORT_BYTES} bytes"));
   }
   fs::read_to_string(path).map_err(text)
}

/// What CSS calls white space. A name may hold any other kind.
const SPACE: [char; 5] = [' ', '\t', '\n', '\r', '\x0C'];

/// The byte just past the string whose opening quote is at `open`, or `None`
/// when it never closes.
fn string_end(bytes: &[u8], open: usize) -> Option<usize> {
   let mut i = open + 1;
   while let Some(&b) = bytes.get(i) {
      match b {
         b'\\' => i += 2,
         b if b == bytes[open] => return Some(i + 1),
         _ => i += 1,
      }
   }
   None
}

/// What each `url()` in `css` names and where, any quotes included in the place
/// and left out of the name. Text in strings and comments is no
/// `url()`. Reads `css` once.
fn url_targets(css: &str) -> Vec<(usize, usize, &str)> {
   let bytes = css.as_bytes();
   let mut found = Vec::new();
   let mut i = 0;
   while i < bytes.len() {
      if bytes[i..].starts_with(b"/*") {
         let Some(len) = css[i + 2..].find("*/") else {
            break;
         };
         i += len + 4;
         continue;
      }
      if matches!(bytes[i], b'"' | b'\'') {
         let Some(end) = string_end(bytes, i) else {
            break;
         };
         i = end;
         continue;
      }
      if bytes[i] == b'\\' {
         i += 2;
         continue;
      }
      let named =
         i > 0 && matches!(bytes[i - 1], b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'_' | b'\\' | 0x80..);
      if named
         || !bytes[i..]
            .get(..4)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"url("))
      {
         i += 1;
         continue;
      }
      i += 4;
      while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
         i += 1;
      }
      let (text, end) = if matches!(bytes.get(i), Some(b'"' | b'\'')) {
         let Some(end) = string_end(bytes, i) else {
            break;
         };
         (&css[i + 1..end - 1], end)
      } else {
         let Some(len) = css[i..].find(')') else {
            break;
         };
         let text = css[i..i + len].trim_end_matches(SPACE);
         (text, i + text.len())
      };
      found.push((i, end, text.trim_matches(SPACE)));
      i = end;
   }
   found
}

/// `css` of the sheet at `base` with the relative files its `url()`s name
/// written as the theme file would name them, since that is where they are
/// looked up. Only a sheet in a folder below the theme file needs it.
fn rebase<'a>(css: &'a str, base: Option<&str>) -> Cow<'a, str> {
   let sheet = base
      .and_then(|base| base.strip_prefix(FOLDER_BASE))
      .and_then(|path| path.split(['?', '#']).next())
      .unwrap_or_default();
   let Some((dir, _)) = sheet.rsplit_once('/') else {
      return Cow::Borrowed(css);
   };
   let mut out = String::new();
   let mut copied = 0;
   for (start, end, target) in url_targets(css) {
      if target.is_empty() || target.starts_with(['/', '#', '?']) || target.contains([':', '\\']) {
         continue;
      }
      let (path, tail) = target
         .find(['?', '#'])
         .map_or((target, ""), |at| target.split_at(at));
      let mut parts: Vec<&str> = dir.split('/').collect();
      for part in path.split('/') {
         match part {
            "" | "." => {},
            ".." => {
               parts.pop();
            },
            other => parts.push(other),
         }
      }
      let moved = parts.join("/") + tail;
      if moved.contains('"') {
         continue;
      }
      out.push_str(&css[copied..start]);
      let _ = write!(out, "\"{moved}\"");
      copied = end;
   }
   if copied == 0 {
      return Cow::Borrowed(css);
   }
   out.push_str(&css[copied..]);
   Cow::Owned(out)
}

/// Downloads what theme `file` in `dir` imports and has no cached copy of,
/// also through the sheets in its own folder.
pub fn fetch_missing(
   dir: &Path,
   file: &str,
   fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> FetchReport {
   let css = match store::read_contained_raw(dir, file) {
      Ok(css) => css,
      Err(err) => {
         return FetchReport {
            failed: vec![(file.to_owned(), err)],
            ..FetchReport::default()
         };
      },
   };
   let folder = folder_of(dir, file);
   let base = folder.as_ref().map(|_| FOLDER_BASE);
   fetch_from(&css, base, folder.as_deref(), &dir.join(CACHE_DIR), false, fetch)
}

/// Downloads every `https` stylesheet `css` imports, nested ones too, into
/// `cache`. A cached copy is kept unless `refresh` is set and it is older
/// than [`STALE_AFTER`]; a failed download keeps any old copy.
pub fn fetch_imports(
   css: &str,
   base: Option<&str>,
   cache: &Path,
   refresh: bool,
   fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> FetchReport {
   fetch_from(css, base, None, cache, refresh, fetch)
}

fn fetch_from(
   css: &str,
   base: Option<&str>,
   folder: Option<&Path>,
   cache: &Path,
   refresh: bool,
   fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> FetchReport {
   let mut report = FetchReport::default();
   let mut seen = Vec::new();
   let mut queue: Vec<(String, usize)> = find_imports(css, base)
      .into_iter()
      .filter_map(|rule| rule.url)
      .map(|url| (url, 1))
      .collect();
   queue.reverse();
   while let Some((url, depth)) = queue.pop() {
      if seen.contains(&url) || seen.len() >= MAX_IMPORTS || depth > MAX_DEPTH {
         continue;
      }
      seen.push(url.clone());
      let path = cache_path(cache, &url);
      let have = path.is_file();
      let text = if let Some(local) = url.strip_prefix(FOLDER_BASE) {
         let read = folder
            .ok_or_else(|| "the theme has no folder".to_owned())
            .and_then(|folder| read_local(folder, local));
         read
            .map_err(|err| report.failed.push((local.to_owned(), err)))
            .ok()
      } else if have && (!refresh || is_fresh(&path)) {
         report.cached.push(url.clone());
         fs::read_to_string(&path).ok()
      } else {
         match fetch(&url) {
            Ok(bytes) if bytes.len() > MAX_IMPORT_BYTES => {
               report
                  .failed
                  .push((url.clone(), format!("larger than {MAX_IMPORT_BYTES} bytes")));
               fs::read_to_string(&path).ok()
            },
            Ok(bytes) => {
               if let Ok(text) = String::from_utf8(bytes) {
                  match write_atomic(&path, text.as_bytes()) {
                     Ok(()) => report.fetched.push(url.clone()),
                     Err(err) => report.failed.push((url.clone(), err.to_string())),
                  }
                  Some(text)
               } else {
                  report.failed.push((url.clone(), "not UTF-8 text".to_owned()));
                  fs::read_to_string(&path).ok()
               }
            },
            Err(err) => {
               report.failed.push((url.clone(), err));
               fs::read_to_string(&path).ok()
            },
         }
      };
      if let Some(text) = text {
         let nested = find_imports(&text, Some(&url))
            .into_iter()
            .filter_map(|rule| rule.url)
            .rev();
         queue.extend(nested.map(|next| (next, depth + 1)));
      }
   }
   report
}

/// `css` of theme `file` in `dir` with each `@import` replaced by its cached
/// sheet, or by the one in the theme's own folder, nested ones too. Uncached
/// or non-`https` imports are dropped; nothing is fetched.
#[must_use]
pub fn inline_cached(css: &str, dir: &Path, file: &str) -> String {
   let mut stack = Vec::new();
   let mut budget = MAX_IMPORTS;
   let folder = folder_of(dir, file);
   let base = file
      .split_once('/')
      .map(|(_, entry)| format!("{FOLDER_BASE}{entry}"));
   stack.extend(base.clone());
   let cache = dir.join(CACHE_DIR);
   inline(css, base.as_deref(), folder.as_deref(), &cache, 0, &mut stack, &mut budget)
}

fn inline(
   css: &str,
   base: Option<&str>,
   folder: Option<&Path>,
   cache: &Path,
   depth: usize,
   stack: &mut Vec<String>,
   budget: &mut usize,
) -> String {
   let rules = find_imports(css, base);
   if rules.is_empty() {
      return rebase(css, base).into_owned();
   }
   let mut out = String::with_capacity(css.len());
   let mut copied = 0;
   for rule in rules {
      out.push_str(&rebase(&css[copied..rule.span.0], base));
      copied = rule.span.1;
      let Some(url) = rule.url else {
         continue;
      };
      if depth >= MAX_DEPTH || *budget == 0 || stack.contains(&url) {
         continue;
      }
      let text = url.strip_prefix(FOLDER_BASE).map_or_else(
         || fs::read_to_string(cache_path(cache, &url)).ok(),
         |local| read_local(folder?, local).ok(),
      );
      let Some(text) = text else {
         continue;
      };
      *budget -= 1;
      stack.push(url.clone());
      let body = inline(&text, Some(&url), folder, cache, depth + 1, stack, budget);
      stack.pop();
      out.push('\n');
      out.push_str(&body);
      // An imported sheet missing its last `}` or `;` must not eat ours.
      out.push_str("\n;\n");
   }
   out.push_str(&rebase(&css[copied..], base));
   out
}

#[cfg(test)]
mod tests {
   use std::cell::RefCell;

   use super::*;

   #[test]
   fn files_a_nested_sheet_names_are_found_from_the_theme_file() {
      let base = Some("https://theme-folder.invalid/parts/type.css");
      for (written, read) in [
         (
            "url(\"../fonts/My Font.ttf\")",
            "url(\"fonts/My Font.ttf\")",
         ),
         ("url( './a.png' )", "url( \"parts/a.png\" )"),
         ("url(b.ttf#x)", "url(\"parts/b.ttf#x\")"),
         ("url(../../../c.ttf)", "url(\"c.ttf\")"),
         (
            "url(https://a.example/d.png)",
            "url(https://a.example/d.png)",
         ),
         (
            "url(data:image/png;base64,AA==)",
            "url(data:image/png;base64,AA==)",
         ),
         ("url(#mask) url(a.png)", "url(#mask) url(\"parts/a.png\")"),
         ("url()", "url()"),
         (".a\\\" { content: \"url(a.png)\" }", ".a\\\" { content: \"url(a.png)\" }"),
         ("\\é url(a.png) \\", "\\é url(\"parts/a.png\") \\"),
         ("éurl(a.png) \\url(a.png)", "éurl(a.png) \\url(a.png)"),
         ("url(a.png\u{A0} )", "url(\"parts/a.png\u{A0}\" )"),
         ("url('https\\3a //a.example/d.png')", "url('https\\3a //a.example/d.png')"),
         ("url('url')", "url(\"parts/url\")"),
         ("content: \"url(a.png)\" url(b.png)", "content: \"url(a.png)\" url(\"parts/b.png\")"),
         ("/* url(a.png) it's */ url(b.png)", "/* url(a.png) it's */ url(\"parts/b.png\")"),
         ("content: '\\'url(a.png)'; url(é.png)", "content: '\\'url(a.png)'; url(\"parts/é.png\")"),
         ("curl(a.png) url(b.png", "curl(a.png) url(b.png"),
      ] {
         assert_eq!(rebase(written, base), read);
      }
      let odd = Some("https://theme-folder.invalid/parts'(alt)/type.css");
      assert_eq!(rebase("url(a.png)", odd), "url(\"parts'(alt)/a.png\")");
      assert_eq!(rebase("url('a.png')", odd), "url(\"parts'(alt)/a.png\")");
      for base in [
         None,
         Some("https://theme-folder.invalid/main.css"),
         Some("https://a.example/x/y.css"),
      ] {
         assert_eq!(rebase("url(a.ttf)", base), "url(a.ttf)");
      }
   }

   #[test]
   fn a_sheet_of_broken_urls_is_read_once() {
      let broken = "url(".repeat(MAX_IMPORT_BYTES / 4);
      assert_eq!(url_targets(&broken), []);
      let spaced = "url( ".repeat(MAX_IMPORT_BYTES / 5);
      assert_eq!(url_targets(&spaced), []);
   }

   #[test]
   fn a_theme_that_cannot_be_read_is_a_failure() {
      let report = fetch_missing(&std::env::temp_dir(), "no-such-folder/main.css", &|_| {
         unreachable!("nothing to download")
      });
      assert_eq!(report.failed.len(), 1);
      assert_eq!(report.failed[0].0, "no-such-folder/main.css");
   }

   #[test]
   fn reads_imports_with_semicolons_in_quotes() {
      let css = "/* hi */\n@charset \"utf-8\";\n@import url('https://fonts.googleapis.com/css2?family=DM+Mono:ital,wght@0,300;0,400&display=swap');\n@import \"rel/x.css\";\n:root{--a:1}\n@import url(https://late.example/x.css);";
      let rules = find_imports(css, Some("https://h.example/dir/sheet.css"));
      let urls: Vec<_> = rules.iter().map(|r| r.url.clone()).collect();
      assert_eq!(urls, [
         Some(
            "https://fonts.googleapis.com/css2?family=DM+Mono:ital,wght@0,300;0,400&display=swap"
               .to_owned()
         ),
         Some("https://h.example/dir/rel/x.css".to_owned()),
      ]);
   }

   #[test]
   fn resolves_relative_paths() {
      let base = Some("https://a.example/x/y/main.css?v=1");
      assert_eq!(resolve_url(base, "../z.css").as_deref(), Some("https://a.example/x/z.css"));
      assert_eq!(resolve_url(base, "/r.css").as_deref(), Some("https://a.example/r.css"));
      assert_eq!(resolve_url(base, "http://plain.example/a.css"), None);
      assert_eq!(resolve_url(None, "a.css"), None);
   }

   #[test]
   fn fetches_nested_once_and_inlines_offline() {
      let dir = std::env::temp_dir().join(format!("sb-imports-{}", std::process::id()));
      let _ = fs::remove_dir_all(&dir);
      let calls = RefCell::new(Vec::new());
      let fetch = |url: &str| -> Result<Vec<u8>, String> {
         calls.borrow_mut().push(url.to_owned());
         match url {
            "https://a.example/one.css" => {
               Ok(b"@import 'two.css';\n:root{--one:1}".to_vec())
            },
            "https://a.example/two.css" => Ok(b"@import 'one.css';:root{--two:2}".to_vec()),
            _ => Err("404".to_owned()),
         }
      };
      let cache = dir.join(CACHE_DIR);
      let css = "@import url(https://a.example/one.css);\n@import url(https://dead.example/x.css);\n:root{--own:0}";
      let report = fetch_imports(css, None, &cache, false, &fetch);
      assert_eq!(report.fetched.len(), 2);
      assert_eq!(report.failed.len(), 1);
      let again = fetch_imports(css, None, &cache, false, &fetch);
      assert_eq!(again.cached.len(), 2);
      assert_eq!(calls.borrow().len(), 4);
      let inlined = inline_cached(css, &dir, "one.theme.css");
      let two = inlined.find("--two").unwrap();
      let one = inlined.find("--one").unwrap();
      let own = inlined.find("--own").unwrap();
      assert!(two < one && one < own, "{inlined}");
      assert!(!inlined.contains("@import"));
      let _ = fs::remove_dir_all(&dir);
   }
}
