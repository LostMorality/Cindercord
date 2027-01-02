//! The files a scheduled message carries. They are read from this computer
//! while Discord sends the message that is held back, wait in the plugin's
//! database, and go up to Discord when the message goes out.

use base64::{
   Engine as _,
   prelude::BASE64_STANDARD,
};
use sunbird_sdk::{
   ComposerOp,
   ProfileOp,
   Surface,
};

use crate::{
   FromJson as _,
   ToJson as _,
   sunbird::plugin::{
      database::{
         self,
         Statement,
         Value as Sql,
      },
      discord_write::{
         Write,
         WriteMethod,
         send as ask_discord,
      },
      files::stage,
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
      surfaces::call,
   },
};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS files (message TEXT NOT NULL, number INTEGER NOT \
                      NULL, part INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (message, \
                      number, part))";
/// How much of a file one row holds. The host takes no value over 4 MB.
const PART: usize = 2 << 20;
/// The most the files of one message hold together, as much as Cindercord
/// puts in the message box.
const MOST: u64 = 100 << 20;
/// The most a picture shown in the chat holds.
const PICTURE: usize = 10 << 20;
/// What the original shows a picture as whose size it can't tell.
const UNKNOWN: (u32, u32) = (400, 300);

/// A file of the message being sent, as the client names it.
pub struct Sending {
   name: String,
   size: u64,
   file: String,
}

/// A file read from this computer.
pub struct Loaded {
   pub name:  String,
   pub bytes: Vec<u8>,
}

/// What the queue keeps of a file.
#[derive(Clone, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub struct Kept {
   filename: String,
   #[json(rename = "type")]
   kind:     String,
   size:     u64,
   /// The name its picture is drawn under in the chat.
   #[json(default)]
   picture:  Option<String>,
   #[json(default)]
   width:    u32,
   #[json(default)]
   height:   u32,
}

#[derive(sunbird_sdk::ToJson)]
struct Reservation {
   files: Vec<Reserved>,
}

#[derive(sunbird_sdk::ToJson)]
struct Reserved {
   id:        String,
   filename:  String,
   file_size: u64,
   is_clip:   bool,
}

#[derive(sunbird_sdk::FromJson)]
struct Slots {
   attachments: Vec<Slot>,
}

#[derive(sunbird_sdk::FromJson)]
struct Slot {
   upload_url:      String,
   upload_filename: String,
}

/// A file Discord has, as the message that carries it names it.
#[derive(sunbird_sdk::ToJson)]
pub struct Uploaded {
   id:                String,
   filename:          String,
   uploaded_filename: String,
}

