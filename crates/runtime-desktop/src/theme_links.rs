//! Only update linked themes whose bytes still match the last install.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   fs,
   io::ErrorKind,
   path::Path,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

use phoenix_runtime::{
   atomic_file,
   fetch::{
      self,
      Request,
   },
   repos::sha256,
};
use phoenix_themes::{
   import::{
      self,
      ImportError,
      Imported,
   },
   read_contained_raw,
};
use serde::{
   Deserialize,
   Serialize,
};

use crate::looks;

const LINKS_FILE: &str = "theme-links.json";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Link {
   url:    String,
   sha256: String,
}

type Links = BTreeMap<String, Link>;

/// Taken while a theme file and its link change together, so an update can't
/// bring back a theme deleted while it downloaded.
fn turn() -> MutexGuard<'static, ()> {
   static TURN: Mutex<()> = Mutex::new(());
   TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A missing index is empty. Leave an unreadable one untouched.
fn read(themes: &Path) -> Option<Links> {
   let mut links = match fs::read(themes.with_file_name(LINKS_FILE))
      .and_then(|bytes| Ok(serde_json::from_slice::<Links>(&bytes)?))
   {
      Ok(links) => links,
      Err(err) if err.kind() == ErrorKind::NotFound => Links::new(),
      Err(err) => {
         log::warn!("{LINKS_FILE}: {err}");
         return None;
      },
   };
   links.retain(|_, link| link.url.starts_with("https://"));
   Some(links)
}

fn write(themes: &Path, links: &Links) {
   let saved = serde_json::to_vec_pretty(links)
      .map_err(Into::into)
      .and_then(|bytes| atomic_file::write_if_changed(&themes.with_file_name(LINKS_FILE), &bytes));
   if let Err(err) = saved {
      log::warn!("{LINKS_FILE}: {err}");
   }
}

fn record(themes: &Path, file: &str, link: Option<Link>) {
   let Some(mut links) = read(themes) else {
      return;
   };
   if let Some(link) = link {
      links.insert(file.to_owned(), link);
   } else if links.remove(file).is_none() {
      return;
   }
   write(themes, &links);
}

/// Only HTTPS imports are eligible for automatic updates.
pub fn save(themes: &Path, theme: &Imported, url: Option<&str>) -> Result<bool, ImportError> {
   let _turn = turn();
   let replaced = import::save(themes, theme)?;
   let link = url.filter(|url| url.starts_with("https://")).map(|url| {
      Link {
         url:    url.to_owned(),
         sha256: sha256(theme.text.as_bytes()),
      }
   });
   record(themes, &theme.file, link);
   Ok(replaced)
}

/// The files with a link.
pub fn files(themes: &Path) -> BTreeSet<String> {
   read(themes).unwrap_or_default().into_keys().collect()
}

/// Takes over `old` links by file, for the themes as they are now. `false`
/// when they have to be offered again.
pub fn adopt(themes: &Path, old: BTreeMap<String, String>) -> bool {
   let _turn = turn();
   let Some(mut links) = read(themes) else {
      return false;
   };
   for (file, url) in old {
      if !url.starts_with("https://") || links.contains_key(&file) {
         continue;
      }
      if let Ok(text) = read_contained_raw(themes, &file) {
         let sha256 = sha256(text.as_bytes());
         links.insert(file, Link { url, sha256 });
      }
   }
   write(themes, &links);
   true
}

/// Removes theme `file` from `themes` and forgets its link.
pub fn delete(themes: &Path, file: &str) -> Result<(), ImportError> {
   let _turn = turn();
   import::delete(themes, file)?;
   record(themes, file, None);
   Ok(())
}

/// What `url` serves, over https (or local-network http) and without
/// Discord's session.
pub fn download(url: &str) -> Result<Vec<u8>, String> {
   let allowed = |url: &str| url.starts_with("https://") || fetch::local_http(url);
   if !allowed(url) {
      return Err("Links must use https, or http on the local network".to_owned());
   }
   let request = Request {
      url:              url.to_owned(),
      method:           "GET".to_owned(),
      headers:          Vec::new(),
      body:             None,
      follow_redirects: false,
   };
   let response =
      fetch::send_within(request, allowed).map_err(|err| format!("Downloading: {err}"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("Downloading: HTTP {}", response.status));
   }
   Ok(response.body)
}

