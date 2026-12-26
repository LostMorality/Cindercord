//! Pictures of the user's own for someone's avatar or banner, which the client
//! keeps and draws by a name that takes the place of Discord's hash.

use std::cell::Cell;

use sunbird::plugin::{
   files::{
      open as open_file,
      save as save_file,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   surfaces::call,
   ui::toast,
};
use sunbird_sdk::{
   ProfileOp,
   Surface,
};

use crate::{
   STATE,
   ToJson,
   sunbird,
};

const EXPORT_NAME: &str = "edit-users-images.json";
const MAX_IMAGE: usize = 10 * 1024 * 1024;
pub const TYPES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "avif"];
const NOT_AN_IMAGE: &str = "Choose a PNG, JPEG, GIF, WebP, or AVIF image.";
const TOO_BIG: &str = "Images must be 10 MB or smaller.";
const NOT_DECODED: &str = "The selected file could not be decoded as an image.";
pub const BAD_URL: &str = "Image URLs must start with http:// or https://.";

thread_local! {
   /// Whether the client draws pictures of ours in place of Discord's.
   static DRAWS: Cell<bool> = const { Cell::new(false) };
}

/// One picture an edit puts on someone.
#[derive(Clone, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub struct Picture {
   #[json(default)]
   pub url:  String,
   /// The name the client gave the picture at `url`.
   pub link: Option<String>,
   /// The name of a file the user chose, which goes over `url`.
   pub file: Option<String>,
}

impl Picture {
   pub fn is_blank(&self) -> bool {
      self.url.is_empty() && self.file.is_none()
   }

   /// What to put where Discord's hash goes.
   pub fn name(&self) -> Option<&String> {
      self.file.as_ref().or(self.link.as_ref())
   }
}

fn ask(op: ProfileOp, args: &str) -> Option<Value> {
   let answer = call(Surface::Profile.name(), op.name(), args).ok()?;
   Value::parse(&answer)
}

/// Notes whether this client takes pictures.
pub fn probe() {
   let args = "{\"id\":\"00000000000000000000000000000000\"}";
   DRAWS.set(ask(ProfileOp::ReadPicture, args).is_some());
}

pub fn drawn() -> bool {
   DRAWS.get()
}

pub fn is_web(url: &str) -> bool {
   let lower = url
      .get(..url.len().min(8))
      .unwrap_or_default()
      .to_ascii_lowercase();
   lower.starts_with("http://") || lower.starts_with("https://")
}

fn keep(args: &str) -> Option<String> {
   ask(ProfileOp::Picture, args)?.get("id")?.text()
}

/// Has the client keep the picture at `url`, and names it.
pub fn keep_url(url: &str) -> Option<String> {
   // The client takes the scheme in lower case.
   let (scheme, rest) = url.split_once(':')?;
   let url = format!("{}:{rest}", scheme.to_ascii_lowercase());
   keep(&format!("{{\"url\":{}}}", url.to_json()))
}

/// Has the client keep the picture `bytes`, and names it.
pub fn keep_file(bytes: &[u8]) -> Result<String, String> {
   check(bytes)?;
   keep(&format!("{{\"data\":\"{}\"}}", base64(bytes))).ok_or_else(|| NOT_DECODED.to_owned())
}

pub fn forget(name: &str) {
   let _ = ask(
      ProfileOp::ForgetPicture,
      &format!("{{\"id\":{}}}", name.to_json()),
   );
}

/// What is wrong with a picture the user chose, in the original's words.
pub fn check(bytes: &[u8]) -> Result<(), String> {
   let known = bytes.starts_with(b"\x89PNG\r\n\x1a\n")
      || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
      || bytes.starts_with(b"GIF8")
      || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
      || matches!(bytes.get(4..12), Some(b"ftypavif" | b"ftypavis"));
   if !known {
      return Err(NOT_AN_IMAGE.to_owned());
   }
   if bytes.len() > MAX_IMAGE {
      return Err(TOO_BIG.to_owned());
   }
   Ok(())
}

fn base64(bytes: &[u8]) -> String {
   const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let byte = |at: usize| u32::from(chunk.get(at).copied().unwrap_or(0));
      let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
      for at in 0..4 {
         out.push(if at <= chunk.len() {
            char::from(DIGITS[(bits >> (18 - 6 * at) & 63) as usize])
         } else {
            '='
         });
      }
   }
   out
}

