//! Mirrors the themes a user set up in Equicord: its `themes` folder (plain
//! `.css` files included), its online theme links, and which of them it has
//! switched on.
//!
//! Equicord's files are only ever read. Copies land in Sunbird's themes
//! folder under the same names, links under a name from their `@name`, and a
//! small state file beside them remembers what came from where, so a theme
//! the user made themselves is never overwritten and a choice made in Sunbird
//! is only replaced when Equicord's own choice changes.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   fs,
   path::{
      Path,
      PathBuf,
   },
};

use base64::{
   Engine as _,
   prelude::BASE64_STANDARD,
};
use serde::{
   Deserialize,
   Serialize,
};

use crate::{
   import::{
      self,
      MAX_THEME_BYTES,
   },
   imports::{
      self,
      FetchReport,
      write_atomic,
   },
   spec::ThemeSpec,
   store::valid_theme_file,
};

/// The state file inside the themes folder.
pub const STATE_FILE: &str = ".equicord-sync.json";
/// The most theme links fetched per sync.
const MAX_LINKS: usize = 32;
/// The most local themes copied per sync.
const MAX_LOCAL: usize = 256;

/// When Equicord shows a theme, from its `themeActivationModes`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActivationMode {
   #[default]
   Always,
   Light,
   Dark,
}

/// The theme settings read from Equicord's `settings.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EquicordThemes {
   /// Local theme files switched on, by file name.
   pub enabled:       Vec<String>,
   /// Online theme links, `@light `/`@dark ` prefixes dropped.
   pub links:         Vec<String>,
   /// Links switched on.
   pub enabled_links: Vec<String>,
   /// Per-theme activation modes, by file name or link.
   pub modes:         BTreeMap<String, ActivationMode>,
   /// Whether online themes are allowed at all.
   pub online:        bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSettings {
   #[serde(default)]
   enabled_themes:         Vec<String>,
   #[serde(default)]
   theme_links:            Vec<String>,
   #[serde(default)]
   enabled_theme_links:    Vec<String>,
   #[serde(default)]
   theme_activation_modes: BTreeMap<String, String>,
   #[serde(default = "yes")]
   enable_online_themes:   bool,
}

const fn yes() -> bool {
   true
}

/// What Sunbird's theme choice should become after a sync.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Activation {
   /// Leave whatever is applied.
   #[default]
   Keep,
   /// Apply this file from the themes folder.
   Turn(String),
   /// Equicord switched every theme off since the last sync.
   Off,
}

/// What a sync did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
   /// Files written into the themes folder.
   pub copied:     Vec<String>,
   /// Files already up to date.
   pub unchanged:  usize,
   /// Themes or links skipped, with why.
   pub skipped:    Vec<(String, String)>,
   pub activation: Activation,
   /// The `@import`s of the mirrored themes.
   pub imports:    FetchReport,
   /// The activation mode Equicord gives the theme to turn on.
   pub mode:       ActivationMode,
}

/// What the last sync saw, kept in [`STATE_FILE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SyncState {
   /// Files this sync wrote, so it may overwrite them later.
   #[serde(default)]
   mirrored: BTreeSet<String>,
   /// Which file each link was saved as.
   #[serde(default)]
   links:    BTreeMap<String, String>,
   /// The files Equicord had switched on last time, `None` before the
   /// first sync.
   #[serde(default)]
   enabled:  Option<Vec<String>>,
}

/// Equicord's data folder for this user, if the platform has one.
#[must_use]
pub fn equicord_dir() -> Option<PathBuf> {
   let env = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty()).map(PathBuf::from);
   let base = if cfg!(windows) {
      env("APPDATA")?
   } else if cfg!(target_os = "macos") {
      env("HOME")?.join("Library").join("Application Support")
   } else {
      env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|home| home.join(".config")))?
   };
   Some(base.join("Equicord"))
}

fn link_target(link: &str) -> &str {
   let link = link.trim();
   for prefix in ["@light ", "@dark "] {
      if let Some(rest) = link.strip_prefix(prefix) {
         return rest.trim();
      }
   }
   link
}

