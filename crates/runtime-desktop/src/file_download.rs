//! A Download button on the message hover bar, for
//! `Tweak::RestoreFileDownloadButton`.
//!
//! Electron Equicord puts the download icon back on file attachments. Phoenix
//! draws those cards natively, so the button sits on the hover bar of any
//! message with a non-media attachment instead, and saves each such file into
//! the user's Downloads folder.

use std::sync::atomic::{
   AtomicBool,
   Ordering,
};

use phoenix_runtime::{
   fetch::{
      self,
      Request,
   },
   wasm::files,
};

use crate::hover_bar::{
   self,
   Button,
   Owner,
};

/// The button's id: below the wasm-owned bit and far above the ids the JS
/// engine counts up from 1.
pub const BUTTON: u64 = (1 << 62) | 0x0F11E;
const LABEL: &str = "Download";
const ICON: &str = "Download";
const PLUGIN: &str = "Tweaks";
/// Files one press saves at most.
const MAX_FILES: usize = 10;
/// Hosts attachments are served from.
const HOSTS: [&str; 2] = [
   "https://cdn.discordapp.com/",
   "https://media.discordapp.net/",
];

static SHOWN: AtomicBool = AtomicBool::new(false);

/// An attachment the button saves.
#[derive(Debug, PartialEq, Eq)]
pub struct File {
   pub name: String,
   pub url:  String,
   pub size: Option<u64>,
}

/// Whether this build can draw the button.
pub fn ready() -> bool {
   hover_bar::ready() && crate::context_menu::mana_name(ICON).is_some()
}

/// Adds the button while any plugin holds the tweak.
pub fn enable(on: bool) {
   if SHOWN.swap(on, Ordering::AcqRel) == on {
      return;
   }
   if !on {
      hover_bar::removed(BUTTON);
      return;
   }
   let added = hover_bar::add(Button {
      id:          BUTTON,
      plugin:      PLUGIN.to_owned(),
      icon:        Some(phoenix_runtime::IconSpec::Mana(ICON.to_owned())),
      tooltip:     LABEL.to_owned(),
      danger:      false,
      priority:    0,
      conditional: true,
      owner:       Owner::Native,
   });
   if let Err(err) = added {
      log::warn!("file download: hover bar refused the button: {err:?}");
      SHOWN.store(false, Ordering::Release);
   }
}

/// Whether the button shows on the message `json`.
pub fn shows(json: &str) -> bool {
   SHOWN.load(Ordering::Acquire) && !files_of(json).is_empty()
}

/// The button's press on the hover bar's worker thread: saves each file of
/// the message `json` into Downloads.
pub fn pressed(json: &str) {
   if !SHOWN.load(Ordering::Acquire) {
      return;
   }
   let found = files_of(json);
   if found.is_empty() {
      return;
   }
   let Some(dir) = files::downloads() else {
      phoenix_ui_desktop::toast("Download failed: no Downloads folder");
      return;
   };
   let mut saved = Vec::new();
   let mut failed = Vec::new();
   for file in found.iter().take(MAX_FILES) {
      match download(file).and_then(|bytes| {
         files::save_into(&dir, &file.name, &bytes).map_err(|err| err.to_string())
      }) {
         Ok(path) => {
            log::info!("file download: saved {}", path.display());
            saved.push(path.file_name().map_or_else(
               || file.name.clone(),
               |name| name.to_string_lossy().into_owned(),
            ));
         },
         Err(err) => {
            log::warn!("file download: {}: {err}", file.name);
            failed.push(file.name.clone());
         },
      }
   }
   phoenix_ui_desktop::toast(&summary(&saved, &failed));
}

fn summary(saved: &[String], failed: &[String]) -> String {
   match (saved, failed) {
      ([one], []) => format!("Saved {one} to Downloads"),
      (_, []) => format!("Saved {} to Downloads", file_count(saved.len())),
      ([], [one]) => format!("Download failed: {one}"),
      ([], _) => format!("{} downloads failed", failed.len()),
      _ => format!("Saved {}, {} failed", file_count(saved.len()), failed.len()),
   }
}

fn file_count(count: usize) -> String {
   if count == 1 {
      "1 file".to_owned()
   } else {
      format!("{count} files")
   }
}

fn allowed(url: &str) -> bool {
   HOSTS.iter().any(|host| url.starts_with(host))
}

fn download(file: &File) -> Result<Vec<u8>, String> {
   if file.size.is_some_and(|size| size > files::MAX_SAVE as u64) {
      return Err(format!("over the {} byte limit", files::MAX_SAVE));
   }
   let request = Request {
      url:              file.url.clone(),
      method:           "GET".to_owned(),
      headers:          Vec::new(),
      body:             None,
      follow_redirects: false,
   };
   let response = fetch::send_within(request, allowed).map_err(|err| err.to_string())?;
   match response.status {
      200..=299 if response.body.len() <= files::MAX_SAVE => Ok(response.body),
      200..=299 => Err(format!("over the {} byte limit", files::MAX_SAVE)),
      status => Err(format!("HTTP {status}")),
   }
}