/// The files kept, as the original's backup writes them.
fn backup() -> String {
   let files = STATE.with_borrow(|state| {
      state
         .edits
         .0
         .iter()
         .map(|(id, edit)| (*id, [edit.avatar.file.clone(), edit.banner.file.clone()]))
         .collect::<Vec<_>>()
   });
   let mut people = Vec::new();
   for (id, files) in files {
      let images = ["avatar", "banner"]
         .into_iter()
         .zip(files)
         .filter_map(|(kind, file)| {
            let kept = ask(
               ProfileOp::ReadPicture,
               &format!("{{\"id\":{}}}", file?.to_json()),
            )?;
            let (mime, data) = (kept.get("mime")?.text()?, kept.get("data")?.text()?);
            Some(format!("\"{kind}\":\"data:{mime};base64,{data}\""))
         })
         .collect::<Vec<_>>();
      if !images.is_empty() {
         people.push(format!("\"{id}\":{{{}}}", images.join(",")));
      }
   }
   format!("{{{}}}", people.join(","))
}

pub async fn export() {
   match save_file(EXPORT_NAME.to_owned(), backup().into_bytes()).await {
      Ok(path) => toast(&format!("Saved to {path}")),
      Err(err) => {
         write(Level::Warn, &format!("exporting images: {err}"));
         toast(&err);
      },
   }
}

/// Has the client keep a backup's picture, and names it.
fn restored(data: &Value) -> Result<String, String> {
   const INVALID: &str = "The backup contains an invalid image URL.";
   let data = data.text().ok_or(INVALID)?;
   let encoded = data
      .strip_prefix("data:image/")
      .and_then(|rest| rest.split_once(";base64,"))
      .filter(|(kind, _)| ["png", "jpeg", "gif", "webp", "avif"].contains(kind))
      .map(|(_, encoded)| encoded)
      .ok_or(INVALID)?;
   if encoded.len() > MAX_IMAGE.div_ceil(3) * 4 {
      return Err(TOO_BIG.to_owned());
   }
   keep(&format!("{{\"data\":{}}}", encoded.to_json())).ok_or_else(|| NOT_DECODED.to_owned())
}

/// The names of the pictures in the backup `name` by the people they are for.
/// `kept` gets each one the client keeps, also when the rest can't be read.
fn read(
   name: &str,
   bytes: Vec<u8>,
   kept: &mut Vec<String>,
) -> Result<Vec<(u64, [Option<String>; 2])>, String> {
   const NO_OBJECT: &str = "The backup must be a JSON object mapping user IDs to images.";
   let backup = String::from_utf8(bytes)
      .ok()
      .and_then(|text| Value::parse(text.trim_start_matches('\u{feff}')))
      .filter(|backup| backup.kind() == Kind::Object)
      .ok_or(NO_OBJECT)?;
   let legacy = usize::from(name.to_lowercase().starts_with("edit-users-banners"));
   let mut people = Vec::new();
   for (key, entry) in backup.entries() {
      let id = ((17..=20).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_digit()))
         .then(|| key.parse::<u64>().ok())
         .flatten()
         .ok_or("The backup contains an invalid user ID.")?;
      let mut images = [None, None];
      let mut restored = |data: &Value| {
         restored(data).inspect(|name| kept.push(name.clone()))
      };
      if entry.kind() == Kind::Text {
         images[legacy] = Some(restored(&entry)?);
      } else {
         let held = ["avatar", "banner"].map(|kind| entry.get(kind));
         if held.iter().all(Option::is_none) {
            return Err("Each backup entry must contain an avatar or banner.".to_owned());
         }
         for (image, held) in images.iter_mut().zip(held) {
            *image = held.as_ref().map(&mut restored).transpose()?;
         }
      }
      people.push((id, images));
   }
   Ok(people)
}

pub async fn import() {
   let picked = match open_file("Import Images".to_owned(), vec!["json".to_owned()]).await {
      Ok(Some(picked)) => picked,
      Ok(None) => return,
      Err(err) => {
         toast(&err);
         return;
      },
   };
   let mut kept = Vec::new();
   let people = match read(&picked.name, picked.bytes, &mut kept) {
      Ok(people) => people,
      Err(err) => {
         crate::forget_unused(kept.into_iter());
         write(Level::Warn, &format!("importing images: {err}"));
         toast(&err);
         return;
      },
   };
   let count = people.len();
   crate::IMPORTED.with_borrow_mut(|imported| imported.extend(kept.iter().cloned()));
   for (id, [avatar, banner]) in people {
      let mut edit = STATE
         .with_borrow(|state| state.edits.0.get(&id).cloned())
         .unwrap_or_default();
      edit.avatar.file = avatar.or(edit.avatar.file);
      edit.banner.file = banner.or(edit.banner.file);
      crate::save(id, edit).await;
   }
   // Another import may still be saving its own.
   crate::IMPORTED.with_borrow_mut(|imported| {
      for name in &kept {
         if let Some(at) = imported.iter().position(|held| held == name) {
            imported.swap_remove(at);
         }
      }
   });
   crate::forget_unused(kept.into_iter());
   let users = if count == 1 { "user" } else { "users" };
   toast(&format!("Imported images for {count} {users}."));
}
