//! The Themes tab: a custom color and the themes folder's files with a switch
//! each, and the buttons that import, edit, delete and reveal them. One theme shows at a
//! time, as `themes.json` keeps one, so turning one on turns the others off. A theme
//! with `@param` tags gets a gear, whose dialog saves what is picked in
//! `themes.json`.
//!
//! Like Equicord's tab it counts the themes, searches and filters them, lists
//! pinned ones first and links each theme's website and Discord server.
//! Themes from a link (an Equicord theme link or "+ URL") are online themes,
//! fetched again on each start.

use std::{
   collections::BTreeMap,
   io::Read as _,
   path::Path,
   sync::{
      Arc,
      Mutex,
      Once,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
   time::Duration,
};

use phoenix_runtime::{
   Align,
   DialogSize,
   PageControl,
   PageEvent,
   PageKind,
   PageNode,
   Platform as _,
   SelectEntry,
   SliderMark,
   Space,
   TextStyle,
   fetch::{
      self,
      Request,
   },
};
use phoenix_themes::{
   Param,
   ParamKind,
   Picked,
   archive,
   equicord::{
      self,
      Activation,
   },
   import,
   imports,
   params::{
      parse_hex,
      to_hex,
   },
};
use serde::{
   Deserialize,
   Serialize,
};
use serde_json::Value;

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   RawDiv,
   ThemeFilter,
   UiState,
   matches_query,
   plugins::{
      GEAR_SVG,
      card_text,
      frame,
      grid,
   },
   svg_any,
};
use crate::{
   gpui_theme::{
      self,
      ThemeFile,
   },
   icon_packs,
   looks::{
      self,
      Owner,
   },
   mana_theme::{
      self,
      CUSTOM_COLOR,
   },
   theme_links,
};

/// What the last action did, shown above the themes until the next one.
enum Notice {
   Done(String),
   Failed(String),
}

static NOTICE: Mutex<Option<Notice>> = Mutex::new(None);

/// Shows `result` on the tab, and a failure as a toast too in case the page
/// is gone, then redraws the page.
fn report(result: Result<String, String>) {
   let notice = match result {
      Ok(done) => {
         log::info!("sunbird themes: {done}");
         Notice::Done(done)
      },
      Err(err) => {
         log::warn!("sunbird themes: {err}");
         phoenix_ui_desktop::toast(&err);
         Notice::Failed(err)
      },
   };
   *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(notice);
   crate::settings::refresh();
}

/// Turns `file` on, replacing the theme showing, or off, back to Discord's
/// own colors. Applying writes `themes.json`, so it runs off the UI thread.
pub(super) fn toggle(file: String, on: bool) {
   std::thread::spawn(move || {
      let result = if on {
         fetch_missing_imports(&file);
         looks::apply_file(Owner::Settings, &file).map(|()| format!("Theme {file} on"))
      } else if looks::active_file().as_deref() == Some(file.as_str()) {
         looks::clear_theme();
         Ok(format!("Theme {file} off"))
      } else {
         Ok(format!("Theme {file} is off"))
      };
      report(result);
   });
}

fn delete(file: String) {
   std::thread::spawn(move || {
      if looks::active_file().as_deref() == Some(file.as_str()) {
         looks::clear_theme();
      }
      // Held until the file is gone, so the theme's dialog closes here, or
      // one opening meanwhile finds the file missing and never shows.
      let opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
      let shown = {
         let mut slot = SETTINGS.lock().unwrap_or_else(PoisonError::into_inner);
         if slot.as_ref().is_some_and(|settings| settings.file == file) {
            slot.take()
         } else {
            None
         }
      };
      if let Some(shown) = shown {
         crate::modal::close_page(shown.shown);
         crate::modal::recycle_sliders(shown.tree);
      }
      let forgot = {
         // After any save in flight and before the next, so a theme imported
         // again under this name starts from its defaults.
         let _turn = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
         UNSAVED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&file);
         if mana_theme::theme_settings(&file).is_empty() {
            Ok(())
         } else {
            mana_theme::set_theme_settings(&file, Picked::new()).inspect_err(|_| {
               // Saved again later, like a pick whose save failed.
               UNSAVED
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .insert(file.clone(), Picked::new());
            })
         }
      };
      let deleted = theme_links::delete(&looks::themes_dir(), &file);
      drop(opening);
      if deleted.is_ok()
         && let Err(err) = update_store(|store| {
            store.pinned.retain(|pinned| *pinned != file);
         })
      {
         log::warn!("sunbird themes: forgetting {file}'s pin: {err}");
      }
      if forgot.is_err() {
         save_soon();
      }
      let result = deleted
         .map_err(|err| err.to_string())
         .and_then(|()| {
            forgot.map_err(|err| {
               format!("Deleted {file}, but its settings stay in themes.json for now: {err}")
            })
         })
         .map(|()| format!("Deleted {file}"));
      report(result);
   });
}

/// Checks `bytes` imported as `name`, from `url` if they came from a link,
/// and saves them into the themes folder.
fn save(name: &str, bytes: &[u8], url: Option<&str>) -> Result<String, String> {
   if archive::is_zip(name, bytes) {
      return archive::install(&looks::themes_dir(), name, bytes);
   }
   let theme = import::prepare(name, bytes).map_err(|err| format!("Not imported: {err}"))?;
   let dir = looks::themes_dir();
   let replaced = theme_links::save(&dir, &theme, url).map_err(|err| err.to_string())?;
   let verb = if replaced { "Updated" } else { "Imported" };
   let base = name.starts_with("https://").then_some(name);
   let fetched = std::str::from_utf8(bytes).map_or_else(
      |_| imports::FetchReport::default(),
      |text| imports::fetch_imports(text, base, &dir.join(imports::CACHE_DIR), true, &fetch_bytes),
   );
   Ok(match fetched.failed.len() {
      0 => format!("{verb} {}", theme.file),
      n => format!("{verb} {}, but {n} of its @imports didn't download", theme.file),
   })
}

/// Fetches the theme files `file` pulls in with `@import` that aren't cached
/// yet, so the theme shows whole when it's turned on.
fn fetch_missing_imports(file: &str) {
   let report = imports::fetch_missing(&looks::themes_dir(), file, &fetch_bytes);
   for (import, why) in report.failed {
      log::warn!("sunbird themes: {file} is shown without {import}: {why}");
   }
}

/// GETs `url` over HTTPS without Discord's session; anything but a 2xx is
/// an error.
fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
   if !url.starts_with("https://") {
      return Err("links must start with https://".to_owned());
   }
   let request = Request {
      url:              url.to_owned(),
      method:           "GET".to_owned(),
      headers:          Vec::new(),
      body:             None,
      follow_redirects: false,
   };
   let response = fetch::send_within(request, |next| next.starts_with("https://"))
      .map_err(|err| err.to_string())?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   Ok(response.body)
}

static EQUICORD_SYNC: Once = Once::new();

/// Once per session, copies the themes set up in Equicord (its themes
/// folder and theme links) into the themes folder and follows its choice
/// of theme when that changed. Equicord's own files are only read.
pub fn sync_on_start() {
   EQUICORD_SYNC.call_once(|| {
      std::thread::spawn(|| {
         sync_equicord();
         adopt_links();
      });
   });
}

