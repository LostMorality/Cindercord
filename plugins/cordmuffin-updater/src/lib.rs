//! Watches a plugin repository, the same kind Cindercord's Repositories page takes, and says when
//! it ships new builds of installed plugins or new plugins. Cindercord installs and updates them
//! from that page; this plugin only checks in the background and points there.

use std::collections::BTreeMap;

use sunbird::plugin::{
   host::{
      defer,
      now,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   plugins::{
      all,
      open_settings,
   },
   settings::{
      Kind,
      Spec,
      SwitchSpec,
   },
   storage,
   ui::toast,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "source",
      title = "Update source",
      description = "GitHub owner/repo or an https link to a plugin index",
      default = ""
   )]
   source:     String,
   #[setting(
      key = "autoCheck",
      title = "Check automatically",
      description = "Check at startup and every 6 hours",
      default = true
   )]
   auto_check: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Tick,
}

const EVERY_MS: u32 = 6 * 60 * 60 * 1000;
const FIRST_CHECK_MS: u32 = 30_000;
const SEEN: &str = "seen:";
const LAST: &str = "lastCheck";
/// Indexes list a few dozen plugins, so anything far larger is a wrong link.
const INDEX_LIMIT: usize = 1 << 20;

fn github_name(part: &str) -> bool {
   !part.is_empty()
      && part != "."
      && part != ".."
      && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn release_index(owner: &str, repo: &str) -> String {
   format!("https://github.com/{owner}/{repo}/releases/latest/download/external.json")
}

/// The index link for `input`, read the way the Repositories page reads it.
fn index_url(input: &str) -> Option<String> {
   let input = input.trim();
   if input.is_empty() || input.chars().any(char::is_whitespace) {
      return None;
   }
   if let Some(rest) = input.strip_prefix("https://") {
      let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
      if host.is_empty() {
         return None;
      }
      let path = path.split(['?', '#']).next().unwrap_or_default();
      let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
      if host.eq_ignore_ascii_case("github.com")
         && let [owner, repo] = segments.as_slice()
         && github_name(owner)
         && github_name(repo)
      {
         return Some(release_index(owner, repo.trim_end_matches(".git")));
      }
      return Some(input.to_owned());
   }
   match input.split_once('/') {
      Some((owner, repo)) if github_name(owner) && github_name(repo) => Some(release_index(owner, repo)),
      _ => None,
   }
}

fn label(url: &str) -> String {
   url.strip_prefix("https://github.com/")
      .and_then(|rest| rest.strip_suffix("/releases/latest/download/external.json"))
      .filter(|repo| repo.split('/').count() == 2)
      .unwrap_or(url)
      .to_owned()
}

/// A plugin's name without its file extension, lowercased, so index names and installed file
/// names compare.
fn stem(name: &str) -> String {
   let lower = name.trim().to_ascii_lowercase();
   lower
      .strip_suffix(".wasm")
      .or_else(|| lower.strip_suffix(".js"))
      .unwrap_or(&lower)
      .to_owned()
}

/// Each listed plugin and what identifies its current build: the sha256, else the version, else
/// the download link.
fn parse_index(body: &[u8]) -> Result<BTreeMap<String, String>, String> {
   let text = std::str::from_utf8(body).map_err(|_| "the index is not text".to_owned())?;
   let json = Value::parse(text).ok_or_else(|| "the index is not JSON".to_owned())?;
   let mut listed = BTreeMap::new();
   for item in json.items() {
      let Some(name) = item.get("name").and_then(|name| name.text()) else {
         continue;
      };
      let build = ["sha256", "version", "url"]
         .into_iter()
         .find_map(|key| item.get(key).and_then(|value| value.text()).filter(|value| !value.is_empty()))
         .unwrap_or_default();
      listed.insert(stem(&name), build);
   }
   if listed.is_empty() {
      return Err("the index lists no plugins".to_owned());
   }
   Ok(listed)
}

fn read_seen(url: &str) -> Option<BTreeMap<String, String>> {
   let json = Value::parse(&storage::get(&format!("{SEEN}{url}"))?)?;
   Some(
      json.entries()
         .into_iter()
         .filter_map(|(name, build)| Some((name, build.text()?)))
         .collect(),
   )
}

fn json_string(value: &str) -> String {
   let mut out = String::with_capacity(value.len() + 2);
   out.push('"');
   for c in value.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn write_seen(url: &str, listed: &BTreeMap<String, String>) {
   let body = listed
      .iter()
      .map(|(name, build)| format!("{}:{}", json_string(name), json_string(build)))
      .collect::<Vec<_>>()
      .join(",");
   if let Err(err) = storage::set(&format!("{SEEN}{url}"), &format!("{{{body}}}")) {
      write(Level::Warn, &format!("remembering {url}: {err}"));
   }
}

fn names(list: &[String]) -> String {
   const SHOWN: usize = 5;
   let mut text = list.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
   if list.len() > SHOWN {
      text.push_str(&format!(" and {} more", list.len() - SHOWN));
   }
   text
}

/// Checks the source once. `asked` is true when the user pressed Check now, so every outcome
/// is reported, not only news.
async fn check(asked: bool) {
   let source = Options::load().source;
   if source.trim().is_empty() {
      if asked {
         toast("Set an update source first");
      }
      return;
   }
   let Some(url) = index_url(&source) else {
      toast(&format!("{source}: give a GitHub owner/repo or an https:// link"));
      return;
   };
   let response = fetch(Request {
      method:  Method::Get,
      url:     url.clone(),
      headers: vec![("accept".to_owned(), "application/json".to_owned())],
      body:    None,
   })
   .await;
   let listed = match response {
      Ok(response) if response.status == 200 && response.body.len() <= INDEX_LIMIT => {
         parse_index(&response.body)
      },
      Ok(response) if response.status == 200 => Err("the index is too large".to_owned()),
      Ok(response) => Err(format!("HTTP {}", response.status)),
      Err(err) => Err(format!("{err:?}")),
   };
   let listed = match listed {
      Ok(listed) => listed,
      Err(err) => {
         write(Level::Warn, &format!("checking {url}: {err}"));
         if asked {
            toast(&format!("Couldn't check {}: {err}", label(&url)));
         }
         return;
      },
   };
   let _ = storage::set(LAST, &now().to_string());

   let installed: Vec<String> = all().iter().map(|plugin| stem(&plugin.name)).collect();
   let Some(seen) = read_seen(&url) else {
      write_seen(&url, &listed);
      let have = listed.keys().filter(|name| installed.contains(name)).count();
      toast(&format!(
         "Watching {} for updates: {} plugins, {have} installed",
         label(&url),
         listed.len()
      ));
      return;
   };

   let updated: Vec<String> = listed
      .iter()
      .filter(|(name, build)| installed.contains(name) && seen.get(*name).is_some_and(|old| old != *build))
      .map(|(name, _)| name.clone())
      .collect();
   let added: Vec<String> = listed
      .keys()
      .filter(|name| !seen.contains_key(*name) && !installed.contains(name))
      .cloned()
      .collect();
   write_seen(&url, &listed);

   let repo = label(&url);
   match (updated.is_empty(), added.is_empty()) {
      (false, _) => toast(&format!(
         "{repo} updated {}. Cindercord applies it from its Repositories page",
         names(&updated)
      )),
      (true, false) => toast(&format!("{repo} has new plugins: {}", names(&added))),
      (true, true) if asked => toast(&format!("{repo}: everything is up to date")),
      (true, true) => {},
   }
   if !updated.is_empty() && !added.is_empty() {
      toast(&format!("{repo} also has new plugins: {}", names(&added)));
   }
}

fn define_settings() {
   sunbird::plugin::settings::define(&[
      Spec {
         key:         "source".to_owned(),
         title:       "Update source".to_owned(),
         description: Some("GitHub owner/repo or an https link to a plugin index".to_owned()),
         kind:        Kind::Text(String::new()),
      },
      Spec {
         key:         "autoCheck".to_owned(),
         title:       "Check automatically".to_owned(),
         description: Some("Check at startup and every 6 hours".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "checkNow".to_owned(),
         title:       "Check now".to_owned(),
         description: None,
         kind:        Kind::Button(None),
      },
      Spec {
         key:         "openRepositories".to_owned(),
         title:       "Open Cindercord settings".to_owned(),
         description: Some("Add the same source under Repositories to install updates".to_owned()),
         kind:        Kind::Button(None),
      },
   ]);
}

struct CordmuffinUpdater;

#[sunbird_sdk::plugin(
   grants: [http, plugins],
   description: "Checks a plugin repository for updates to your installed plugins and new ones",
   version: "1.0.0",
   author: "Cindercord",
   tags: Hook,
   settings: Options,
)]
impl Plugin for CordmuffinUpdater {
   async fn init() -> Result<(), String> {
      define_settings();
      defer(Hook::Tick.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, id: u64) {
      if tag != Hook::Tick {
         return;
      }
      sleep(if id == 0 { FIRST_CHECK_MS } else { EVERY_MS }).await;
      if Options::load().auto_check {
         check(false).await;
      }
      defer(Hook::Tick.into(), 1);
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         "checkNow" => check(true).await,
         "openRepositories" => {
            if let Err(err) = open_settings() {
               toast(&format!("Couldn't open settings: {err}"));
            }
         },
         _ => {},
      }
   }
}