fn parse_mode(value: &str) -> ActivationMode {
   match value {
      "light" => ActivationMode::Light,
      "dark" => ActivationMode::Dark,
      _ => ActivationMode::Always,
   }
}

/// Reads the theme settings from `settings/settings.json` under `equicord`.
pub fn read_settings(equicord: &Path) -> Result<EquicordThemes, String> {
   let path = equicord.join("settings").join("settings.json");
   let text = fs::read_to_string(&path).map_err(|err| format!("reading Equicord settings: {err}"))?;
   let raw: RawSettings =
      serde_json::from_str(&text).map_err(|err| format!("reading Equicord settings: {err}"))?;
   let links: Vec<String> = raw
      .theme_links
      .iter()
      .map(|link| link_target(link).to_owned())
      .filter(|link| link.starts_with("https://"))
      .collect();
   let enabled_links = raw
      .enabled_theme_links
      .iter()
      .map(|link| link_target(link).to_owned())
      .filter(|link| links.contains(link))
      .collect();
   Ok(EquicordThemes {
      enabled: raw.enabled_themes,
      links,
      enabled_links,
      modes: raw
         .theme_activation_modes
         .iter()
         .map(|(theme, mode)| (link_target(theme).to_owned(), parse_mode(mode)))
         .collect(),
      online: raw.enable_online_themes,
   })
}

/// The data folders of the Vencord-family mods and apps on this PC.
///
/// Equicord comes first, then Vencord (one folder each, shared by Discord,
/// PTB, Canary and Development), then Equibop and Vesktop. Only folders with
/// a settings file count.
#[must_use]
pub fn client_dirs() -> Vec<PathBuf> {
   let Some(base) = equicord_dir().and_then(|dir| dir.parent().map(Path::to_path_buf)) else {
      return Vec::new();
   };
   ["Equicord", "Vencord", "equibop", "vesktop"]
      .into_iter()
      .map(|name| base.join(name))
      .filter(|dir| dir.join("settings").join("settings.json").is_file())
      .collect()
}

/// The themes folder of `BetterDiscord`, if it has one.
#[must_use]
pub fn betterdiscord_themes() -> Option<PathBuf> {
   let dir = equicord_dir()?
      .parent()?
      .join("BetterDiscord")
      .join("themes");
   dir.is_dir().then_some(dir)
}

/// The Quick CSS a client at `root` keeps, and whether it is switched on,
/// unless it is empty or too large.
#[must_use]
pub fn quick_css(root: &Path) -> Option<(String, bool)> {
   let path = root.join("settings").join("quickCss.css");
   if fs::metadata(&path).ok()?.len() > MAX_THEME_BYTES as u64 {
      return None;
   }
   let css = fs::read_to_string(path)
      .ok()
      .filter(|css| !css.trim().is_empty())?;
   let on = fs::read_to_string(root.join("settings").join("settings.json"))
      .ok()
      .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
      .and_then(|settings| {
         settings
            .get("useQuickCss")
            .and_then(serde_json::Value::as_bool)
      })
      .unwrap_or(true);
   Some((css, on))
}

/// The names of the plugins switched on in the settings of the client at
/// `root`.
#[must_use]
pub fn enabled_plugins(root: &Path) -> Vec<String> {
   let Some(settings) = fs::read_to_string(root.join("settings").join("settings.json"))
      .ok()
      .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
   else {
      return Vec::new();
   };
   let mut out: Vec<String> = settings
      .get("plugins")
      .and_then(serde_json::Value::as_object)
      .into_iter()
      .flatten()
      .filter(|(_, plugin)| {
         plugin.get("enabled").and_then(serde_json::Value::as_bool) == Some(true)
      })
      .map(|(name, _)| name.clone())
      .collect();
   out.sort();
   out
}

