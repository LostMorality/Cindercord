//! Pictures drawn in place of a person's avatar or banner.
//!
//! The `profile` surface's `picture` keeps a web address or a file's bytes and
//! answers a name in the shape of Discord's own avatar hashes. A plugin puts
//! that name where a person's `avatar` or `banner` goes, so every place that
//! draws one asks for it under Discord's address, and `libdiscord_media::fetch`
//! ([`crate::badges`]) reads the kept picture there instead. Files are read
//! from a listener on this machine that answers only for names it holds.
//!
//! What is kept stays on disk, since Discord caches the people it was put on
//! and draws them before plugins start.

use std::{
   collections::HashMap,
   fs,
   io::{
      Read as _,
      Write as _,
   },
   net::{
      Ipv4Addr,
      Shutdown,
      TcpListener,
      TcpStream,
   },
   path::PathBuf,
   sync::{
      LazyLock,
      OnceLock,
      PoisonError,
      RwLock,
   },
   thread,
   time::Duration,
};

use base64::{
   Engine as _,
   prelude::BASE64_STANDARD,
};
use phoenix_runtime::SurfaceError;
use serde::Deserialize;
use serde_json::json;
use sha2::{
   Digest as _,
   Sha256,
};

/// The folder in Cindercord's own that holds them.
const FOLDER: &str = "pictures";
const LINK: &str = "url";
const FILE: &str = "img";
/// The size the original takes.
const MAX_FILE: usize = 10 * 1024 * 1024;
const MAX_URL: usize = 2048;
const MAX_HEAD: usize = 64 * 1024;
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
   Url(String),
   File,
}

type Kept = HashMap<String, Source>;

static KEPT: LazyLock<RwLock<Kept>> = LazyLock::new(|| RwLock::new(on_disk()));

#[derive(Deserialize)]
struct Args {
   url:  Option<String>,
   data: Option<String>,
   id:   Option<String>,
}

fn folder() -> Option<PathBuf> {
   Some(phoenix_runtime::state()?.home.join(FOLDER))
}

/// Whether `name` has the shape [`name_of`] gives: 32 hex digits, `a_` before
/// them for a picture that moves.
fn is_name(name: &str) -> bool {
   let digits = name.strip_prefix("a_").unwrap_or(name);
   digits.len() == 32
      && digits
         .bytes()
         .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// What was kept in earlier sessions.
fn on_disk() -> Kept {
   let Some(files) = folder().and_then(|folder| fs::read_dir(folder).ok()) else {
      return Kept::new();
   };
   files
      .flatten()
      .filter_map(|file| {
         let path = file.path();
         let name = path.file_stem()?.to_str()?.to_owned();
         let source = match path.extension()?.to_str()? {
            LINK => Source::Url(web(&fs::read_to_string(&path).ok()?)?),
            FILE => Source::File,
            _ => return None,
         };
         is_name(&name).then_some((name, source))
      })
      .collect()
}

fn web(url: &str) -> Option<String> {
   let url = url.trim();
   let host = url
      .strip_prefix("https://")
      .or_else(|| url.strip_prefix("http://"))?;
   let usable = !host.is_empty()
      && url.len() <= MAX_URL
      && !url.contains(|c: char| c.is_control() || c.is_whitespace());
   usable.then(|| url.to_owned())
}

/// The MIME type of a picture the client draws, by its first bytes.
fn kind(bytes: &[u8]) -> Option<&'static str> {
   if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
      return Some("image/png");
   }
   if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
      return Some("image/jpeg");
   }
   if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
      return Some("image/gif");
   }
   if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
      return Some("image/webp");
   }
   let brand = bytes.get(4..12)?;
   (brand == b"ftypavif" || brand == b"ftypavis").then_some("image/avif")
}

/// The name for `bytes`, marked the way Discord marks the avatars that move,
/// which it asks for differently.
fn name_of(bytes: &[u8], moves: bool) -> String {
   use std::fmt::Write as _;

   let digest = Sha256::digest(bytes);
   let mut name = String::from(if moves { "a_" } else { "" });
   for byte in &digest[..16] {
      let _ = write!(name, "{byte:02x}");
   }
   name
}

/// Whether the picture at `url` moves, as far as its address says.
fn moves(url: &str) -> bool {
   let path = url.split(['?', '#']).next().unwrap_or(url);
   path.to_ascii_lowercase().ends_with(".gif")
}

