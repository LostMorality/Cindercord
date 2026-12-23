//! Copies of deleted attachments, kept beside the saved history, since Discord
//! drops the originals soon after the message goes.

use std::collections::{
   HashMap,
   HashSet,
};

use crate::{
   Options,
   history,
   sunbird::plugin::{
      database::{
         self,
         Statement,
         Value as Cell,
      },
      files::show_picture,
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
   },
};

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS pictures (
   id TEXT NOT NULL, part INTEGER NOT NULL, message TEXT NOT NULL, data BLOB NOT NULL,
   PRIMARY KEY(id,part)
) WITHOUT ROWID";
/// Drops the copies whose message is in nobody's saved history any more.
pub const ORPHANS: &str = "DELETE FROM pictures WHERE message NOT IN (SELECT id FROM history)";
/// A file is kept in parts, under the host's limit on one value.
const PART: usize = 2 << 20;
/// The largest picture the host draws from memory.
const DRAWN: usize = 16 << 20;
/// How much of the host's room for pictures the logs take at once.
pub const ROOM: usize = 96 << 20;

fn key(id: u64) -> Cell {
   Cell::Text(format!("{id:020}"))
}

/// The ending of `name`, without its dot.
fn ending(name: &str) -> Option<String> {
   let (_, ending) = name.rsplit_once('.')?;
   let plain = !ending.is_empty() && ending.chars().all(|c| c.is_ascii_alphanumeric());
   plain.then(|| ending.to_lowercase())
}

/// Whether the settings want `file` kept, by its size and its name's ending.
fn wanted(options: &Options, file: &Value) -> bool {
   let limit = options.attachment_limit * 1024.0 * 1024.0;
   let size = file
      .get("size")
      .and_then(|size| size.number())
      .unwrap_or(0.0);
   if size > limit {
      return false;
   }
   let mut endings = options
      .attachment_endings
      .split(',')
      .map(|ending| ending.trim().trim_start_matches('.').to_lowercase())
      .filter(|ending| !ending.is_empty())
      .peekable();
   if endings.peek().is_none() {
      return true;
   }
   let text = |key: &str| file.get(key).and_then(|value| value.text());
   let own = text("filename").and_then(|name| ending(&name)).or_else(|| {
      let kind = text("content_type")?;
      Some(
         kind
            .split_once('/')?
            .1
            .split(';')
            .next()?
            .trim()
            .to_lowercase(),
      )
   });
   own.is_some_and(|own| endings.any(|ending| ending == own))
}

async fn download(url: String) -> Result<Vec<u8>, String> {
   let request = Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   };
   let response = fetch(request).await.map_err(|err| format!("{err:?}"))?;
   if response.status != 200 {
      return Err(format!("status {}", response.status));
   }
   Ok(response.body)
}

/// Keeps the attachments of deleted message `id`, whose saved copy is
/// `message`.
pub async fn keep(id: u64, message: &str) {
   let options = Options::load();
   if !options.save_images || !history::on() {
      return;
   }
   let files = Value::parse(message)
      .and_then(|message| message.get("attachments"))
      .map(|files| files.items())
      .unwrap_or_default();
   let generation = history::generation();
   for file in files.iter().filter(|file| wanted(&options, file)) {
      let Some(file_id) = file.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      let text = |key: &str| file.get(key).and_then(|value| value.text());
      // Discord's proxy keeps a file longest, but turns down one whose type
      // names a charset.
      let proxied = text("content_type").is_none_or(|kind| !kind.contains(';'));
      let links = if proxied {
         ["proxy_url", "url"]
      } else {
         ["url", "proxy_url"]
      };
      let mut failed = "no link".to_owned();
      let mut bytes = None;
      for link in links.into_iter().filter_map(text) {
         match download(link).await {
            Ok(found) => {
               bytes = Some(found);
               break;
            },
            Err(err) => failed = err,
         }
      }
      let Some(bytes) = bytes else {
         write(
            Level::Warn,
            &format!("keeping attachment {file_id}: {failed}"),
         );
         continue;
      };
      // A copy from before may have had more parts.
      let stale = Statement {
         sql:  "DELETE FROM pictures WHERE id=?".to_owned(),
         args: vec![key(file_id)],
      };
      let parts = std::iter::once(stale)
         .chain((0i64..).zip(bytes.chunks(PART)).map(|(part, data)| {
            Statement {
               sql:  "INSERT INTO pictures(id,part,message,data) VALUES(?,?,?,?)".to_owned(),
               args: vec![
                  key(file_id),
                  Cell::Integer(part),
                  key(id),
                  Cell::Blob(data.to_vec()),
               ],
            }
         }))
         .collect();
      // Cleared while it was downloading.
      if history::generation() != generation {
         match history::holds(id).await {
            Ok(true) => {},
            Ok(false) => return,
            Err(err) => {
               write(Level::Warn, &format!("keeping attachment {file_id}: {err}"));
               return;
            },
         }
      }
      if let Err(err) = database::transaction(parts).await {
         write(Level::Warn, &format!("saving attachment {file_id}: {err}"));
      }
   }
}