/// The name a client's data folder from [`client_dirs`] is shown as.
#[must_use]
pub fn client_name(root: &Path) -> &'static str {
   match root.file_name().and_then(|name| name.to_str()) {
      Some(name) if name.eq_ignore_ascii_case("vencord") => "Vencord",
      Some(name) if name.eq_ignore_ascii_case("equibop") => "Equibop",
      Some(name) if name.eq_ignore_ascii_case("vesktop") => "Vesktop",
      _ => "Equicord",
   }
}

/// Copies the theme files in `folder` into `themes_dir` like [`sync`] does.
///
/// It follows no choice of theme: it is for the clients after the first and
/// `BetterDiscord`. Names in `taken` are skipped and the names seen are added
/// to it, so a theme two clients share is copied once.
pub fn copy_themes(
   folder: &Path,
   themes_dir: &Path,
   taken: &mut BTreeSet<String>,
) -> Result<SyncReport, String> {
   fs::create_dir_all(themes_dir).map_err(|err| format!("creating the themes folder: {err}"))?;
   let mut state = load_state(themes_dir);
   let mut report = SyncReport::default();
   for name in themes_in(folder) {
      if !taken.insert(name.clone()) {
         continue;
      }
      let path = folder.join(&name);
      match fs::read(&path) {
         Ok(bytes) if bytes.len() > MAX_THEME_BYTES => {
            report
               .skipped
               .push((name, format!("larger than {MAX_THEME_BYTES} bytes")));
         },
         Ok(bytes) if std::str::from_utf8(&bytes).is_ok() => {
            mirror(themes_dir, &name, &bytes, &mut state, &mut report);
         },
         Ok(_) => report.skipped.push((name, "not UTF-8 text".to_owned())),
         Err(err) => report.skipped.push((name, err.to_string())),
      }
   }
   if !report.copied.is_empty() {
      save_state(themes_dir, &state)?;
   }
   Ok(report)
}

/// The theme files in Equicord's `themes` folder, by name.
#[must_use]
pub fn local_themes(equicord: &Path) -> Vec<String> {
   themes_in(&equicord.join("themes"))
}

fn themes_in(folder: &Path) -> Vec<String> {
   let mut out: Vec<String> = fs::read_dir(folder)
      .into_iter()
      .flatten()
      .flatten()
      .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
      .filter_map(|entry| entry.file_name().into_string().ok())
      .filter(|name| name.to_ascii_lowercase().ends_with(".css") && valid_theme_file(name))
      .collect();
   out.sort();
   out.truncate(MAX_LOCAL);
   out
}

/// The themes folder's files that came from Equicord's theme links, each with
/// its link.
#[must_use]
pub fn linked_files(themes_dir: &Path) -> BTreeMap<String, String> {
   load_state(themes_dir)
      .links
      .into_iter()
      .map(|(link, file)| (file, link))
      .collect()
}

fn load_state(themes_dir: &Path) -> SyncState {
   fs::read_to_string(themes_dir.join(STATE_FILE))
      .ok()
      .and_then(|text| serde_json::from_str(&text).ok())
      .unwrap_or_default()
}

fn save_state(themes_dir: &Path, state: &SyncState) -> Result<(), String> {
   let text = serde_json::to_string_pretty(state).map_err(|err| err.to_string())?;
   write_atomic(&themes_dir.join(STATE_FILE), text.as_bytes()).map_err(|err| err.to_string())
}

/// Writes `bytes` as `file` unless the same bytes are there already, or a
/// different file of that name exists that no sync wrote.
fn mirror(
   themes_dir: &Path,
   file: &str,
   bytes: &[u8],
   state: &mut SyncState,
   report: &mut SyncReport,
) -> bool {
   let target = themes_dir.join(file);
   match fs::read(&target) {
      Ok(existing) if existing == bytes => {
         state.mirrored.insert(file.to_owned());
         report.unchanged += 1;
         return true;
      },
      Ok(_) if !state.mirrored.contains(file) => {
         report
            .skipped
            .push((file.to_owned(), "a different theme of that name is already installed".to_owned()));
         return false;
      },
      _ => {},
   }
   match write_atomic(&target, bytes) {
      Ok(()) => {
         state.mirrored.insert(file.to_owned());
         report.copied.push(file.to_owned());
         true
      },
      Err(err) => {
         report.skipped.push((file.to_owned(), err.to_string()));
         false
      },
   }
}