/// The files of the message being sent to `channel`, `None` when one of them
/// can't be read or they hold too much.
pub fn sending(channel: u64) -> Option<Vec<Sending>> {
   let answer = call(
      Surface::Composer.name(),
      ComposerOp::SendingFiles.name(),
      &format!(r#"{{"channel":"{channel}"}}"#),
   )
   .inspect_err(|err| write(Level::Warn, &format!("the files: {}", err.name())))
   .ok()?;
   let files = Value::parse(&answer)?
      .items()
      .iter()
      .map(|file| {
         Some(Sending {
            name: file.get("name")?.text()?,
            size: file.get("size")?.unsigned()?,
            file: file.get("file")?.text()?,
         })
      })
      .collect::<Option<Vec<_>>>();
   if files.is_none() {
      write(Level::Warn, "a file is not on this computer, so it can't be kept");
   }
   files.filter(|files| files.iter().map(|file| file.size).sum::<u64>() <= MOST)
}

/// Reads `files` whole.
pub fn load(files: &[Sending]) -> Option<Vec<Loaded>> {
   files
      .iter()
      .map(|file| {
         let mut bytes = Vec::new();
         while (bytes.len() as u64) < file.size {
            let part = call(
               Surface::Composer.name(),
               ComposerOp::ReadFile.name(),
               &format!(
                  r#"{{"file":"{}","offset":{},"length":{PART}}}"#,
                  file.file,
                  bytes.len()
               ),
            )
            .inspect_err(|err| write(Level::Warn, &format!("reading a file: {}", err.name())))
            .ok()?;
            let part = BASE64_STANDARD.decode(Value::parse(&part)?.text()?).ok()?;
            if part.is_empty() {
               return None;
            }
            bytes.extend(part);
         }
         Some(Loaded {
            name: file.name.clone(),
            bytes,
         })
      })
      .collect()
}

/// Puts `files` back in the message box of `channel`.
pub async fn put_back(channel: u64, files: Vec<Loaded>) {
   for file in files {
      if let Err(err) = stage(channel, file.name, file.bytes).await {
         write(Level::Warn, &format!("a file was not put back: {err}"));
      }
   }
}

pub async fn open() {
   if let Err(err) = database::execute(SCHEMA.to_owned(), Vec::new()).await {
      write(Level::Warn, &format!("no place for files: {err}"));
   }
}

fn row(message: &str, number: usize) -> [Sql; 2] {
   [
      Sql::Text(message.to_owned()),
      Sql::Integer(i64::try_from(number).unwrap_or(i64::MAX)),
   ]
}

/// Keeps the files of message `message` until [`forget`].
pub async fn keep(message: &str, files: &[Loaded]) -> Result<Vec<Kept>, String> {
   for (number, file) in files.iter().enumerate() {
      for (part, bytes) in file.bytes.chunks(PART).enumerate() {
         let [message, number] = row(message, number);
         let part = Sql::Integer(i64::try_from(part).unwrap_or(i64::MAX));
         database::execute(
            "INSERT OR REPLACE INTO files(message, number, part, data) VALUES(?, ?, ?, ?)"
               .to_owned(),
            vec![message, number, part, Sql::Blob(bytes.to_vec())],
         )
         .await?;
      }
   }
   Ok(files.iter().map(|file| describe(message, file)).collect())
}

/// Takes the files of every message but those that `waits` tells out, and
/// `gone`'s pictures.
pub async fn forget(waits: impl Fn(&str) -> bool, gone: &[Kept]) {
   for picture in gone.iter().filter_map(|file| file.picture.as_ref()) {
      let _ = call(
         Surface::Profile.name(),
         ProfileOp::ForgetPicture.name(),
         &format!(r#"{{"id":"{picture}"}}"#),
      );
   }
   // Asked about once they are found, as more can be kept meanwhile.
   let done = async {
      let found =
         database::query("SELECT DISTINCT message FROM files".to_owned(), Vec::new()).await?;
      let old = found
         .rows
         .into_iter()
         .flatten()
         .filter(|message| matches!(message, Sql::Text(message) if !waits(message)))
         .map(|message| {
            Statement {
               sql:  "DELETE FROM files WHERE message = ?".to_owned(),
               args: vec![message],
            }
         })
         .collect::<Vec<_>>();
      if old.is_empty() {
         return Ok(());
      }
      database::transaction(old).await
   };
   if let Err(err) = done.await {
      write(Level::Warn, &format!("old files stay: {err}"));
   }
}

async fn read(message: &str, number: usize, size: u64) -> Option<Vec<u8>> {
   let mut bytes = Vec::new();
   for part in 0.. {
      let [message, number] = row(message, number);
      let found = database::query(
         "SELECT data FROM files WHERE message = ? AND number = ? AND part = ?".to_owned(),
         vec![message, number, Sql::Integer(part)],
      )
      .await
      .inspect_err(|err| write(Level::Warn, &format!("a kept file: {err}")))
      .ok()?;
      match found.rows.into_iter().next().and_then(|row| row.into_iter().next()) {
         Some(Sql::Blob(data)) => bytes.extend(data),
         _ => break,
      }
   }
   (bytes.len() as u64 == size).then_some(bytes)
}

/// Uploads the files of message `message` to `channel`. Like the original it
/// goes on without one that fails.
pub async fn upload(channel: u64, message: &str, files: &[Kept]) -> Vec<Uploaded> {
   let mut uploaded = Vec::new();
   for (number, file) in files.iter().enumerate() {
      match upload_one(channel, message, number, file).await {
         Ok(uploaded_filename) => {
            uploaded.push(Uploaded {
               id: number.to_string(),
               filename: file.filename.clone(),
               uploaded_filename,
            });
         },
         Err(why) => write(Level::Warn, &format!("a file was left out: {why}")),
      }
   }
   uploaded
}

async fn upload_one(
   channel: u64,
   message: &str,
   number: usize,
   file: &Kept,
) -> Result<String, String> {
   let bytes = read(message, number, file.size)
      .await
      .ok_or("it was not kept whole")?;
   let reservation = Reservation {
      files: vec![Reserved {
         id:        "0".to_owned(),
         filename:  file.filename.clone(),
         file_size: file.size,
         is_clip:   false,
      }],
   };
   let answer = ask_discord(Write {
      method: WriteMethod::Post,
      path:   format!("/channels/{channel}/attachments"),
      body:   Some(reservation.to_json()),
   })
   .await
   .map_err(|err| err.name().to_owned())?;
   if !(200..300).contains(&answer.status) {
      return Err(format!("HTTP {}", answer.status));
   }
   let slot = Slots::parse(&answer.body)
      .and_then(|slots| slots.attachments.into_iter().next())
      .ok_or("no place to upload it to")?;
   let put = fetch(Request {
      method:  Method::Put,
      url:     slot.upload_url,
      headers: vec![("Content-Type".to_owned(), file.kind.clone())],
      body:    Some(bytes),
   })
   .await;
   // The error can quote the address, which lets anyone write to it.
   if put.is_ok_and(|answer| (200..300).contains(&answer.status)) {
      Ok(slot.upload_filename)
   } else {
      Err("the upload failed".to_owned())
   }
}

/// What the client makes of the file's type, from its first bytes or its name.
fn kind(name: &str, bytes: &[u8]) -> &'static str {
   let starts = |with: &[u8]| bytes.starts_with(with);
   if starts(b"\x89PNG\r\n\x1a\n") {
      return "image/png";
   }
   if starts(&[0xFF, 0xD8, 0xFF]) {
      return "image/jpeg";
   }
   if starts(b"GIF87a") || starts(b"GIF89a") {
      return "image/gif";
   }
   if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
      return "image/webp";
   }
   if matches!(bytes.get(4..12), Some(b"ftypavif" | b"ftypavis")) {
      return "image/avif";
   }
   let end = name.rsplit_once('.').map_or("", |(_, end)| end).to_ascii_lowercase();
   match end.as_str() {
      "mp4" | "m4v" => "video/mp4",
      "webm" => "video/webm",
      "mov" => "video/quicktime",
      "mp3" => "audio/mpeg",
      "ogg" | "oga" | "opus" => "audio/ogg",
      "wav" => "audio/wav",
      "flac" => "audio/flac",
      "m4a" => "audio/mp4",
      "txt" | "log" => "text/plain",
      "json" => "application/json",
      "pdf" => "application/pdf",
      "zip" => "application/zip",
      _ => "application/octet-stream",
   }
}