/// Copies the themes of the other Vencord-family clients and `BetterDiscord`,
/// and once, the first client's Quick CSS when Sunbird has none. Returns how
/// many themes it copied.
fn copy_other_clients(clients: &[std::path::PathBuf]) -> usize {
   let dir = looks::themes_dir();
   let folders = clients
      .iter()
      .skip(1)
      .map(|root| root.join("themes"))
      .chain(equicord::betterdiscord_themes());
   // A theme the first client has too is left to its sync.
   let mut taken: std::collections::BTreeSet<String> = clients
      .first()
      .map_or_default(|root| equicord::local_themes(root))
      .into_iter()
      .collect();
   let mut copied = 0;
   for folder in folders {
      match equicord::copy_themes(&folder, &dir, &mut taken) {
         Ok(report) => {
            copied += report.copied.len();
            for (what, why) in &report.skipped {
               log::info!("sunbird themes: {} skipped {what}: {why}", folder.display());
            }
         },
         Err(err) => log::warn!("sunbird themes: {}: {err}", folder.display()),
      }
   }
   let marker = dir.join(".quick-css-imported");
   if !marker.exists()
      && crate::mana_theme::quick_css().trim().is_empty()
      && let Some((css, on)) = clients.iter().find_map(|root| equicord::quick_css(root))
   {
      match crate::mana_theme::set_quick_css(&css)
         .and_then(|()| crate::mana_theme::set_quick_css_on(on))
      {
         Ok(()) => {
            let _ = std::fs::write(&marker, b"");
            report(Ok("Brought your Quick CSS over".to_owned()));
         },
         Err(err) => log::warn!("sunbird themes: Quick CSS import: {err}"),
      }
   }
   copied
}

fn sync_equicord() {
   let clients = equicord::client_dirs();
   let others = copy_other_clients(&clients);
   if others > 0 {
      report(Ok(format!(
         "Copied {others} {} from your other Discord mods",
         if others == 1 { "theme" } else { "themes" }
      )));
   }
   let Some(root) = clients.first().cloned() else {
      return;
   };
   let synced = match equicord::sync(&root, &looks::themes_dir(), &fetch_bytes) {
      Ok(synced) => synced,
      Err(err) => {
         log::warn!("sunbird themes: Equicord sync: {err}");
         return;
      },
   };
   for (what, why) in &synced.skipped {
      log::info!("sunbird themes: Equicord sync skipped {what}: {why}");
   }
   let applied = match &synced.activation {
      Activation::Turn(file) if looks::active_file().as_deref() != Some(file.as_str()) => {
         Some(looks::apply_file(Owner::Settings, file).map(|()| format!(", turned on {file} like Equicord")))
      },
      Activation::Off => {
         let from_equicord = looks::active_file()
            .is_some_and(|active| equicord::local_themes(&root).contains(&active));
         from_equicord.then(|| {
            looks::clear_theme();
            Ok(", turned the theme off like Equicord".to_owned())
         })
      },
      _ => None,
   };
   if synced.copied.is_empty() && applied.is_none() {
      return;
   }
   let from = equicord::client_name(&root);
   let copied = match synced.copied.len() {
      0 => format!("{from} themes up to date"),
      1 => format!("Copied {} from {from}", synced.copied[0]),
      n => format!("Copied {n} themes from {from}"),
   };
   report(match applied {
      None => Ok(copied),
      Some(Ok(turned)) => Ok(format!("{copied}{turned}")),
      Some(Err(err)) => Err(format!("{copied}, but turning its theme on failed: {err}")),
   });
}

/// Imports `bytes` from a local file: an icon pack manifest (with relative
/// assets copied from `base_dir`) or a theme.
fn import_local(name: &str, bytes: &[u8], base_dir: Option<&std::path::Path>) -> Result<String, String> {
   if phoenix_themes::icon_packs::is_manifest(bytes) {
      let hint = name.trim_end_matches(".json");
      icon_packs::install_from_dir(hint, bytes, base_dir).map(|pack| format!("Imported {pack}"))
   } else {
      save(name, bytes, None)
   }
}