/// The theme's text from an Equicord theme library page, whose
/// `/api/<id>` download has been failing: the page carries the file as
/// base64 in its `content` field.
fn library_page_theme(page: &[u8]) -> Option<Vec<u8>> {
   let text = std::str::from_utf8(page).ok()?;
   for marker in ["\"content\":\"", "\\\"content\\\":\\\""] {
      if let Some(at) = text.find(marker) {
         let rest = &text[at + marker.len()..];
         let end = rest.find(['"', '\\'])?;
         return BASE64_STANDARD.decode(&rest[..end]).ok();
      }
   }
   None
}

/// Downloads a theme link, falling back to the library page for an
/// `themes.equicord.org/api/<id>` link.
fn download(link: &str, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
   let direct = fetch(link);
   let Err(err) = direct else {
      return direct;
   };
   let id = link
      .strip_prefix("https://themes.equicord.org/api/")
      .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
   let Some(id) = id else {
      return Err(err);
   };
   let page = fetch(&format!("https://themes.equicord.org/theme/{id}"))?;
   library_page_theme(&page).ok_or(err)
}

/// A free file name for a link's theme: its `@name`, else the link, made
/// unique against files no sync wrote.
fn link_file(link: &str, text: &str, themes_dir: &Path, state: &SyncState) -> String {
   let meta = ThemeSpec::parse_meta("link.theme.css", text).unwrap_or_default();
   let first = if meta.name.trim().is_empty() {
      import::theme_file_name(link, "")
   } else {
      import::theme_file_name(&format!("{}.css", meta.name.trim()), "")
   };
   let stem = first.trim_end_matches(".theme.css").to_owned();
   let mut file = first;
   let mut n = 2;
   while themes_dir.join(&file).exists() && !state.mirrored.contains(&file) && n < 100 {
      file = format!("{stem}-{n}.theme.css");
      n += 1;
   }
   file
}