fn keep(name: &str, source: Source, extension: &str, bytes: &[u8]) -> Result<(), SurfaceError> {
   if KEPT
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .contains_key(name)
   {
      return Ok(());
   }
   let folder = folder().ok_or(SurfaceError::Failed)?;
   let written = fs::create_dir_all(&folder).and_then(|()| {
      // Written whole or not at all, since a name is never written twice.
      let half = folder.join(format!("{name}.part"));
      fs::write(&half, bytes)?;
      fs::rename(&half, folder.join(format!("{name}.{extension}")))
   });
   if let Err(err) = written {
      log::warn!("pictures: {err}");
      return Err(SurfaceError::Failed);
   }
   KEPT
      .write()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(name.to_owned(), source);
   Ok(())
}

/// The `profile` surface's `picture`, `read-picture` and `forget-picture`.
pub fn call(op: &str, args: &str) -> Result<String, SurfaceError> {
   let args = serde_json::from_str::<Args>(args).map_err(|_| SurfaceError::Invalid)?;
   if op == "picture" {
      let name = match (args.url, args.data) {
         (Some(url), None) => {
            let url = web(&url).ok_or(SurfaceError::Invalid)?;
            let name = name_of(url.as_bytes(), moves(&url));
            keep(&name, Source::Url(url.clone()), LINK, url.as_bytes())?;
            name
         },
         (None, Some(data)) => {
            if data.len() > MAX_FILE.div_ceil(3) * 4 + 64 {
               return Err(SurfaceError::Invalid);
            }
            let bytes = BASE64_STANDARD
               .decode(data)
               .map_err(|_| SurfaceError::Invalid)?;
            let kind = kind(&bytes)
               .filter(|_| bytes.len() <= MAX_FILE)
               .ok_or(SurfaceError::Invalid)?;
            let name = name_of(&bytes, kind == "image/gif");
            keep(&name, Source::File, FILE, &bytes)?;
            name
         },
         _ => return Err(SurfaceError::Invalid),
      };
      return Ok(json!({ "id": name }).to_string());
   }
   let name = args
      .id
      .filter(|name| is_name(name))
      .ok_or(SurfaceError::Invalid)?;
   match op {
      "read-picture" => {
         let source = KEPT
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&name)
            .cloned();
         match source {
            None => Ok("null".to_owned()),
            Some(Source::Url(url)) => Ok(json!({ "url": url }).to_string()),
            Some(Source::File) => {
               let bytes = file(&name).ok_or(SurfaceError::Failed)?;
               let mime = kind(&bytes).ok_or(SurfaceError::Failed)?;
               Ok(json!({ "mime": mime, "data": BASE64_STANDARD.encode(bytes) }).to_string())
            },
         }
      },
      "forget-picture" => {
         let source = KEPT
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&name);
         if let (Some(source), Some(folder)) = (source, folder()) {
            let extension = if source == Source::File { FILE } else { LINK };
            let _ = fs::remove_file(folder.join(format!("{name}.{extension}")));
         }
         Ok("null".to_owned())
      },
      _ => Err(SurfaceError::Invalid),
   }
}

fn file(name: &str) -> Option<Vec<u8>> {
   fs::read(folder()?.join(format!("{name}.{FILE}"))).ok()
}

/// The name in one of Discord's avatar or banner addresses:
/// `/avatars/{user}/{name}.webp?size=80`, or a server's
/// `/guilds/{guild}/users/{user}/avatars/{name}.png`.
fn asked(url: &str) -> Option<&str> {
   let path = url.split(['?', '#']).next()?;
   if !path.contains("/avatars/") && !path.contains("/banners/") {
      return None;
   }
   let name = path.rsplit('/').next()?.split('.').next()?;
   is_name(name).then_some(name)
}

/// Where the picture Discord asks for at `url` really is, when it is a kept
/// one.
pub fn real(url: &str) -> Option<String> {
   let name = asked(url)?;
   // Read once, so not before there is a folder to read.
   phoenix_runtime::state()?;
   let source = KEPT
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .get(name)
      .cloned()?;
   match source {
      Source::Url(url) => Some(url),
      Source::File => port().map(|port| format!("http://127.0.0.1:{port}/{name}")),
   }
}

fn port() -> Option<u16> {
   static PORT: OnceLock<Option<u16>> = OnceLock::new();
   *PORT.get_or_init(|| {
      let listen = || {
         let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
         let port = listener.local_addr()?.port();
         thread::Builder::new()
            .name("cindercord-pictures".to_owned())
            .spawn(move || {
               for stream in listener.incoming().flatten() {
                  thread::spawn(move || answer(stream));
               }
            })?;
         Ok(port)
      };
      listen()
         .inspect_err(|err: &std::io::Error| log::error!("pictures: no local listener: {err}"))
         .ok()
   })
}

