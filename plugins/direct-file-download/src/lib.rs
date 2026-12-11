//! Saves Discord attachments straight into the Downloads folder from the
//! image and link context menus, the way Equicord's DirectFileDownload makes
//! the download buttons save rather than open the browser. Only Discord's own
//! file hosts over `https` are saved; anything that cannot be saved opens in
//! the browser, as the original falls back to.

use std::cell::RefCell;

use sunbird::plugin::{
   files::save,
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

/// The row's id in both menus.
const ROW: &str = "save";

/// The menus the row goes on, by listener tag pair `(rows, pressed)`.
const TARGETS: [(&str, u32, u32); 2] = [("image", 0, 1), ("link", 2, 3)];

thread_local! {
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

/// The link a menu on `target` was opened on, from its payload.
fn link_of(payload: &str) -> Option<String> {
   let payload = Value::parse(payload)?;
   let target = payload.get("target")?.text()?;
   let context = payload.get("context")?;
   let key = if target == "image" { "src" } else { "url" };
   let url = context.get(key)?.text()?;
   allowed(&url).map(str::to_owned)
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
   description: "Directly download files from Discord instead of opening them in the browser: Save to Downloads in the image and file link menus",
   version: "0.2.0",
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
      LISTENERS.set(held);
      Ok(())
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let rows = if link_of(&payload).is_some() {
         format!(r#"[{{"id":"{ROW}","label":"Save to Downloads"}}]"#)
      } else {
         "[]".to_owned()
      };
      Some(rows)
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let pressed = Value::parse(&payload);
      if pressed
         .as_ref()
         .and_then(|pressed| pressed.get("id"))
         .and_then(|id| id.text())
         .as_deref()
         != Some(ROW)
      {
         return;
      }
      match link_of(&payload) {
         Some(url) => save_attachment(&url).await,
         None => toast("That link isn't a Discord file"),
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
   fn names() {
      assert_eq!(
         file_name("https://cdn.discordapp.com/attachments/1/2/my%20file.zip?ex=1&hm=2"),
         "my file.zip"
      );
      assert_eq!(file_name("https://cdn.discordapp.com/"), "attachment");
   }
}