/// Copies Equicord's local themes and downloads its theme links into
/// `themes_dir`, fetches their `@import`s, and says which theme to apply.
///
/// The choice follows Equicord only when its enabled set changed since the
/// last sync, or on the first sync when it has one on; otherwise
/// [`Activation::Keep`]. With several on, the first local one wins (Sunbird
/// shows one theme at a time).
pub fn sync(
   equicord: &Path,
   themes_dir: &Path,
   fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<SyncReport, String> {
   let settings = read_settings(equicord)?;
   fs::create_dir_all(themes_dir).map_err(|err| format!("creating the themes folder: {err}"))?;
   let mut state = load_state(themes_dir);
   let mut report = SyncReport::default();
   let mut synced = Vec::new();

   for name in local_themes(equicord) {
      let path = equicord.join("themes").join(&name);
      let too_big = fs::metadata(&path).map_or(true, |meta| meta.len() > MAX_THEME_BYTES as u64);
      if too_big {
         report
            .skipped
            .push((name, format!("missing or larger than {MAX_THEME_BYTES} bytes")));
         continue;
      }
      match fs::read(&path) {
         Ok(bytes) if std::str::from_utf8(&bytes).is_ok() => {
            if mirror(themes_dir, &name, &bytes, &mut state, &mut report) {
               synced.push(name);
            }
         },
         Ok(_) => report.skipped.push((name, "not UTF-8 text".to_owned())),
         Err(err) => report.skipped.push((name, err.to_string())),
      }
   }

   let mut link_files = BTreeMap::new();
   if settings.online {
      for link in settings.links.iter().take(MAX_LINKS) {
         let known = state.links.get(link).cloned();
         let text = match download(link, fetch) {
            Ok(bytes) if bytes.len() > MAX_THEME_BYTES => {
               Err(format!("larger than {MAX_THEME_BYTES} bytes"))
            },
            Ok(bytes) => String::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_owned()),
            Err(err) => Err(err),
         };
         match text {
            Ok(text) => {
               let file = known.unwrap_or_else(|| link_file(link, &text, themes_dir, &state));
               if mirror(themes_dir, &file, text.as_bytes(), &mut state, &mut report) {
                  state.links.insert(link.clone(), file.clone());
                  link_files.insert(link.clone(), file.clone());
                  synced.push(file);
               }
            },
            Err(err) => {
               // An earlier copy stays usable.
               if let Some(file) = known.filter(|file| themes_dir.join(file).is_file()) {
                  link_files.insert(link.clone(), file);
               }
               report.skipped.push((link.clone(), err));
            },
         }
      }
   }

   let cache = themes_dir.join(imports::CACHE_DIR);
   for file in &synced {
      if let Ok(text) = fs::read_to_string(themes_dir.join(file)) {
         let fetched = imports::fetch_imports(&text, None, &cache, true, fetch);
         report.imports.fetched.extend(fetched.fetched);
         report.imports.cached.extend(fetched.cached);
         report.imports.failed.extend(fetched.failed);
      }
   }
   report.imports.cached.sort();
   report.imports.cached.dedup();

   let mut wanted: Vec<String> = settings
      .enabled
      .iter()
      .filter(|name| synced.contains(name) || themes_dir.join(name.as_str()).is_file() && state.mirrored.contains(*name))
      .cloned()
      .collect();
   wanted.extend(
      settings
         .enabled_links
         .iter()
         .filter_map(|link| link_files.get(link).cloned()),
   );
   let changed = state.enabled.as_ref() != Some(&wanted);
   report.activation = match (changed, wanted.first()) {
      (true, Some(file)) => Activation::Turn(file.clone()),
      (true, None) if state.enabled.is_some() => Activation::Off,
      _ => Activation::Keep,
   };
   if let Activation::Turn(file) = &report.activation {
      let link = link_files
         .iter()
         .find_map(|(link, saved)| (saved == file).then_some(link.as_str()));
      report.mode = settings
         .modes
         .get(file.as_str())
         .or_else(|| link.and_then(|link| settings.modes.get(link)))
         .copied()
         .unwrap_or_default();
   }
   state.enabled = Some(wanted);
   save_state(themes_dir, &state)?;
   Ok(report)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn scratch(name: &str) -> PathBuf {
      let dir = std::env::temp_dir().join(format!("sb-equicord-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&dir);
      dir
   }

   #[test]
   fn reads_other_clients() {
      let root = scratch("clients");
      let themes = root.join("sunbird-themes");
      equicord_fixture(&root.join("vencord"), "[]");
      fs::write(
         root.join("vencord").join("settings").join("quickCss.css"),
         ".a{color:red}",
      )
      .unwrap();
      fs::write(
         root.join("vencord").join("settings").join("settings.json"),
         r#"{"useQuickCss": false, "plugins": {"NoTrack": {"enabled": true}, "Off": {"enabled": false}, "ClearURLs": {"enabled": true}}}"#,
      )
      .unwrap();
      assert_eq!(
         quick_css(&root.join("vencord")),
         Some((".a{color:red}".to_owned(), false))
      );
      assert_eq!(enabled_plugins(&root.join("vencord")), [
         "ClearURLs",
         "NoTrack"
      ]);
      assert_eq!(quick_css(&root.join("missing")), None);

      let mut taken = BTreeSet::new();
      let report = copy_themes(&root.join("vencord").join("themes"), &themes, &mut taken).unwrap();
      assert_eq!(report.copied, ["Named.theme.css", "Plain.css"]);
      assert_eq!(report.activation, Activation::Keep);
      // A copied theme follows the client's newer file; one the user made is
      // kept.
      fs::write(themes.join("Plain.css"), "mine").unwrap();
      fs::write(root.join("vencord").join("themes").join("Plain.css"), "new").unwrap();
      let again = copy_themes(
         &root.join("vencord").join("themes"),
         &themes,
         &mut BTreeSet::new(),
      )
      .unwrap();
      assert!(again.copied.contains(&"Plain.css".to_owned()));
      fs::write(themes.join("Own.css"), "mine").unwrap();
      fs::write(
         root.join("vencord").join("themes").join("Own.css"),
         "theirs",
      )
      .unwrap();
      let clash = copy_themes(
         &root.join("vencord").join("themes"),
         &themes,
         &mut BTreeSet::new(),
      )
      .unwrap();
      assert_eq!(fs::read_to_string(themes.join("Own.css")).unwrap(), "mine");
      assert_eq!(clash.skipped.len(), 1);
      // A name an earlier client claimed is left alone.
      let skipped = copy_themes(&root.join("vencord").join("themes"), &themes, &mut taken).unwrap();
      assert_eq!(
         skipped.copied.len() + skipped.unchanged + skipped.skipped.len(),
         1
      );
      assert_eq!(client_name(&root.join("vesktop")), "Vesktop");
      fs::remove_dir_all(&root).unwrap();
   }

   fn equicord_fixture(root: &Path, enabled: &str) {
      fs::create_dir_all(root.join("themes")).unwrap();
      fs::create_dir_all(root.join("settings")).unwrap();
      fs::write(
         root.join("themes").join("Plain.css"),
         ":root{--bg-primary:#101010}",
      )
      .unwrap();
      fs::write(
         root.join("themes").join("Named.theme.css"),
         "@import url(https://x.example/main.css);\n:root{--accent:#ff0000}",
      )
      .unwrap();
      fs::write(root.join("themes").join("notes.txt"), "skip").unwrap();
      fs::write(
         root.join("settings").join("settings.json"),
         format!(
            r#"{{"enabledThemes":[{enabled}],"themeLinks":["@dark https://themes.equicord.org/api/7","http://plain.example/x.css"],"enabledThemeLinks":[],"themeActivationModes":{{"Plain.css":"dark"}},"enableOnlineThemes":true}}"#
         ),
      )
      .unwrap();
   }

   #[test]
   fn mirrors_files_links_and_the_choice() {
      let root = scratch("root");
      let themes = scratch("themes");
      equicord_fixture(&root, r#""Plain.css""#);
      fs::create_dir_all(&themes).unwrap();
      fs::write(themes.join("Named.theme.css"), "mine").unwrap();
      let fetch = |url: &str| -> Result<Vec<u8>, String> {
         match url {
            "https://themes.equicord.org/api/7" => Err("HTTP 500".to_owned()),
            "https://themes.equicord.org/theme/7" => {
               Ok(br#"<script>{"name":"x","content":"LyoqIEBuYW1lIExpbmtlZCAqLwo6cm9vdHstLWJnLXByaW1hcnk6IzIwMjAyMH0="}</script>"#.to_vec())
            },
            _ => Err("offline".to_owned()),
         }
      };
      let settings = read_settings(&root).unwrap();
      assert_eq!(settings.links, ["https://themes.equicord.org/api/7"]);
      assert_eq!(settings.modes.get("Plain.css"), Some(&ActivationMode::Dark));

      let report = sync(&root, &themes, &fetch).unwrap();
      assert!(report.copied.contains(&"Plain.css".to_owned()), "{report:?}");
      assert!(report.copied.contains(&"Linked.theme.css".to_owned()), "{report:?}");
      assert_eq!(fs::read_to_string(themes.join("Named.theme.css")).unwrap(), "mine");
      assert_eq!(report.activation, Activation::Turn("Plain.css".to_owned()));
      assert_eq!(report.mode, ActivationMode::Dark);

      let again = sync(&root, &themes, &fetch).unwrap();
      assert_eq!(again.copied, [] as [std::string::String; 0]);
      assert_eq!(again.activation, Activation::Keep);

      equicord_fixture(&root, "");
      let off = sync(&root, &themes, &fetch).unwrap();
      assert_eq!(off.activation, Activation::Off);
      let _ = fs::remove_dir_all(&root);
      let _ = fs::remove_dir_all(&themes);
   }
}