/// A picture's width and height, from its header.
fn measure(kind: &str, bytes: &[u8]) -> Option<(u32, u32)> {
   let byte = |at: usize| bytes.get(at).copied().map(u32::from);
   let small = |at: usize| Some(byte(at)? | byte(at + 1)? << 8);
   let large = |at: usize| Some(byte(at)? << 8 | byte(at + 1)?);
   let size = match kind {
      "image/png" => (large(16)? << 16 | large(18)?, large(20)? << 16 | large(22)?),
      "image/gif" => (small(6)?, small(8)?),
      "image/webp" => {
         match bytes.get(12..16)? {
            b"VP8X" => {
               let side = |at: usize| Some((small(at)? | byte(at + 2)? << 16) + 1);
               (side(24)?, side(27)?)
            },
            b"VP8L" => {
               let packed = small(21)? | small(23)? << 16;
               ((packed & 0x3FFF) + 1, (packed >> 14 & 0x3FFF) + 1)
            },
            _ => (small(26)? & 0x3FFF, small(28)? & 0x3FFF),
         }
      },
      "image/jpeg" => {
         let mut at = 2;
         loop {
            if byte(at)? != 0xFF {
               return None;
            }
            let mark = byte(at + 1)?;
            // The frame headers, without the tables numbered among them.
            if (0xC0..=0xCF).contains(&mark) && ![0xC4, 0xC8, 0xCC].contains(&mark) {
               break (large(at + 7)?, large(at + 5)?);
            }
            at += 2 + usize::try_from(large(at + 2)?).ok()?;
         }
      },
      _ => return None,
   };
   (size.0 > 0 && size.1 > 0).then_some(size)
}