pub(super) fn import_file() {
   std::thread::spawn(|| {
      let Some(path) = phoenix_ui_desktop::pick_path(&phoenix_ui_desktop::Pick::THEME) else {
         return;
      };
      let name = path
         .file_name()
         .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
      // One byte past the largest cap is enough to refuse it without reading
      // it all.
      let mut bytes = Vec::new();
      let read = std::fs::File::open(&path).and_then(|file| {
         file
            .take(archive::MAX_ZIP_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
      });
      let limit = archive::limit(&name, &bytes);
      let result = match read {
         Ok(_) if bytes.len() > limit => {
            Err(format!("{name} is larger than {limit} bytes"))
         },
         Ok(_) => import_local(&name, &bytes, path.parent()),
         Err(err) => Err(format!("Reading {name}: {err}")),
      };
      report(result);
   });
}

/// Asks for a link and imports the theme or icon pack it serves, over HTTPS
/// (or local-network HTTP) and without Discord's session.
pub(super) fn import_url() {
   crate::modal::open_prompt(crate::modal::Prompt {
      title:     "Theme or icon pack link (https://...)".to_owned(),
      submit:    "Import",
      on_submit: Arc::new(|url| report(download(&url))),
   });
}

fn download(url: &str) -> Result<String, String> {
   let body = theme_links::download(url)?;
   if phoenix_themes::icon_packs::is_manifest(&body) {
      icon_packs::install_from_url(url, &body).map(|pack| format!("Imported {pack}"))
   } else {
      save(url, &body, Some(url))
   }
}

/// Cindercord's own notes beside the themes, in [`STORE_FILE`].
#[derive(Default, Serialize, Deserialize)]
struct Store {
   /// Pinned themes, first pinned first.
   #[serde(default)]
   pinned: Vec<String>,
   /// Links older versions kept here, until [`adopt_links`] moves them.
   #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
   links:  BTreeMap<String, String>,
}

/// Kept in the themes folder; Equicord's own files are never written.
const STORE_FILE: &str = ".cindercord-themes.json";

/// Held while the store is read and written back.
static STORE: Mutex<()> = Mutex::new(());

fn load_store(dir: &Path) -> Store {
   std::fs::read_to_string(dir.join(STORE_FILE))
      .ok()
      .and_then(|text| serde_json::from_str(&text).ok())
      .unwrap_or_default()
}

/// Changes the store with `edit` and writes it back whole.
fn update_store(edit: impl FnOnce(&mut Store)) -> Result<(), String> {
   let _turn = STORE.lock().unwrap_or_else(PoisonError::into_inner);
   let dir = looks::themes_dir();
   let mut store = load_store(&dir);
   edit(&mut store);
   let text = serde_json::to_string_pretty(&store).map_err(|err| err.to_string())?;
   std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
   let tmp = dir.join(format!("{STORE_FILE}.{}.tmp", std::process::id()));
   std::fs::write(&tmp, text)
      .and_then(|()| std::fs::rename(&tmp, dir.join(STORE_FILE)))
      .map_err(|err| {
         let _ = std::fs::remove_file(&tmp);
         format!("saving {STORE_FILE}: {err}")
      })
}

/// Hands the links older versions kept in [`STORE_FILE`] to [`theme_links`].
pub fn adopt_links() {
   let dir = looks::themes_dir();
   let links = load_store(&dir).links;
   if links.is_empty() || !theme_links::adopt(&dir, links) {
      return;
   }
   if let Err(err) = update_store(|store| store.links.clear()) {
      log::warn!("sunbird themes: moving the theme links: {err}");
   }
}

/// Fetches what the theme `file` from `url` pulls in with `@import`.
pub fn fetch_theme_imports(file: &str, url: &str) {
   let dir = looks::themes_dir();
   if let Ok(text) = phoenix_themes::read_contained_raw(&dir, file) {
      imports::fetch_imports(&text, Some(url), &dir.join(imports::CACHE_DIR), true, &fetch_bytes);
   }
}

/// Pins `file` to the top of the list, or unpins it.
pub(super) fn toggle_pin(file: String) {
   std::thread::spawn(move || {
      let result = update_store(|store| {
         if let Some(at) = store.pinned.iter().position(|pinned| *pinned == file) {
            store.pinned.remove(at);
         } else {
            store.pinned.push(file);
         }
      });
      match result {
         Ok(()) => crate::settings::refresh(),
         Err(err) => report(Err(err)),
      }
   });
}

/// Shows `file` selected in the file manager, or its folder where the file
/// manager can't select one.
pub(super) fn reveal(file: String) {
   let dir = looks::themes_dir();
   std::thread::spawn(move || {
      let Some(path) = phoenix_themes::theme_path(&dir, &file) else {
         gpui_theme::open_dir(&dir);
         return;
      };
      #[cfg(windows)]
      {
         use std::os::windows::process::CommandExt as _;
         let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .status();
      }
      #[cfg(target_os = "macos")]
      {
         let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(&path)
            .status();
      }
      #[cfg(not(any(windows, target_os = "macos")))]
      gpui_theme::open_dir(path.parent().unwrap_or(&dir));
   });
}

/// Opens a theme's website or invite link in the browser.
pub(super) fn open_link(url: &str) {
   if let Err(err) = phoenix_ui_desktop::open_url(url) {
      log::warn!("sunbird themes: open {url}: {err}");
   }
}

/// An `@website` worth a button: a web link.
fn website_link(website: &str) -> Option<String> {
   let website = website.trim();
   (website.starts_with("https://") || website.starts_with("http://")).then(|| website.to_owned())
}

/// The link an `@invite` tag opens: invite links as they are, and a bare code
/// as a discord.gg link.
fn invite_link(invite: &str) -> Option<String> {
   let invite = invite.trim();
   for prefix in [
      "https://discord.gg/",
      "https://discord.com/invite/",
      "https://discordapp.com/invite/",
   ] {
      if invite.starts_with(prefix) && invite.len() > prefix.len() {
         return Some(invite.to_owned());
      }
   }
   let code = invite
      .strip_prefix("discord.gg/")
      .unwrap_or(invite)
      .trim_matches('/');
   (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
      .then(|| format!("https://discord.gg/{code}"))
}

pub(super) const PENCIL_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 \
                                     24\"><path d=\"M4 16.5 L15.5 5 L19 8.5 L7.5 20 H4Z M16.9 3.6 \
                                     L18.3 2.2 A1.4 1.4 0 0 1 20.3 2.2 L21.8 3.7 A1.4 1.4 0 0 1 \
                                     21.8 5.7 L20.4 7.1Z\"/></svg>";

const TRASH_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                         d=\"M9 2 H15 V4 H20 V6 H4 V4 H9Z M5.5 7.5 H18.5 L17.4 20.2 A2 2 0 0 1 \
                         15.4 22 H8.6 A2 2 0 0 1 6.6 20.2Z\"/></svg>";

/// Asks before deleting something, with `text` and a `label` button that
/// closes the page and then runs `delete`.
fn confirm(
   title: String,
   text: &'static str,
   label: &'static str,
   on_delete: impl Fn() + Send + Sync + 'static,
) {
   use crate::modal::{
      ModalButton,
      ModalSection,
      PageModalSpec,
   };

   let page_id = Arc::new(OnceLock::<u64>::new());
   let close_id = Arc::clone(&page_id);
   let id = crate::modal::open_page(PageModalSpec {
      title,
      sections: vec![
         ModalSection::Text {
            title: None,
            text:  text.to_owned(),
         },
         ModalSection::Footer(vec![ModalButton {
            look: None,
            label:    label.to_owned(),
            icon:     None,
            size:     None,
            danger:   true,
            primary:  false,
            on_press: Arc::new(move || {
               if let Some(&id) = close_id.get() {
                  crate::modal::close_page(id);
               }
               on_delete();
            }),
         }]),
      ],
      frames:   Vec::new(),
   });
   let _ = page_id.set(id);
}

/// Asks before deleting `file`: only importing it again brings it back.
pub(super) fn confirm_delete(file: &str) {
   let deleted = file.to_owned();
   confirm(
      format!("Delete {file}?"),
      "The file is removed from the themes folder. Import it again to get it back.",
      "Delete",
      move || delete(deleted.clone()),
   );
}

/// The theme watcher applies what the editor saves to the theme in effect.
pub(super) fn edit(file: &str) {
   let Some(path) = phoenix_themes::theme_path(&looks::themes_dir(), file) else {
      return;
   };
   std::thread::spawn(move || gpui_theme::edit_file(&path));
}

pub(super) fn open_folder() {
   let dir = looks::themes_dir();
   std::thread::spawn(move || gpui_theme::open_dir(&dir));
}

/// The settings dialog on screen.
struct Settings {
   /// The modal page showing it.
   shown:  u64,
   /// What its tree is drawn as, apart from every other page's.
   tree:   u64,
   file:   String,
   /// The theme's name.
   title:  String,
   params: Vec<Param>,
   picked: Picked,
   /// Reset replaces the native picker's color and invalidates queued drags.
   color_revision: u64,
}

static SETTINGS: Mutex<Option<Settings>> = Mutex::new(None);
/// Tree ids for settings dialogs, far above the ones wasm pages count up
/// from 1, so their sliders and fields never meet.
static NEXT_TREE: AtomicU64 = AtomicU64::new(1 << 62);
/// Taken while a settings dialog opens and takes [`SETTINGS`], so two quick
/// clicks can't leave one dialog on screen with the other's settings, and
/// while a theme is deleted, so its dialog can't open past that.
static OPENING: Mutex<()> = Mutex::new(());
/// What was picked and not saved yet, by theme file. A pick leaves once
/// `themes.json` holds it, so a failed save stays here to be tried again.
static UNSAVED: Mutex<BTreeMap<String, Picked>> = Mutex::new(BTreeMap::new());
/// Whether the save worker runs, which takes every pick made meanwhile.
static SAVING: AtomicBool = AtomicBool::new(false);
/// Counts the saves asked for, so the worker sees one asked while it wrote.
static ASKED: AtomicU64 = AtomicU64::new(0);
/// Taken while picks are saved or a deleted theme's are forgotten, so a save
/// in flight can't bring back the settings of a theme just deleted.
static WRITING: Mutex<()> = Mutex::new(());
/// How long a save waits for more picks, so dragging a slider writes
/// `themes.json` a few times a second rather than on every frame.
const SAVE_AFTER: Duration = Duration::from_millis(150);
/// Node keys per parameter, so a key tells which one it belongs to.
pub(super) const KEYS: u32 = 8;

pub(super) fn next_tree() -> u64 {
   NEXT_TREE.fetch_add(1, Ordering::Relaxed)
}

/// Opens the dialog of `file`'s `@param` settings, read from the file now.
pub(super) fn open_settings(file: String) {
   std::thread::spawn(move || {
      if !crate::modal::hooked() {
         return report(Err(
            "Theme settings need Discord's dialogs, which this build doesn't have".to_owned(),
         ));
      }
      let spec = match mana_theme::read_theme_file(&looks::themes_dir(), &file) {
         Ok(spec) if !spec.meta.params.is_empty() => spec,
         Ok(_) => return report(Err(format!("{file} has no settings"))),
         Err(err) => return report(Err(format!("Reading {file}: {err}"))),
      };
      let tree = next_tree();
      let opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
      // Delete holds the lock until the file is gone: a file still here
      // means delete comes later and closes this dialog.
      if file != CUSTOM_COLOR && !looks::themes_dir().join(&file).is_file() {
         return report(Err(format!("{file} was deleted")));
      }
      // A pick not saved yet, or being saved, is newer than `themes.json`.
      let unsaved = UNSAVED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(&file)
         .cloned();
      let mut settings = Settings {
         shown: 0,
         tree,
         picked: unsaved.unwrap_or_else(|| mana_theme::theme_settings(&file)),
         color_revision: 0,
         title: if spec.meta.name.is_empty() {
            file.clone()
         } else {
            spec.meta.name
         },
         file,
         params: spec.meta.params,
      };
      crate::modal::refill_page_fields(&format!("sunbird-tree-{tree}-"));
      let closed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || close(tree));
      settings.shown = crate::modal::open_page_closing(dialog(&settings), Some(closed));
      let older = SETTINGS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .replace(settings);
      drop(opening);
      if let Some(older) = older {
         crate::modal::recycle_sliders(older.tree);
      }
   });
}

/// Forgets the dialog drawn as `tree` once it closed.
fn close(tree: u64) {
   let mut slot = SETTINGS.lock().unwrap_or_else(PoisonError::into_inner);
   if slot.as_ref().is_some_and(|settings| settings.tree == tree) {
      *slot = None;
   }
   drop(slot);
   crate::modal::recycle_sliders(tree);
   // Closing tries again a save that failed, with no new pick needed.
   if !UNSAVED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .is_empty()
   {
      save_soon();
   }
}

/// Closes the dialog drawn as `tree`, from its Done button.
fn done(tree: u64) {
   let shown = SETTINGS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|settings| settings.tree == tree)
      .map(|settings| settings.shown);
   if let Some(shown) = shown {
      crate::modal::close_page(shown);
   }
   close(tree);
}