/// Whether an attachment is one Discord draws as media, with its own player
/// or viewer, rather than as a file card.
fn is_media(attachment: &serde_json::Value) -> bool {
   let kind = attachment
      .get("content_type")
      .and_then(serde_json::Value::as_str)
      .unwrap_or_default()
      .to_ascii_lowercase();
   if ["image/", "video/", "audio/"]
      .iter()
      .any(|prefix| kind.starts_with(prefix))
   {
      return true;
   }
   kind.is_empty()
      && attachment
         .get("width")
         .is_some_and(|width| !width.is_null())
}

/// The attachments of `message` and of the messages it forwards.
fn attachments_of(message: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
   let own = message.get("attachments");
   let forwarded = message
      .get("message_snapshots")
      .and_then(serde_json::Value::as_array)
      .into_iter()
      .flatten()
      .filter_map(|snapshot| snapshot.get("message")?.get("attachments"));
   own.into_iter()
      .chain(forwarded)
      .filter_map(serde_json::Value::as_array)
      .flatten()
}

/// The non-media attachments of the message `json`, its own and forwarded
/// ones, that the button can save.
pub fn files_of(json: &str) -> Vec<File> {
   let Ok(message) = serde_json::from_str::<serde_json::Value>(json) else {
      return Vec::new();
   };
   attachments_of(&message)
      .filter(|attachment| !is_media(attachment))
      .filter_map(|attachment| {
         let url = attachment.get("url").and_then(serde_json::Value::as_str)?;
         if !allowed(url) {
            return None;
         }
         let name = attachment
            .get("filename")
            .and_then(serde_json::Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("attachment");
         Some(File {
            name: name.to_owned(),
            url:  url.to_owned(),
            size: attachment.get("size").and_then(serde_json::Value::as_u64),
         })
      })
      .collect()
}

#[cfg(test)]
mod tests {
   use super::{
      BUTTON,
      File,
      files_of,
      summary,
   };

   #[test]
   fn button_id_is_never_a_plugin_id() {
      assert_eq!(BUTTON & phoenix_runtime::wasm::OWNED, 0);
      assert!(BUTTON > u64::from(u32::MAX));
      assert_ne!(BUTTON, crate::account_standing::BUTTON);
   }

   #[test]
   fn only_file_attachments_count() {
      let json = r#"{"attachments":[
         {"filename":"a.png","url":"https://cdn.discordapp.com/attachments/1/2/a.png","content_type":"image/png","width":10,"height":10},
         {"filename":"b.mp4","url":"https://cdn.discordapp.com/attachments/1/3/b.mp4","content_type":"video/mp4"},
         {"filename":"c.ogg","url":"https://cdn.discordapp.com/attachments/1/4/c.ogg","content_type":"audio/ogg"},
         {"filename":"d.txt","url":"https://cdn.discordapp.com/attachments/1/5/d.txt","content_type":"text/plain; charset=utf-8","size":12},
         {"filename":"e.luau","url":"https://cdn.discordapp.com/attachments/1/6/e.luau","content_type":null},
         {"filename":"f.zip","url":"https://evil.example/f.zip"},
         {"filename":"g.bin","url":"https://cdn.discordapp.com/attachments/1/7/g.bin","width":4}
      ]}"#;
      assert_eq!(files_of(json), vec![
         File {
            name: "d.txt".to_owned(),
            url:  "https://cdn.discordapp.com/attachments/1/5/d.txt".to_owned(),
            size: Some(12),
         },
         File {
            name: "e.luau".to_owned(),
            url:  "https://cdn.discordapp.com/attachments/1/6/e.luau".to_owned(),
            size: None,
         },
      ]);
   }

   #[test]
   fn messages_without_files_show_nothing() {
      assert_eq!(files_of("{}"), Vec::new());
      assert_eq!(files_of("not json"), Vec::new());
      assert_eq!(files_of(r#"{"attachments":[]}"#), Vec::new());
      assert_eq!(files_of(r#"{"id":"1","channel_id":"2"}"#), Vec::new());
   }

   #[test]
   fn forwarded_files_count() {
      let json = r#"{"attachments":[],"message_snapshots":[{"message":{"attachments":[
         {"title":"part 1","filename":"part1.zip","url":"https://cdn.discordapp.com/attachments/1/2/part1.zip","size":7}
      ]}}]}"#;
      assert_eq!(files_of(json), vec![File {
         name: "part1.zip".to_owned(),
         url:  "https://cdn.discordapp.com/attachments/1/2/part1.zip".to_owned(),
         size: Some(7),
      }]);
   }

   #[test]
   fn blank_names_get_a_default() {
      let json = r#"{"attachments":[{"filename":"  ","url":"https://cdn.discordapp.com/x"}]}"#;
      assert_eq!(files_of(json)[0].name, "attachment");
   }

   #[test]
   fn summaries_read_plainly() {
      let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
      assert_eq!(summary(&s(&["a.txt"]), &[]), "Saved a.txt to Downloads");
      assert_eq!(summary(&s(&["a", "b"]), &[]), "Saved 2 files to Downloads");
      assert_eq!(summary(&[], &s(&["a"])), "Download failed: a");
      assert_eq!(summary(&[], &s(&["a", "b"])), "2 downloads failed");
      assert_eq!(summary(&s(&["a"]), &s(&["b"])), "Saved 1 file, 1 failed");
   }
}