/// `bytes` with `message` after the picture, which no reader minds, so
/// forgetting this one leaves the same picture kept for something else.
fn marked(message: &str, kind: &str, bytes: &[u8]) -> Vec<u8> {
   let mut out = bytes.to_vec();
   if kind == "image/avif" {
      let length = u32::try_from(message.len() + 8).unwrap_or(8);
      out.extend(length.to_be_bytes());
      out.extend(b"free");
   }
   out.extend(message.as_bytes());
   out
}

fn describe(message: &str, file: &Loaded) -> Kept {
   let kind = kind(&file.name, &file.bytes);
   let picture = (kind.starts_with("image/") && file.bytes.len() + message.len() + 8 <= PICTURE)
      .then(|| {
         let data = BASE64_STANDARD.encode(marked(message, kind, &file.bytes));
         let answer = call(
            Surface::Profile.name(),
            ProfileOp::Picture.name(),
            &format!(r#"{{"data":"{data}"}}"#),
         )
         .inspect_err(|err| write(Level::Info, &format!("no picture: {}", err.name())))
         .ok()?;
         Value::parse(&answer)?.get("id")?.text()
      })
      .flatten();
   let (width, height) = if picture.is_some() {
      measure(kind, &file.bytes).unwrap_or(UNKNOWN)
   } else {
      (0, 0)
   };
   Kept {
      filename: file.name.clone(),
      kind: kind.to_owned(),
      size: file.bytes.len() as u64,
      picture,
      width,
      height,
   }
}

/// `files` as the attachments of a message in the chat. The client asks for
/// a picture where a person's avatar would be, and gets the kept one.
pub fn shown(files: &[Kept]) -> String {
   let files = files
      .iter()
      .enumerate()
      .map(|(number, file)| {
         let picture = file.picture.as_ref().map(|picture| {
            let end = if picture.starts_with("a_") { "gif" } else { "png" };
            let url = format!("https://cdn.discordapp.com/avatars/0/{picture}.{end}");
            format!(
               r#","url":"{url}","proxy_url":"{url}","width":{},"height":{}"#,
               file.width, file.height
            )
         });
         // A place in the list can't stand in for an id, which is never 0.
         let id = number + 1;
         format!(
            r#"{{"id":"{id}","filename":{},"size":{},"content_type":"{}"{}}}"#,
            file.filename.to_json(),
            file.size,
            file.kind,
            picture.unwrap_or_else(|| {
               let url = format!("https://cdn.discordapp.com/attachments/0/{id}/file");
               format!(r#","url":"{url}","proxy_url":"{url}""#)
            })
         )
      })
      .collect::<Vec<_>>();
   format!("[{}]", files.join(","))
}
