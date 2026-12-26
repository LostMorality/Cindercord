//! Saves Discord attachments straight into the Downloads folder from the
//! image, link and message context menus, the way Equicord's
//! DirectFileDownload makes the download buttons save rather than open the
//! browser. Only Discord's own file hosts over `https` are saved; anything
//! that cannot be saved opens in the browser, as the original falls back to.

use std::cell::RefCell;

use sunbird::plugin::{
   files::save,
   http::{
      Method,
      Request,
      fetch,
   },
   host::defer,
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

/// The hosts the original lets through.
const ALLOWED_HOSTS: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];

/// The row's id in every menu.
const ROW: &str = "save";

/// The menus the row goes on, by listener tag pair `(rows, pressed)`.
const TARGETS: [(&str, u32, u32); 3] = [("image", 0, 1), ("link", 2, 3), ("message", 4, 5)];

/// The tag of a press on Discord's own Download button.
const PRESS: u32 = 6;

/// File endings Discord shows inline, for attachments without a content type.
const MEDIA_EXTENSIONS: [&str; 12] =
   ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "mp4", "webm", "mov", "m4v", "mkv"];

thread_local! {
   /// Links taken from Discord's own Download button, by what `defer` was
   /// given for them.
   static TAKEN: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

/// `url` when it is an `https` link on one of [`ALLOWED_HOSTS`].
fn allowed(url: &str) -> Option<&str> {
   let rest = url.strip_prefix("https://")?;
   let host = rest.split(['/', '?', '#']).next()?;
   let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
   let host = host.split_once(':').map_or(host, |(host, _)| host);
   ALLOWED_HOSTS
      .iter()
      .any(|known| host.eq_ignore_ascii_case(known))
      .then_some(url)
}

fn text_at(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text()
}

/// Whether an attachment shows inline as an image or video.
fn is_media(attachment: &Value) -> bool {
   if let Some(kind) = text_at(attachment, "content_type") {
      return kind.starts_with("image/") || kind.starts_with("video/");
   }
   text_at(attachment, "filename")
      .and_then(|name| {
         name
            .rsplit_once('.')
            .map(|(_, ext)| MEDIA_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
      })
      .unwrap_or(false)
}

/// The first of `keys` on `value` that is a saveable link.
fn first_allowed(value: &Value, keys: &[&str]) -> Option<String> {
   keys
      .iter()
      .find_map(|key| text_at(value, key).filter(|url| allowed(url).is_some()))
}

/// The message's attachments (media or not, by `media`) and, with media, its
/// embeds' images and videos, as saveable links.
fn message_files(message: &Value, media: bool) -> Vec<String> {
   let mut urls = Vec::new();
   let attachments = message.get("attachments").map(|list| list.items()).unwrap_or_default();
   for attachment in attachments.iter().filter(|attachment| is_media(attachment) == media) {
      if let Some(url) = first_allowed(attachment, &["url", "proxy_url"]) {
         urls.push(url);
      }
   }
   if media {
      for embed in message.get("embeds").map(|list| list.items()).unwrap_or_default() {
         for key in ["image", "video", "thumbnail"] {
            if let Some(url) = embed.get(key).and_then(|part| first_allowed(&part, &["url", "proxy_url"])) {
               urls.push(url);
               break;
            }
         }
      }
   }
   let mut seen = std::collections::HashSet::new();
   urls.retain(|url| seen.insert(url.clone()));
   urls
}

/// Whether `text` is a web address at all, as opposed to a file name or
/// other text the native menu hands over in place of one.
fn web_link(text: &str) -> bool {
   let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
   lower.starts_with("https://") || lower.starts_with("http://")
}

thread_local! {
   /// The last picture source no file was found for, logged once.
   static UNSAVED_SRC: RefCell<String> = const { RefCell::new(String::new()) };
}

fn note_unsaved(src: &str) {
   UNSAVED_SRC.with_borrow_mut(|last| {
      if last != src {
         src.clone_into(last);
         let shown: String = src.chars().take(200).collect();
         write(Level::Info, &format!("no Discord file for the picture source {shown:?}"));
      }
   });
}

/// The files the picture menu saves. Its own Discord link first; a source
/// that is no web link (GIF uploads, embed pictures) is matched by file name
/// against the message's media, or offers all of them; an outside picture
/// saves nothing. A saveable link the menu also opened on has its own row
/// with the same file, so the picture adds none then.
fn image_files(context: &Value) -> Vec<String> {
   // The original adds nothing to the menu in the media viewer.
   if context.get("viewer").is_some() {
      return Vec::new();
   }
   if text_at(context, "url").is_some_and(|url| allowed(&url).is_some()) {
      return Vec::new();
   }
   let src = text_at(context, "src");
   if let Some(src) = src.as_deref() {
      if allowed(src).is_some() {
         return vec![src.to_owned()];
      }
      if web_link(src) {
         note_unsaved(src);
         return Vec::new();
      }
   }
   let media = context
      .get("message")
      .map(|message| message_files(&message, true))
      .unwrap_or_default();
   if let Some(src) = src.as_deref() {
      if media.is_empty() {
         note_unsaved(src);
      }
      let wanted = file_name(src);
      let same = media
         .iter()
         .filter(|url| file_name(url).eq_ignore_ascii_case(&wanted))
         .cloned()
         .collect::<Vec<_>>();
      if same.len() == 1 {
         return same;
      }
   }
   media
}

/// The files a menu on the payload's target can save: see [`image_files`]
/// for pictures; the message menu offers its non-media attachments (file
/// cards).
fn files_of(payload: &Value) -> Vec<String> {
   let Some(target) = text_at(payload, "target") else {
      return Vec::new();
   };
   let Some(context) = payload.get("context") else {
      return Vec::new();
   };
   match target.as_str() {
      "link" => text_at(&context, "url")
         .filter(|url| allowed(url).is_some())
         .into_iter()
         .collect(),
      "image" => image_files(&context),
      "message" => context
         .get("message")
         .map(|message| message_files(&message, false))
         .unwrap_or_default(),
      _ => Vec::new(),
   }
}

/// Longest submenu label, so file names fit the menu.
const NAME_MAX: usize = 21;

/// `name` cut to [`NAME_MAX`] characters, keeping its file ending.
fn short_name(name: &str) -> String {
   if name.chars().count() <= NAME_MAX {
      return name.to_owned();
   }
   let ext = name
      .rsplit_once('.')
      .map(|(_, ext)| ext)
      .filter(|ext| !ext.is_empty() && ext.chars().count() <= 5)
      .map(|ext| format!(".{ext}"))
      .unwrap_or_default();
   let keep = NAME_MAX - 1 - ext.chars().count();
   let stem: String = name.chars().take(keep).collect();
   format!("{}…{ext}", stem.trim_end())
}

fn json_text(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

/// The rows for `files`: one row, with a submenu by file name when there are
/// several.
fn rows_for(target: &str, files: &[String]) -> String {
   if files.is_empty() {
      return "[]".to_owned();
   }
   let label = if target == "message" { "Save file" } else { "Save to Downloads" };
   if files.len() == 1 {
      return format!(r#"[{{"id":"{ROW}","label":"{label}"}}]"#);
   }
   let children = files
      .iter()
      .enumerate()
      .map(|(at, url)| format!(r#"{{"id":"{at}","label":{}}}"#, json_text(&short_name(&file_name(url)))))
      .collect::<Vec<_>>()
      .join(",");
   format!(r#"[{{"id":"{ROW}","label":"{label}","children":[{children}]}}]"#)
}

fn hex(byte: u8) -> Option<u8> {
   match byte {
      b'0'..=b'9' => Some(byte - b'0'),
      b'a'..=b'f' => Some(byte - b'a' + 10),
      b'A'..=b'F' => Some(byte - b'A' + 10),
      _ => None,
   }
}

/// `text` with its `%XX` escapes decoded, kept as it was when that is no
/// valid UTF-8.
fn percent_decode(text: &str) -> String {
   let bytes = text.as_bytes();
   let mut out = Vec::with_capacity(bytes.len());
   let mut at = 0;
   while at < bytes.len() {
      if bytes[at] == b'%'
         && let (Some(high), Some(low)) = (
            bytes.get(at + 1).copied().and_then(hex),
            bytes.get(at + 2).copied().and_then(hex),
         )
      {
         out.push(high << 4 | low);
         at += 3;
         continue;
      }
      out.push(bytes[at]);
      at += 1;
   }
   String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The file name the link's path ends in.
fn file_name(url: &str) -> String {
   let path = url.split(['?', '#']).next().unwrap_or(url);
   let last = path.rsplit('/').next().unwrap_or_default();
   let name = percent_decode(last);
   if name.trim().is_empty() {
      "attachment".to_owned()
   } else {
      name
   }
}

async fn download(url: &str) -> Result<Vec<u8>, String> {
   let response = fetch(Request {
      method:  Method::Get,
      url:     url.to_owned(),
      headers: Vec::new(),
      body:    None,
   })
   .await
   .map_err(String::from)?;
   if response.status == 200 {
      Ok(response.body)
   } else {
      Err(format!("HTTP {}", response.status))
   }
}

/// Saves `url`, opening it in the browser when that fails.
async fn save_attachment(url: &str) {
   let name = file_name(url);
   let saved = match download(url).await {
      Ok(bytes) => save(name.clone(), bytes).await,
      Err(err) => Err(err),
   };
   match saved {
      Ok(path) => toast(&format!("Saved to {path}")),
      Err(err) => {
         write(Level::Warn, &format!("saving {name}: {err}"));
         if open_url(url).is_err() {
            toast("Couldn't save the file");
         }
      },
   }
}

struct DirectFileDownload;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces, http, files],
   description: "Directly download files from Discord instead of opening them in the browser",
   version: "0.4.0",
   author: "Cindercord",
)]
impl Plugin for DirectFileDownload {
   async fn init() -> Result<(), String> {
      let menus = Surface::Menus.name();
      let mut held = Vec::new();
      let mut missing = Vec::new();
      for (target, rows, pressed) in TARGETS {
         let options = format!(r#"{{"target":"{target}"}}"#);
         let pair = listen(rows, menus, MenusKind::Rows.name(), &options).and_then(|rows| {
            listen(pressed, menus, MenusKind::Pressed.name(), &options)
               .map(|pressed| (rows, pressed))
         });
         match pair {
            Ok((rows, pressed)) => held.extend([rows, pressed]),
            Err(err) => missing.push(format!("{target} menu: {}", err.name())),
         }
      }
      if held.is_empty() {
         return Err(format!("{}: needs the menus surface", missing.join(", ")));
      }
      for why in &missing {
         write(Level::Info, &format!("no row on the {why}"));
      }
      // Where the client doesn't say what its Download button is about, the
      // rows are the only way.
      match listen(PRESS, menus, MenusKind::Download.name(), "null") {
         Ok(press) => held.push(press),
         Err(err) => write(Level::Info, &format!("Discord keeps its button: {}", err.name())),
      }
      LISTENERS.set(held);
      Ok(())
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let Some(payload) = Value::parse(&payload) else {
         return Some("[]".to_owned());
      };
      if tag == PRESS {
         let url = text_at(&payload, "url").filter(|url| allowed(url).is_some())?;
         let id = TAKEN.with_borrow_mut(|taken| {
            let id = taken.last().map_or(0, |(id, _)| id + 1);
            taken.push((id, url));
            id
         });
         defer(PRESS, id);
         return Some(r#"{"taken":true}"#.to_owned());
      }
      let target = text_at(&payload, "target").unwrap_or_default();
      Some(rows_for(&target, &files_of(&payload)))
   }

   async fn deferred(_tag: u32, id: u64) {
      let url = TAKEN.with_borrow_mut(|taken| {
         let at = taken.iter().position(|(held, _)| *held == id)?;
         Some(taken.remove(at).1)
      });
      if let Some(url) = url {
         save_attachment(&url).await;
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      if text_at(&pressed, "id").as_deref() != Some(ROW) {
         return;
      }
      let files = files_of(&pressed);
      let at = text_at(&pressed, "child")
         .and_then(|child| child.parse::<usize>().ok())
         .unwrap_or(0);
      match files.get(at) {
         Some(url) => save_attachment(url).await,
         None => toast("That isn't a Discord file"),
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn hosts() {
      assert!(allowed("https://cdn.discordapp.com/attachments/1/2/a.png").is_some());
      assert!(allowed("https://MEDIA.discordapp.net/x").is_some());
      assert!(allowed("http://cdn.discordapp.com/a").is_none());
      assert!(allowed("https://cdn.discordapp.com.evil.test/a").is_none());
      assert!(allowed("https://evil.test/cdn.discordapp.com/a").is_none());
   }

   #[test]
   fn short_names() {
      assert_eq!(short_name("cat.gif"), "cat.gif");
      assert_eq!(short_name("a_very_long_file_name_here.png"), "a_very_long_file….png");
      assert_eq!(short_name("a_very_long_file_name_here.png").chars().count(), NAME_MAX);
      assert_eq!(short_name("abcdefghijklmnopqrstuvwxyz").chars().count(), NAME_MAX);
   }

   #[test]
   fn json_texts() {
      assert_eq!(json_text("a\"b\\c\n"), r#""a\"b\\c\u000a""#);
   }

   #[test]
   fn names() {
      assert_eq!(
         file_name("https://cdn.discordapp.com/attachments/1/2/my%20file.zip?ex=1&hm=2"),
         "my file.zip"
      );
      assert_eq!(file_name("https://cdn.discordapp.com/"), "attachment");
   }

   fn files(target: &str, context: &str) -> Vec<String> {
      let payload = format!(r#"{{"target":"{target}","context":{context}}}"#);
      files_of(&Value::parse(&payload).expect("test payload"))
   }

   const GIFS: &str = r#"{"attachments":[
      {"filename":"one.gif","content_type":"image/gif","url":"https://cdn.discordapp.com/attachments/1/2/one.gif"},
      {"filename":"two.gif","content_type":"image/gif","url":"https://cdn.discordapp.com/attachments/1/3/two.gif"},
      {"filename":"b3test.txt","content_type":"text/plain","url":"https://cdn.discordapp.com/attachments/1/4/b3test.txt"}]}"#;

   #[test]
   fn picture_without_a_link_offers_the_media() {
      let context = format!(r#"{{"message":{GIFS}}}"#);
      assert_eq!(files("image", &context).len(), 2);
      let context = format!(r#"{{"src":"image/gif","message":{GIFS}}}"#);
      assert_eq!(files("image", &context).len(), 2);
      let context = format!(r#"{{"src":"two.gif","message":{GIFS}}}"#);
      assert_eq!(files("image", &context), ["https://cdn.discordapp.com/attachments/1/3/two.gif"]);
      assert_eq!(files("message", &context), ["https://cdn.discordapp.com/attachments/1/4/b3test.txt"]);
   }

   #[test]
   fn outside_picture_saves_nothing() {
      let context = format!(r#"{{"src":"https://evil.test/a.png","message":{GIFS}}}"#);
      assert!(files("image", &context).is_empty());
   }

   #[test]
   fn link_and_picture_add_one_row() {
      let link = "https://cdn.discordapp.com/attachments/1/2/one.gif";
      let context = format!(r#"{{"url":"{link}","src":"{link}","message":{GIFS}}}"#);
      assert_eq!(files("link", &context), [link]);
      assert!(files("image", &context).is_empty());
      let context = format!(r#"{{"url":"https://evil.test/a.png","src":"{link}"}}"#);
      assert!(files("link", &context).is_empty());
      assert_eq!(files("image", &context), [link]);
   }
}