/// Picks what `event` on the dialog drawn as `tree` says, then draws it
/// again and saves it soon. `reset` puts every setting back to its default.
fn change(tree: u64, event: Option<PageEvent>) {
   let reset = event.is_none();
   let mut slot = SETTINGS.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(settings) = slot.as_mut().filter(|settings| settings.tree == tree) else {
      return;
   };
   let changed = if let Some(event) = event {
      pick(settings, event)
   } else {
      settings.color_revision += 1;
      settings.picked.clear();
      true
   };
   if !changed {
      return;
   }
   UNSAVED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(settings.file.clone(), settings.picked.clone());
   let (shown, page) = (settings.shown, dialog(settings));
   drop(slot);
   if reset {
      // The text boxes show what they were created with until refilled.
      crate::modal::refill_page_fields(&format!("sunbird-tree-{tree}-"));
   }
   crate::modal::replace_page(shown, page);
   save_soon();
}

/// What `event` picks for one of `settings`' parameters. False when it
/// picks nothing new, as text that isn't a value yet.
fn pick(settings: &mut Settings, event: PageEvent) -> bool {
   let (key, value) = match event {
      PageEvent::Toggled(key, on) => (key, Value::Bool(on)),
      other => {
         let Some((key, text)) = input(other, settings.color_revision) else {
            return false;
         };
         (key, Value::String(text))
      },
   };
   let Some(param) = (key / KEYS)
      .checked_sub(1)
      .and_then(|index| settings.params.get(index as usize))
   else {
      return false;
   };
   let value = match (&param.kind, value) {
      (ParamKind::Number { min, max, .. }, Value::String(text)) => {
         let Ok(number) = text.trim().parse::<f64>() else {
            return false;
         };
         // Only a slider snaps: a field keeps what was typed.
         let number = match (min, max) {
            (Some(min), Some(max)) if slides(*min, *max) => snap(number, *min, *max),
            _ => number,
         };
         serde_json::Number::from_f64(number).map(Value::Number)
      },
      (ParamKind::Color { .. }, Value::String(text)) => {
         // Six digits only: "#123" on the way to "#123456" would apply #112233.
         let digits = text.trim();
         let digits = digits.strip_prefix('#').unwrap_or(digits);
         if digits.len() != 6 {
            return false;
         }
         Some(Value::String(format!("#{digits}")))
      },
      (_, value) => Some(value),
   };
   let Some(value) = value.and_then(|value| param.accept(&value)) else {
      return false;
   };
   if param.value(&settings.picked) == value {
      return false;
   }
   settings.picked.insert(param.name.clone(), value);
   true
}

/// Saves what was picked once picks stop for [`SAVE_AFTER`]. One worker
/// saves at a time and takes the picks made while it writes too.
fn save_soon() {
   ASKED.fetch_add(1, Ordering::AcqRel);
   if SAVING.swap(true, Ordering::AcqRel) {
      return;
   }
   std::thread::spawn(|| {
      loop {
         std::thread::sleep(SAVE_AFTER);
         let asked = ASKED.load(Ordering::Acquire);
         save_unsaved();
         if ASKED.load(Ordering::Acquire) != asked {
            continue;
         }
         SAVING.store(false, Ordering::Release);
         // A save asked for between the check and the store saw this worker
         // still running, so it goes on, unless a new worker took over.
         if ASKED.load(Ordering::Acquire) == asked || SAVING.swap(true, Ordering::AcqRel) {
            break;
         }
      }
   });
}

/// Writes every pick [`UNSAVED`] holds. A pick leaves it once saved,
/// unless a newer one for the same theme came meanwhile.
fn save_unsaved() {
   let _turn = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
   let unsaved = UNSAVED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone();
   for (file, picked) in unsaved {
      if let Err(err) = mana_theme::set_theme_settings(&file, picked.clone()) {
         report(Err(format!("Saving {file}'s settings: {err}")));
         continue;
      }
      let mut unsaved = UNSAVED.lock().unwrap_or_else(PoisonError::into_inner);
      if unsaved.get(&file) == Some(&picked) {
         unsaved.remove(&file);
      }
   }
}

/// A slider's step over `min..max`: a hundredth of it.
fn slider_step(min: f64, max: f64) -> f64 {
   (max - min) / 100.0
}

/// `number` on the slider over `min..max`, which sends an f32: snapped to
/// its step, with the decimals the step has and two more, or as many as
/// `min` and `max` are written with, so 0.125..100.125 keeps 1.125.
fn snap(number: f64, min: f64, max: f64) -> f64 {
   let step = slider_step(min, max);
   snap_to(number, min, max, step, decimals(step) + 2)
}

/// A plugin specifies its own step, including how many decimals it needs.
pub(super) fn snap_step(number: f64, min: f64, max: f64, step: f64) -> f64 {
   snap_to(number, min, max, step, written_decimals(step))
}

fn snap_to(number: f64, min: f64, max: f64, step: f64, places: usize) -> f64 {
   let snapped = ((number - min) / step).round().mul_add(step, min);
   let places = places.max(written_decimals(min)).max(written_decimals(max));
   format!("{snapped:.places$}").parse().unwrap_or(snapped)
}