/// The name a request's first line asks for.
fn wanted(head: &[u8]) -> Option<&str> {
   let line = head.split(|&byte| byte == b'\r').next()?;
   let mut words = std::str::from_utf8(line).ok()?.split(' ');
   let name = (words.next()? == "GET").then(|| words.next())??.strip_prefix('/')?;
   is_name(name).then_some(name)
}

fn answer(mut stream: TcpStream) {
   let _ = stream.set_read_timeout(Some(WAIT));
   let _ = stream.set_write_timeout(Some(WAIT));
   let mut head = Vec::new();
   let mut chunk = [0; 4096];
   while !head.windows(4).any(|end| end == b"\r\n\r\n") && head.len() < MAX_HEAD {
      match stream.read(&mut chunk) {
         Ok(0) | Err(_) => return,
         Ok(read) => head.extend_from_slice(&chunk[..read]),
      }
   }
   let picture = wanted(&head).and_then(file);
   let (status, mime, body) = picture.as_ref().map_or_else(
      || ("404 Not Found", None, &[][..]),
      |bytes| ("200 OK", kind(bytes), bytes.as_slice()),
   );
   let head = format!(
      "HTTP/1.1 {status}\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
      mime.unwrap_or("text/plain"),
      body.len()
   );
   let _ = stream.write_all(head.as_bytes());
   let _ = stream.write_all(body);
   let _ = stream.shutdown(Shutdown::Write);
   // Waits for the client to close, so the close never resets the answer.
   let _ = stream.read(&mut chunk);
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn names_look_like_discords_own() {
      let still = name_of(b"https://example.com/a.png", false);
      assert_eq!(still.len(), 32);
      assert!(is_name(&still));
      let moving = name_of(b"x", true);
      assert!(moving.starts_with("a_") && is_name(&moving));
      assert_ne!(still, name_of(b"https://example.com/b.png", false));
      for not in ["", "a_", "..", "0123456789abcdef0123456789abcdeg", "../../../../../../../../../../../"] {
         assert!(!is_name(not), "{not}");
      }
   }

   #[test]
   fn finds_the_name_in_discords_addresses() {
      let name = "0123456789abcdef0123456789abcdef";
      for url in [
         format!("https://cdn.discordapp.com/avatars/1/{name}.webp?size=80"),
         format!("https://cdn.discordapp.com/banners/1/{name}.png"),
         format!("https://cdn.discordapp.com/guilds/2/users/1/avatars/{name}.webp?size=80#x"),
      ] {
         assert_eq!(asked(&url), Some(name));
      }
      let moving = format!("https://cdn.discordapp.com/avatars/1/a_{name}.gif");
      assert_eq!(asked(&moving), Some(&moving[37..71]));
      assert_eq!(asked(&format!("https://cdn.discordapp.com/icons/1/{name}.png")), None);
      assert_eq!(asked("https://cdn.discordapp.com/embed/avatars/1.png"), None);
   }

   #[test]
   fn takes_web_addresses_only() {
      assert_eq!(web(" https://a.b/c.png ").as_deref(), Some("https://a.b/c.png"));
      assert!(web("http://a.b/c").is_some());
      for not in ["", "https://", "file:///c", "data:image/png;base64,", "https://a b", "ftp://a"] {
         assert_eq!(web(not), None, "{not}");
      }
      assert!(moves("https://a.b/c.GIF?x=1"));
      assert!(!moves("https://a.b/gif"));
      assert!(!moves("https://a.b/\u{e9}\u{e9}\u{e9}a"));
   }

   #[test]
   fn knows_pictures_by_their_bytes() {
      assert_eq!(kind(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
      assert_eq!(kind(b"GIF89a...."), Some("image/gif"));
      assert_eq!(kind(b"RIFF....WEBPVP8 "), Some("image/webp"));
      assert_eq!(kind(b"\0\0\0\x20ftypavif"), Some("image/avif"));
      assert_eq!(kind(b"<svg/>"), None);
      assert_eq!(kind(b""), None);
   }

   #[test]
   fn the_listener_answers_for_names_alone() {
      let name = "0123456789abcdef0123456789abcdef";
      let head = format!("GET /{name} HTTP/1.1\r\nhost: x\r\n\r\n");
      assert_eq!(wanted(head.as_bytes()), Some(name));
      assert_eq!(wanted(b"GET /../secret HTTP/1.1\r\n\r\n"), None);
      assert_eq!(wanted(format!("POST /{name} HTTP/1.1\r\n\r\n").as_bytes()), None);
   }
}