/// Updates every theme whose link serves something else by now, as Equicord's
/// online themes always show what their link has. The theme
/// watcher shows the new file when that theme is on.
pub fn update_all() {
   crate::gpui::themes::adopt_links();
   let themes = looks::themes_dir();
   let updated = update(&themes, download);
   if !updated.is_empty() {
      let links = read(&themes).unwrap_or_default();
      for file in &updated {
         if let Some(link) = links.get(file) {
            crate::gpui::themes::fetch_theme_imports(file, &link.url);
         }
      }
      phoenix_ui_desktop::notify("Themes updated", Some(&updated.join(", ")));
      crate::settings::refresh();
   }
}

fn update(themes: &Path, download: impl Fn(&str) -> Result<Vec<u8>, String>) -> Vec<String> {
   let mut updated = Vec::new();
   for (file, link) in read(themes).unwrap_or_default() {
      match update_one(themes, &file, &link, &download) {
         Ok(true) => updated.push(file),
         Ok(false) => {},
         Err(err) => log::info!("theme update: {file}: {err}"),
      }
   }
   updated
}

fn update_one(
   themes: &Path,
   file: &str,
   link: &Link,
   download: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<bool, String> {
   let unedited = || {
      read_contained_raw(themes, file)
         .ok()
         .filter(|text| sha256(text.as_bytes()) == link.sha256)
   };
   if unedited().is_none() {
      return Ok(false);
   }
   // Fetch errors can include the full URL, including a private query string.
   let bytes = download(&link.url).map_err(|_| "download failed")?;
   let mut theme = import::prepare(file, &bytes).map_err(|err| err.to_string())?;
   file.clone_into(&mut theme.file);
   let served = sha256(theme.text.as_bytes());
   if served == link.sha256 {
      return Ok(false);
   }
   let _turn = turn();
   // It may have been edited, deleted or imported again during the download.
   let mut links = read(themes).unwrap_or_default();
   let Some(current) = links.get_mut(file) else {
      return Ok(false);
   };
   if current != link || unedited().is_none() {
      return Ok(false);
   }
   import::save(themes, &theme).map_err(|err| err.to_string())?;
   current.sha256 = served;
   write(themes, &links);
   Ok(true)
}

#[cfg(test)]
mod tests {
   use std::path::PathBuf;

   use super::*;

   const URL: &str = "https://example.com/nord.theme.css";
   const FILE: &str = "nord.theme.css";
   const NONE: [&str; 0] = [];

   fn css(version: &str) -> String {
      format!("/**\n * @name Nord\n * @version {version}\n */\n:root {{ --bg-primary: #282a36; }}")
   }

   /// A themes folder with [`FILE`] 1.9.0 imported from `url`.
   fn imported(name: &str, url: Option<&str>) -> PathBuf {
      let home =
         std::env::temp_dir().join(format!("sunbird-theme-links-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      let themes = home.join("themes");
      let theme = import::prepare(FILE, css("1.9.0").as_bytes()).unwrap();
      assert!(!save(&themes, &theme, url).unwrap());
      themes
   }

   fn installed(themes: &Path) -> String {
      fs::read_to_string(themes.join(FILE)).unwrap()
   }

   fn done(themes: &Path) {
      fs::remove_dir_all(themes.parent().unwrap()).unwrap();
   }

   #[test]
   fn an_unreadable_index_survives_an_import() {
      let themes = imported("index", None);
      let index = themes.with_file_name(LINKS_FILE);
      fs::write(&index, "broken").unwrap();
      let theme = import::prepare(FILE, css("2.0.0").as_bytes()).unwrap();
      save(&themes, &theme, Some(URL)).unwrap();
      assert_eq!(fs::read_to_string(index).unwrap(), "broken");
      done(&themes);
   }

   #[test]
   fn takes_whatever_theme_the_link_serves() {
      let themes = imported("version", Some(URL));
      assert_eq!(update(&themes, |_| Ok(css("1.9.0").into_bytes())), NONE);
      for served in ["<html></html>", "/** @version 2.0.0 */ body { color: red }"] {
         assert_eq!(update(&themes, |_| Ok(served.as_bytes().to_vec())), NONE);
      }
      assert_eq!(update(&themes, |_| Err("offline".to_owned())), NONE);
      assert_eq!(installed(&themes), css("1.9.0"));

      // Twice, as the link has to hold for the file the first one saved.
      for served in [
         css("1.9.0").replace("282a36", "000000"),
         css("1.8.9"),
         css("2.0.0").replace(" * @version 2.0.0\n", ""),
      ] {
         let updated = update(&themes, |url| {
            assert_eq!(url, URL);
            Ok(served.clone().into_bytes())
         });
         assert_eq!(updated, [FILE]);
         assert_eq!(installed(&themes), served);
      }
      done(&themes);
   }

   #[test]
   fn cached_imports_are_no_edit() {
      let themes = imported("imports", None);
      let sheet = "https://example.com/base.css";
      let with_import = |version| format!("@import url(\"{sheet}\");\n{}", css(version));
      let theme = import::prepare(FILE, with_import("1.9.0").as_bytes()).unwrap();
      save(&themes, &theme, Some(URL)).unwrap();
      let cache = themes.join(phoenix_themes::imports::CACHE_DIR);
      let sheets = |_: &str| Ok(b":root { --text-normal: #ffffff; }".to_vec());
      phoenix_themes::imports::fetch_imports(&theme.text, None, &cache, false, &sheets);
      assert_ne!(
         phoenix_themes::read_contained_theme(&themes, FILE).unwrap(),
         installed(&themes)
      );
      assert_eq!(
         update(&themes, |_| Ok(with_import("2.0.0").into_bytes())),
         [FILE]
      );
      assert_eq!(installed(&themes), with_import("2.0.0"));
      done(&themes);
   }

   #[test]
   fn leaves_an_edited_theme_alone() {
      let themes = imported("edited", Some(URL));
      let edited = css("1.9.0").replace("282a36", "101010");
      // Edited while the update downloads, then before one starts.
      let updated = update(&themes, |_| {
         fs::write(themes.join(FILE), &edited).unwrap();
         Ok(css("2.0.0").into_bytes())
      });
      assert_eq!(updated, NONE);
      assert_eq!(
         update(&themes, |_| panic!("downloaded an edited theme")),
         NONE
      );
      assert_eq!(installed(&themes), edited);
      done(&themes);
   }

   #[test]
   fn a_theme_deleted_during_its_update_stays_deleted() {
      let themes = imported("deleted", Some(URL));
      let updated = update(&themes, |_| {
         delete(&themes, FILE).unwrap();
         Ok(css("2.0.0").into_bytes())
      });
      assert_eq!(updated, NONE);
      assert!(!themes.join(FILE).exists());
      assert_eq!(read(&themes).unwrap(), Links::new());
      done(&themes);
   }

   #[test]
   fn takes_over_the_links_kept_before() {
      let themes = imported("adopted", None);
      let old = [FILE, "gone.theme.css"].map(|file| (file.to_owned(), URL.to_owned()));
      assert!(adopt(&themes, BTreeMap::from(old)));
      assert_eq!(files(&themes), BTreeSet::from([FILE.to_owned()]));
      assert_eq!(update(&themes, |_| Ok(css("2.0.0").into_bytes())), [FILE]);
      done(&themes);
   }

   #[test]
   fn follows_only_the_https_link_it_came_from_last() {
      let themes = imported("local", Some("http://192.168.0.2/nord.theme.css"));
      assert_eq!(read(&themes).unwrap(), Links::new());
      let theme = import::prepare(FILE, css("1.9.0").as_bytes()).unwrap();
      save(&themes, &theme, Some(URL)).unwrap();
      assert_eq!(read(&themes).unwrap()[FILE].url, URL);
      // A local reinstall can have identical bytes but no longer follows the URL.
      let result = update(&themes, |_| {
         save(&themes, &theme, None).unwrap();
         Ok(css("2.0.0").into_bytes())
      });
      assert_eq!(result, NONE);
      assert_eq!(installed(&themes), css("1.9.0"));
      assert_eq!(read(&themes).unwrap(), Links::new());
      done(&themes);
   }
}