/// The decimals `number` is written with: 3 for 0.125, 0 for 100.
fn written_decimals(number: f64) -> usize {
   number
      .to_string()
      .split_once('.')
      .map_or(0, |(_, decimals)| decimals.len())
}

/// The decimals it takes to show `step`'s first digit: 1 for 0.25, 3 for
/// 0.001, 0 for 5.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "clamped to 0..=400 before the cast"
)]
fn decimals(step: f64) -> usize {
   if step.is_finite() && step > 0.0 {
      (-step.log10()).ceil().clamp(0.0, 400.0) as usize
   } else {
      0
   }
}

/// Whether a slider, which takes f32, can still tell the steps of
/// `min..max` apart: 1..1.00000001 collapses to one value, so it gets a
/// field instead.
fn slider_fits(min: f64, max: f64, step: f64) -> bool {
   let (low, high) = (single(min), single(max));
   let step = single(step);
   (high - low).is_finite()
      && low < high
      && step.is_finite()
      && low + step > low
      && high - step < high
}

/// Whether a number over `min..max` gets a slider here rather than a field.
fn slides(min: f64, max: f64) -> bool {
   can_slide(min, max, slider_step(min, max))
}

pub(super) fn can_slide(min: f64, max: f64, step: f64) -> bool {
   slider_fits(min, max, step) && drawn(PageControl::Slider)
}

/// `number` for a field: 1e40 rather than its 41 digits.
fn written(number: f64) -> String {
   let size = number.abs();
   if size >= 1.0e16 || (size > 0.0 && size < 1.0e-6) {
      format!("{number:e}")
   } else {
      number.to_string()
   }
}

/// `number` as a slider takes it.
#[expect(clippy::cast_possible_truncation, reason = "the slider takes f32")]
const fn single(number: f64) -> f32 {
   number as f32
}

/// The dialog of `settings`, a control per parameter showing what is picked.
fn dialog(settings: &Settings) -> crate::modal::PageModalSpec {
   let mut root = node(0, PageKind::Column {
      gap:   Space::Lg,
      align: Align::Stretch,
   });
   for (index, param) in (1..).zip(&settings.params) {
      root.children.push(setting(
         index * KEYS,
         param,
         &param.value(&settings.picked),
         settings.color_revision,
      ));
   }
   let tree = settings.tree;
   let on_event: Arc<dyn Fn(PageEvent) + Send + Sync> =
      Arc::new(move |event| change(tree, Some(event)));
   crate::modal::PageModalSpec {
      title:    settings.title.clone(),
      sections: vec![
         crate::modal::ModalSection::Tree {
            label: None,
            page: tree,
            root,
            on_event,
         },
         crate::modal::ModalSection::Dialog {
            subtitle: Some("Changes show right away and stay with this theme.".to_owned()),
            size:     DialogSize::Small,
         },
         crate::modal::ModalSection::Footer(vec![
            crate::modal::ModalButton {
               look: None,
               label:    "Reset".to_owned(),
               icon:     None,
               size:     None,
               danger:   false,
               primary:  false,
               on_press: Arc::new(move || change(tree, None)),
            },
            crate::modal::ModalButton {
               look: None,
               label:    "Done".to_owned(),
               icon:     None,
               size:     None,
               danger:   false,
               primary:  true,
               on_press: Arc::new(move || done(tree)),
            },
         ]),
      ],
      frames:   Vec::new(),
   }
}

/// `param`'s label and control, its nodes keyed from `key`.
fn setting(key: u32, param: &Param, value: &Value, revision: u64) -> PageNode {
   let control = match &param.kind {
      ParamKind::Switch { .. } => {
         // A switch row carries its own label.
         return node(key + 1, PageKind::Toggle {
            label: param.label.clone(),
            on:    value.as_bool().unwrap_or_default(),
         });
      },
      ParamKind::Number {
         min: Some(min),
         max: Some(max),
         ..
      } if slides(*min, *max) => {
         slider(
            key,
            value.as_f64().unwrap_or(*min),
            *min,
            *max,
            slider_step(*min, *max),
            Vec::new(),
         )
      },
      ParamKind::Number { default, .. } => {
         field(
            key + 1,
            value.as_f64().map_or_else(String::new, written),
            written(*default),
         )
      },
      ParamKind::Color { default } => {
         color(key, value.as_str().unwrap_or_default().to_owned(), *default, revision)
      },
      ParamKind::Select { options } => {
         let entries = options
            .iter()
            .map(|option| {
               SelectEntry {
                  value: option.clone(),
                  label: option.clone(),
               }
            })
            .collect();
         let selected = value.as_str().map(str::to_owned);
         // A few options read best side by side, as Discord lays them out,
         // where this build has its segmented control.
         let kind = if options.len() <= 3 && drawn(PageControl::Segmented) {
            PageKind::Segmented { entries, selected }
         } else {
            PageKind::Select {
               entries,
               selected,
               search: None,
            }
         };
         node(key + 1, kind)
      },
   };
   labelled(key, param.label.clone(), control)
}

pub(super) const fn slider(
   key: u32,
   value: f64,
   min: f64,
   max: f64,
   step: f64,
   marks: Vec<SliderMark>,
) -> PageNode {
   node(key + 1, PageKind::Slider {
      min:   single(min),
      max:   single(max),
      step:  single(step),
      value: single(value),
      marks,
   })
}

/// Both settings pages store a picker change just like a completed hex field.
pub(super) fn input(event: PageEvent, current: u64) -> Option<(u32, String)> {
   match event {
      PageEvent::Typed(key, text) => Some((key, text)),
      PageEvent::Picked { node, color, revision } if revision == current => {
         Some((node, format!("#{color:06x}")))
      },
      _ => None,
   }
}

pub(super) fn color(key: u32, hex: String, default: [u8; 3], revision: u64) -> PageNode {
   let [r, g, b] = parse_hex(&hex).unwrap_or(default);
   let color = u32::from_be_bytes([0, r, g, b]);
   if drawn(PageControl::ColorPicker) {
      return node(key + 1, PageKind::ColorPicker { color, revision });
   }
   let mut row = node(key + 2, PageKind::Row {
      gap:   Space::Sm,
      align: Align::Center,
      wrap:  false,
   });
   // The swatch shows the color where this build has Discord's badge.
   if drawn(PageControl::Badge) {
      row.children.push(node(key + 3, PageKind::Badge {
         text:  hex.clone(),
         color: Some(color),
      }));
   }
   row.children.push(field(key + 1, hex, to_hex(default)));
   row
}

/// [`color`] with `presets` to pick from under its text box, where this build
/// has Discord's color swatches.
pub(super) fn color_among(key: u32, hex: String, presets: Vec<u32>) -> PageNode {
   let [r, g, b] = parse_hex(&hex).unwrap_or_default();
   let now = u32::from_be_bytes([0, r, g, b]);
   let own = color(key, hex, [0; 3], 0);
   if presets.is_empty() || !drawn(PageControl::ColorSwatches) {
      return own;
   }
   let mut column = node(key + 4, PageKind::Column {
      gap:   Space::Sm,
      align: Align::Stretch,
   });
   column.children.push(own);
   column.children.push(node(key + 5, PageKind::ColorSwatches {
      color: now,
      default: now,
      presets,
      // The swatches follow the setting when something else changes it.
      revision: u64::from(now),
   }));
   column
}

