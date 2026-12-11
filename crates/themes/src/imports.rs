//! `@import` follow: a theme's imported stylesheets (`ClearVision`'s
//! `main.css`, system24's `midnight.css`, Google Fonts) fetched once over
//! `https` into a cache folder beside the themes, then inlined where each
//! `@import` stood whenever the theme is read, without touching the network.
//!
//! The fetch is the caller's, so this crate never opens a socket. Imports
//! nest at most [`MAX_DEPTH`] deep and a loop is cut where it closes.

use std::{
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
pub const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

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
fn statement_end(bytes: &[u8], mut i: usize) -> usize {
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
      } else if !rule
         .get(..8)
         .is_some_and(|at| at.eq_ignore_ascii_case("@charset"))
         && !rule
            .get(..10)
            .is_some_and(|at| at.eq_ignore_ascii_case("@namespace"))
         && !(rule
            .get(..6)
            .is_some_and(|at| at.eq_ignore_ascii_case("@layer"))
            && rule.ends_with(';'))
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
      let text = if have && (!refresh || is_fresh(&path)) {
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
               match String::from_utf8(bytes) {
                  Ok(text) => {
                     match write_atomic(&path, text.as_bytes()) {
                        Ok(()) => report.fetched.push(url.clone()),
                        Err(err) => report.failed.push((url.clone(), err.to_string())),
                     }
                     Some(text)
                  },
                  Err(_) => {
                     report.failed.push((url.clone(), "not UTF-8 text".to_owned()));
                     fs::read_to_string(&path).ok()
                  },
               }
            },
            Err(err) => {
               report.failed.push((url.clone(), err));
               fs::read_to_string(&path).ok()
            },
         }
      };
      if let Some(text) = text {
         let nested: Vec<_> = find_imports(&text, Some(&url))
            .into_iter()
            .filter_map(|rule| rule.url)
            .collect();
         queue.extend(nested.into_iter().rev().map(|next| (next, depth + 1)));
      }
   }
   report
}

/// `css` with each `@import` replaced by its cached sheet, nested ones too.
/// Uncached or non-`https` imports are dropped; nothing is fetched.
#[must_use]
pub fn inline_cached(css: &str, base: Option<&str>, cache: &Path) -> String {
   let mut stack = Vec::new();
   let mut budget = MAX_IMPORTS;
   inline(css, base, cache, 0, &mut stack, &mut budget)
}

fn inline(
   css: &str,
   base: Option<&str>,
   cache: &Path,
   depth: usize,
   stack: &mut Vec<String>,
   budget: &mut usize,
) -> String {
   let rules = find_imports(css, base);
   if rules.is_empty() {
      return css.to_owned();
   }
   let mut out = String::with_capacity(css.len());
   let mut copied = 0;
   for rule in rules {
      out.push_str(&css[copied..rule.span.0]);
      copied = rule.span.1;
      let Some(url) = rule.url else {
         continue;
      };
      if depth >= MAX_DEPTH || *budget == 0 || stack.contains(&url) {
         continue;
      }
      let Ok(text) = fs::read_to_string(cache_path(cache, &url)) else {
         continue;
      };
      *budget -= 1;
      stack.push(url.clone());
      let body = inline(&text, Some(&url), cache, depth + 1, stack, budget);
      stack.pop();
      out.push('\n');
      out.push_str(&body);
      // An imported sheet missing its last `}` or `;` must not eat ours.
      out.push_str("\n;\n");
   }
   out.push_str(&css[copied..]);
   out
}

#[cfg(test)]
mod tests {
   use std::cell::RefCell;

   use super::*;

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
      let css = "@import url(https://a.example/one.css);\n@import url(https://dead.example/x.css);\n:root{--own:0}";
      let report = fetch_imports(css, None, &dir, false, &fetch);
      assert_eq!(report.fetched.len(), 2);
      assert_eq!(report.failed.len(), 1);
      let again = fetch_imports(css, None, &dir, false, &fetch);
      assert_eq!(again.cached.len(), 2);
      assert_eq!(calls.borrow().len(), 4);
      let inlined = inline_cached(css, None, &dir);
      let two = inlined.find("--two").unwrap();
      let one = inlined.find("--one").unwrap();
      let own = inlined.find("--own").unwrap();
      assert!(two < one && one < own, "{inlined}");
      assert!(!inlined.contains("@import"));
      let _ = fs::remove_dir_all(&dir);
   }
}