/// The attachments there are copies of.
pub async fn kept() -> HashSet<u64> {
   let query = "SELECT DISTINCT id FROM pictures".to_owned();
   let found = match database::query(query, Vec::new()).await {
      Ok(found) => found,
      Err(err) => {
         write(Level::Warn, &format!("listing the kept attachments: {err}"));
         return HashSet::new();
      },
   };
   found
      .rows
      .iter()
      .filter_map(|row| {
         match row.first() {
            Some(Cell::Text(id)) => id.parse().ok(),
            _ => None,
         }
      })
      .collect()
}

/// How many bytes the copy of `id` has.
async fn size(id: u64) -> Result<usize, String> {
   let query = "SELECT SUM(length(data)) FROM pictures WHERE id=?".to_owned();
   let found = database::query(query, vec![key(id)]).await?;
   Ok(match found.rows.first().and_then(|row| row.first()) {
      Some(Cell::Integer(size)) => usize::try_from(*size).unwrap_or(usize::MAX),
      _ => 0,
   })
}

async fn read(id: u64) -> Result<Option<Vec<u8>>, String> {
   let mut bytes = Vec::new();
   for part in 0i64.. {
      let query = "SELECT data FROM pictures WHERE id=? AND part=?".to_owned();
      let found = database::query(query, vec![key(id), Cell::Integer(part)]).await?;
      let Some(Cell::Blob(data)) = found
         .rows
         .into_iter()
         .next()
         .and_then(|row| row.into_iter().next())
      else {
         break;
      };
      bytes.extend(data);
      if bytes.len() > DRAWN {
         return Ok(None);
      }
   }
   Ok((!bytes.is_empty()).then_some(bytes))
}

/// Links the logs draw the copies of `ids` from, but for the ones that are no
/// picture, and the ones that couldn't be read now but may be later. `room` is
/// how many bytes the open logs may still draw, and loses what these take.
pub async fn shown(ids: Vec<u64>, room: &mut usize) -> (HashMap<u64, String>, HashSet<u64>) {
   let mut links = HashMap::new();
   let mut unread = HashSet::new();
   for id in ids {
      // Read whole only when it can still be drawn.
      let found = match size(id).await {
         Ok(size) if size > *room => continue,
         Ok(_) => read(id).await,
         Err(err) => Err(err),
      };
      let bytes = match found {
         Ok(Some(bytes)) => bytes,
         Ok(None) => continue,
         Err(err) => {
            write(Level::Warn, &format!("reading attachment {id}: {err}"));
            unread.insert(id);
            continue;
         },
      };
      let Some(left) = room.checked_sub(bytes.len()) else {
         continue;
      };
      match show_picture(&bytes) {
         Ok(link) => {
            *room = left;
            links.insert(id, link);
         },
         Err(err) => write(Level::Info, &format!("attachment {id} isn't drawn: {err}")),
      }
   }
   (links, unread)
}