fn labelled(key: u32, label: String, control: PageNode) -> PageNode {
   let mut column = node(key, PageKind::Column {
      gap:   Space::Xs,
      align: Align::Stretch,
   });
   column.children.push(node(key + 4, PageKind::Text {
      text:  label,
      style: TextStyle::Label,
      color: None,
   }));
   column.children.push(control);
   column
}

/// A text box holding `text`, or `text` alone where this build can't draw
/// one, so the setting still shows its value instead of a bare label.
fn field(key: u32, text: String, placeholder: String) -> PageNode {
   if crate::modal::has_entities() {
      node(key, PageKind::Input {
         text,
         placeholder,
         search: false,
         multiline: false,
         set: 0,
         focus: 0,
      })
   } else {
      let value = if text.is_empty() { placeholder } else { text };
      node(key, PageKind::Text {
         text:  format!("{value} (this Discord build can't edit it here)"),
         style: TextStyle::Muted,
         color: None,
      })
   }
}

/// Whether this Discord build draws `control`, which a setting otherwise
/// swaps for a field or a select, as a plugin's page would.
fn drawn(control: PageControl) -> bool {
   crate::Desktop.page_control(control).is_ok()
}

pub(super) const fn node(key: u32, kind: PageKind) -> PageNode {
   PageNode {
      key,
      kind,
      children: Vec::new(),
      extras: phoenix_runtime::NodeExtras::NONE,
   }
}

/// One theme as the tab lists it.
struct Listed {
   theme:   ThemeFile,
   online:  bool,
   enabled: bool,
   pinned:  Option<usize>,
}

/// The themes with what the tab shows of each, pinned ones first in the
/// order they were pinned, then by name.
fn listed(dir: &Path, active: Option<&str>) -> Vec<Listed> {
   let store = load_store(dir);
   let links = theme_links::files(dir);
   let equicord_links = equicord::linked_files(dir);
   let mut themes: Vec<Listed> = gpui_theme::list(dir)
      .into_iter()
      .map(|theme| {
         Listed {
            online: links.contains(&theme.file)
               || store.links.contains_key(&theme.file)
               || equicord_links.contains_key(&theme.file),
            enabled: active == Some(theme.file.as_str()),
            pinned: store.pinned.iter().position(|pinned| *pinned == theme.file),
            theme,
         }
      })
      .collect();
   themes.sort_by(|a, b| {
      match (a.pinned, b.pinned) {
         (Some(a), Some(b)) => a.cmp(&b),
         (Some(_), None) => std::cmp::Ordering::Less,
         (None, Some(_)) => std::cmp::Ordering::Greater,
         (None, None) => std::cmp::Ordering::Equal,
      }
   });
   themes
}

/// The built-in color as the tab lists it.
fn custom_color(active: Option<&str>) -> Listed {
   Listed {
      theme:   ThemeFile {
         file:        CUSTOM_COLOR.to_owned(),
         name:        CUSTOM_COLOR.to_owned(),
         description: Some("Use the gear to pick a color for light and dark mode.".to_owned()),
         author:      None,
         website:     None,
         invite:      None,
         settings:    true,
      },
      online:  false,
      enabled: active == Some(CUSTOM_COLOR),
      pinned:  None,
   }
}

/// "8 themes installed (5 local, 3 online) · 1 enabled", as Equicord words it.
fn counts(themes: &[Listed]) -> String {
   let online = themes.iter().filter(|listed| listed.online).count();
   let enabled = themes.iter().filter(|listed| listed.enabled).count();
   format!(
      "{} theme{} installed ({} local, {online} online) · {enabled} enabled",
      themes.len(),
      if themes.len() == 1 { "" } else { "s" },
      themes.len() - online,
   )
}

/// What the switches do and the last action's result, the count, the search
/// box with the filter and the import buttons, then a card per theme and one per icon pack.
pub(super) fn render_tab(
   b: &Builder,
   root: RawDiv,
   ui: &UiState,
   search: Option<crate::modal::PageField>,
) -> RawDiv {
   sync_on_start();
   let supported = mana_theme::is_supported();
   let mut root = b.push_div(root, notices(b, supported));
   let active = looks::active_file();
   let themes = listed(&looks::themes_dir(), active.as_deref());
   if let Some(line) = b.text_line(&counts(&themes), b.theme.muted, 13.0) {
      root = b.push_div(root, line);
   }
   root = b.push_div(
      root,
      b.switch_row(
         "sunbird-theme-updates",
         "Auto-update themes",
         Some("Check HTTPS links when Discord starts. Locally edited themes stay unchanged."),
         crate::config::load().update_themes,
         Action::SetThemeUpdates,
      ),
   );
   let dropdown = super::page::Dropdown {
      label:   ui.theme_filter.label(),
      open:    ui.theme_filter_open,
      toggle:  Action::ToggleThemeFilterMenu,
      options: ThemeFilter::ALL
         .into_iter()
         .map(|filter| {
            (
               filter.label(),
               filter == ui.theme_filter,
               Action::SetThemeFilter(filter),
            )
         })
         .collect(),
   };
   let (root, query) = super::page::toolbar(b, root, search, &dropdown, import_buttons(b));
   let empty = if themes.is_empty() {
      "Import a theme file, ZIP or link, or copy a theme folder into Themes."
   } else {
      "No themes match your search or filter."
   };
   let cards = std::iter::once(custom_color(active.as_deref()))
      .chain(themes)
      .filter(|listed| {
         ui.theme_filter.keeps(listed.online, listed.enabled)
            && matches_query(
               &listed.theme.name,
               listed.theme.description.as_deref(),
               &query,
            )
      })
      .map(|listed| card(b, listed, supported))
      .collect();
   let root = b.push_div(root, grid(b, "Themes", cards, empty, None));
   let showing = icon_packs::showing();
   let packs = icon_packs::packs();
   let empty = if packs.is_empty() {
      "Import an icon pack from a link or a file, or put one in the icon-packs folder."
   } else {
      "No icon packs match your search."
   };
   let cards = packs
      .iter()
      .filter(|pack| matches_query(&pack.name, Some(&pack.description), &query))
      .map(|pack| pack_card(b, pack, showing.as_deref()))
      .collect();
   b.push_div(root, grid(b, "Icon packs", cards, empty, None))
}

/// The import and folder buttons beside the filter.
fn import_buttons(b: &Builder) -> RawDiv {
   // Icons with tooltips, like the plugins page's.
   let mut actions = b.h_row(2.0, false);
   for (id, icon, label, action) in [
      (
         "sunbird-theme-import-url",
         "LinkPlus",
         "Install from URL",
         Action::ImportThemeUrl,
      ),
      (
         "sunbird-theme-import-file",
         "FileUp",
         "Install from File or ZIP",
         Action::ImportThemeFile,
      ),
      (
         "sunbird-theme-folder",
         "Folder",
         "Open Themes Folder",
         Action::OpenThemesFolder,
      ),
   ] {
      if let Some(mut tool) = b.tool_button(id, icon, label, b.theme.muted, action) {
         b.push_any(&mut actions, &mut tool);
      }
   }
   actions
}

/// What the switches do and the last action's result.
fn notices(b: &Builder, supported: bool) -> RawDiv {
   let mut bar = b.card(10.0, 12.0, 10.0, 0.22);
   if let Some(about) = b.text_line(
      "One theme shows at a time. Turning it off brings back Discord's colors. Online themes \
       update from their link on each start.",
      b.theme.muted,
      13.0,
   ) {
      bar = b.push_div(bar, about);
   }
   let notice = NOTICE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .map(|notice| {
         match notice {
            Notice::Done(text) => (text.clone(), b.theme.positive),
            Notice::Failed(text) => (text.clone(), b.theme.danger),
         }
      });
   let unsupported = (!supported).then(|| {
      (
         "This Discord build can't be themed, so themes can be managed but not shown.".to_owned(),
         b.theme.danger,
      )
   });
   for (text, color) in unsupported.into_iter().chain(notice) {
      if let Some(line) = b.text_line(&text, color, 13.0) {
         bar = b.push_div(bar, line);
      }
   }
   bar
}

/// A pushpin, for pinning a theme to the top.
const PIN_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                       d=\"M15.5 2.5 L21.5 8.5 L19.6 9.4 L15.4 13.6 L15.9 18.4 L14.1 20.2 L10 \
                       16.1 L4.4 21.7 L2.3 21.7 L2.3 19.6 L7.9 14 L3.8 9.9 L5.6 8.1 L10.4 8.6 \
                       L14.6 4.4Z\"/></svg>";

/// A folder, for showing a theme's file.
const FOLDER_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                          d=\"M2 5.5 C2 4.7 2.7 4 3.5 4 H9 L11 6.5 H20.5 C21.3 6.5 22 7.2 22 8 \
                          V18.5 C22 19.3 21.3 20 20.5 20 H3.5 C2.7 20 2 19.3 2 18.5Z\"/></svg>";

/// A theme's name, description, author, file and kind, its website and
/// server links, and its pin, folder, gear, delete button and switch.
fn card(b: &Builder, listed: Listed, supported: bool) -> RawDiv {
   let Listed {
      theme,
      online,
      enabled,
      pinned,
   } = listed;
   let mut desc = theme.description.clone().unwrap_or_default();
   let builtin = theme.file == CUSTOM_COLOR;
   for part in theme
      .author
      .as_ref()
      .map(|author| format!("by {author}"))
      .into_iter()
      .chain(
         (!builtin)
            .then(|| [theme.file.clone(), (if online { "online" } else { "local" }).to_owned()])
            .into_iter()
            .flatten(),
      )
   {
      if !desc.is_empty() {
         desc.push_str(" · ");
      }
      desc.push_str(&part);
   }
   let mut text = card_text(b, &theme.name, None, &desc, None);
   text = b.push_div(text, footer(b, &theme, pinned.is_some(), builtin));
   let links = links(&theme);
   if !links.is_empty() {
      let mut row = b.h_row(6.0, false);
      for (id, label, url) in links {
         row = b.push_button(
            row,
            &format!("sunbird-theme-{id}-{}", theme.file),
            label,
            BtnVariant::Secondary,
            BtnSize::Small,
            Action::OpenThemeLink(url),
         );
      }
      text = b.push_div(text, row);
   }
   let mut controls = b.h_row(8.0, false);
   if supported {
      controls = b.push_div(
         controls,
         b.switch_row(
            &format!("sunbird-theme-{}", theme.file),
            "",
            None,
            enabled,
            Action::ToggleTheme(theme.file),
         ),
      );
   }
   frame(b, text, controls)
}

/// The row under a theme's text: pin, folder, gear and edit icons and Delete.
///
/// The custom color, which is no file, only has the gear.
fn footer(b: &Builder, theme: &ThemeFile, pinned: bool, builtin: bool) -> RawDiv {
   let mut row = b.h_row(6.0, false);
   if builtin {
      if let Some(mut gear) = settings_button(b, theme) {
         b.push_any(&mut row, &mut gear);
      }
      return row;
   }
   let pin_color = if pinned {
      b.theme.accent
   } else {
      b.theme.muted
   };
   let pin_label = if pinned { "Unpin" } else { "Pin" };
   let icons = [
      b.tinted_icon_button(
         &format!("theme-pin-{}", theme.file),
         PIN_SVG,
         pin_label,
         pin_label,
         pin_color,
         Action::PinTheme(theme.file.clone()),
      ),
      b.icon_button(
         &format!("theme-folder-{}", theme.file),
         FOLDER_SVG,
         "Folder",
         "Show in folder",
         Action::RevealTheme(theme.file.clone()),
      ),
      settings_button(b, theme),
      b.icon_button(
         &format!("theme-edit-{}", theme.file),
         PENCIL_SVG,
         "Edit",
         "Edit",
         Action::EditTheme(theme.file.clone()),
      ),
   ];
   for mut icon in icons.into_iter().flatten() {
      b.push_any(&mut row, &mut icon);
   }
   row = b.push_button(
      row,
      &format!("sunbird-theme-delete-{}", theme.file),
      "Delete",
      BtnVariant::Critical,
      BtnSize::Small,
      Action::DeleteTheme(theme.file.clone()),
   );
   row
}

/// The gear of a theme with settings.
fn settings_button(b: &Builder, theme: &ThemeFile) -> Option<crate::gpui::RawAnyElement> {
   if !theme.settings {
      return None;
   }
   b.icon_button(
      &format!("theme-settings-{}", theme.file),
      GEAR_SVG,
      "\u{2699}",
      "Theme settings",
      Action::ThemeSettings(theme.file.clone()),
   )
}

/// The Website and Discord Server links a theme names.
fn links(theme: &ThemeFile) -> Vec<(&'static str, &'static str, String)> {
   [
      (
         "website",
         "Website",
         theme.website.as_deref().and_then(website_link),
      ),
      (
         "invite",
         "Discord Server",
         theme.invite.as_deref().and_then(invite_link),
      ),
   ]
   .into_iter()
   .filter_map(|(id, label, url)| url.map(|url| (id, label, url)))
   .collect()
}

/// A pack's preview icon, name and description on the left, with its settings,
/// delete button and switch on the right.
fn pack_card(b: &Builder, pack: &phoenix_themes::icon_packs::Pack, active: Option<&str>) -> RawDiv {
   let mut desc = pack.description.clone();
   let count = format!("{} icons", pack.icons);
   for part in (!pack.author.is_empty())
      .then(|| format!("by {}", pack.author))
      .into_iter()
      .chain([count])
   {
      if !desc.is_empty() {
         desc.push_str(" · ");
      }
      desc.push_str(&part);
   }
   let text = card_text(b, &pack.name, None, &desc, None);
   let info = if let Some(preview) = pack.preview.as_deref()
      && let Some(path) = crate::icons::register(preview)
      && let Some(mut icon) = svg_any(path, (b.size)(22.0), b.theme.text)
   {
      let mut row = b.h_row(10.0, false);
      b.push_any(&mut row, &mut icon);
      b.push_div(row, text)
   } else {
      text
   };
   let mut controls = b.h_row(8.0, false);
   if let Some(mut gear) = b.icon_button(
      &format!("sunbird-icon-pack-settings-{}", pack.folder),
      GEAR_SVG,
      "\u{2699}",
      "Settings",
      Action::OpenIconPack(pack.folder.clone()),
   ) {
      b.push_any(&mut controls, &mut gear);
   }
   if let Some(mut trash) = b.tinted_icon_button(
      &format!("sunbird-icon-pack-delete-{}", pack.folder),
      TRASH_SVG,
      "Uninstall",
      "Uninstall",
      b.theme.danger,
      Action::DeleteIconPack(pack.folder.clone()),
   ) {
      b.push_any(&mut controls, &mut trash);
   }
   controls = b.push_div(
      controls,
      b.switch_row(
         &format!("sunbird-icon-pack-{}", pack.folder),
         "",
         None,
         active == Some(pack.folder.as_str()),
         Action::ToggleIconPack(pack.folder.clone()),
      ),
   );
   frame(b, info, controls)
}

/// Turns pack `folder` on, replacing the one showing, or off, back to
/// Discord's own icons. Applying writes `icons.json`, so it runs off the UI
/// thread.
pub(super) fn toggle_icon_pack(folder: String, on: bool) {
   std::thread::spawn(move || {
      let result = icon_packs::set_enabled(&folder, on).map(|changed| {
         if on {
            format!("Icon pack {folder} on")
         } else if changed {
            format!("Icon pack {folder} off")
         } else {
            format!("Icon pack {folder} is off")
         }
      });
      report(result);
      crate::modal::force_redraw();
   });
}

/// Opens pack `folder`'s settings: what it is, and uninstalling it.
pub(super) fn open_icon_pack(folder: &str) {
   use crate::modal::{
      ModalButton,
      ModalSection,
      PageModalSpec,
   };

   let Some(pack) = icon_packs::packs().into_iter().find(|pack| pack.folder == folder) else {
      return;
   };
   let mut lines = vec![format!("{} icons", pack.icons)];
   if !pack.author.is_empty() {
      lines.push(format!("Author: {}", pack.author));
   }
   if !pack.version.is_empty() {
      lines.push(format!("Version: {}", pack.version));
   }
   lines.push(format!("Folder: icon-packs/{}", pack.folder));
   let text = if pack.description.is_empty() {
      lines.join("\n")
   } else {
      format!("{}\n\n{}", pack.description, lines.join("\n"))
   };
   let page_id = Arc::new(OnceLock::<u64>::new());
   let close_id = Arc::clone(&page_id);
   let uninstall_id = Arc::clone(&page_id);
   let deleted = pack.folder.clone();
   let id = crate::modal::open_page(PageModalSpec {
      title:    format!("{} icon pack", pack.name),
      sections: vec![
         ModalSection::Text {
            title: None,
            text,
         },
         ModalSection::Footer(vec![
            ModalButton {
               look: None,
               label:    "Uninstall".to_owned(),
               icon:     None,
               size:     None,
               danger:   true,
               primary:  false,
               on_press: Arc::new(move || {
                  if let Some(&id) = uninstall_id.get() {
                     crate::modal::close_page(id);
                  }
                  confirm_delete_icon_pack(&deleted);
               }),
            },
            ModalButton {
               look: None,
               label:    "Close".to_owned(),
               icon:     None,
               size:     None,
               danger:   false,
               primary:  true,
               on_press: Arc::new(move || {
                  if let Some(&id) = close_id.get() {
                     crate::modal::close_page(id);
                  }
               }),
            },
         ]),
      ],
      frames:   Vec::new(),
   });
   let _ = page_id.set(id);
}

/// Asks before uninstalling `folder`: importing it again brings it back.
pub(super) fn confirm_delete_icon_pack(folder: &str) {
   let deleted = folder.to_owned();
   confirm(
      format!("Delete icon pack {folder}?"),
      "The pack is removed from the icon-packs folder. Import it again to get it back.",
      "Delete",
      move || delete_icon_pack(deleted.clone()),
   );
}

/// Deletes pack `folder`, off the UI thread.
pub(super) fn delete_icon_pack(folder: String) {
   std::thread::spawn(move || {
      let result = icon_packs::remove(&folder).map(|()| format!("Uninstalled {folder}"));
      report(result);
      crate::modal::force_redraw();
   });
}

#[cfg(test)]
mod tests {
   use super::{
      decimals,
      invite_link,
      slider_fits,
      snap,
      website_link,
      written,
      written_decimals,
   };

   #[test]
   fn links_open_only_web_and_invite_urls() {
      assert_eq!(
         invite_link("abc-12").as_deref(),
         Some("https://discord.gg/abc-12")
      );
      assert_eq!(
         invite_link("discord.gg/xyz").as_deref(),
         Some("https://discord.gg/xyz")
      );
      assert_eq!(
         invite_link("https://discord.com/invite/q1").as_deref(),
         Some("https://discord.com/invite/q1")
      );
      assert_eq!(invite_link("javascript:alert(1)"), None);
      assert_eq!(invite_link("https://evil.example/x"), None);
      assert_eq!(invite_link(""), None);
      assert_eq!(
         website_link(" https://a.example ").as_deref(),
         Some("https://a.example")
      );
      assert_eq!(website_link("file:///c:/x"), None);
   }

   #[test]
   fn a_reset_ignores_queued_colors_and_the_next_pick_keeps_leading_zeroes() {
      let event = |revision| super::PageEvent::Picked {
         node: 9,
         color: 0x00_0A_BC,
         revision,
      };
      assert_eq!(super::input(event(0), 1), None);
      assert_eq!(super::input(event(1), 1), Some((9, "#000abc".to_owned())));
   }

   #[test]
   fn fields_write_huge_and_tiny_numbers_short() {
      assert_eq!(written(1.0e40), "1e40");
      assert_eq!(written(-5.0e-7), "-5e-7");
      assert_eq!(written(1.5), "1.5");
      assert_eq!(written(0.0), "0");
   }

   #[test]
   fn slider_values_keep_their_step_decimals() {
      assert_eq!(decimals(0.25), 1);
      assert_eq!(decimals(0.001), 3);
      assert_eq!(decimals(5.0), 0);
      assert_eq!(decimals(0.0), 0);
      // What a slider over 0..1 sends for 0.3.
      assert!((snap(f64::from(0.3_f32), 0.0, 1.0) - 0.3).abs() < f64::EPSILON);
      assert!((snap(12.0, 0.0, 100.0) - 12.0).abs() < f64::EPSILON);
      // A tiny range keeps its values rather than rounding them to zero.
      let tiny = snap(0.000_000_05, 0.0, 0.000_000_1);
      assert!((tiny - 0.000_000_05).abs() < 1.0e-18);
      // A range that starts off the step keeps the decimals it starts with.
      assert!((snap(1.125, 0.125, 100.125) - 1.125).abs() < f64::EPSILON);
      assert_eq!(written_decimals(0.125), 3);
      assert_eq!(written_decimals(100.0), 0);
   }

   #[test]
   fn plugin_sliders_snap_relative_to_the_minimum() {
      for (number, min, max, step, expected) in [
         (3.109, 1.0, 50.0, 0.25, 3.0),
         (3.13, 1.0, 50.0, 0.25, 3.25),
         (0.300_000_01, 0.1, 5.0, 0.1, 0.3),
         (1.123_45, 1.0, 2.0, 0.123_45, 1.123_45),
      ] {
         assert!((super::snap_step(number, min, max, step) - expected).abs() < f64::EPSILON);
      }
      assert!(!slider_fits(1.0, 2.0, 1.0e-10));
   }

   #[test]
   fn sliders_need_ranges_f32_can_tell_apart() {
      let fits = |min, max| slider_fits(min, max, super::slider_step(min, max));
      assert!(fits(0.0, 1.0));
      assert!(fits(0.0, 0.000_000_01));
      // Both ends round to the same f32.
      assert!(!fits(1.0, 1.000_000_01));
      assert!(!fits(0.0, f64::MAX));
   }
}
