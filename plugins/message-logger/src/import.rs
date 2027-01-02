//! Reading a file of exported logs: this plugin's own, or one the original
//! wrote.

use crate::{
   AttachmentData,
   CHANGES_LIMIT,
   Change,
   Entry,
   ToJson as _,
   UNUSED_AUTHOR_FIELDS,
   UNUSED_FIELDS,
   rows::sent,
   still_gone,
   sunbird::plugin::json::{
      Kind,
      Value,
   },
};

const DAY: u64 = 86_400_000;

/// `ms` as `2026-12-23T10:55:00.000Z`.
pub fn iso(ms: u64) -> String {
   // Days since 1970 to a civil date, after Howard Hinnant's `civil_from_days`.
   let z = ms / DAY + 719_468;
   let (era, doe) = (z / 146_097, z % 146_097);
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + u64::from(month <= 2);
   let of_day = ms % DAY;
   format!(
      "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
      of_day / 3_600_000,
      of_day / 60_000 % 60,
      of_day / 1000 % 60,
      of_day % 1000
   )
}

/// The time an ISO 8601 `text` names, in milliseconds.
pub fn time(text: &str) -> Option<u64> {
   let (date, rest) = text.split_once('T')?;
   let mut date = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
   let (year, month, day) = (date.next()??, date.next()??, date.next()??);
   let (clock, offset) = match rest.find(['Z', 'z', '+', '-']) {
      Some(at) => rest.split_at(at),
      None => (rest, "Z"),
   };
   let mut clock = clock.splitn(3, ':');
   let hour: i64 = clock.next()?.parse().ok()?;
   let minute: i64 = clock.next()?.parse().ok()?;
   let seconds: f64 = clock.next().unwrap_or("0").parse().ok()?;
   let ahead = match offset.split_at_checked(1)? {
      ("Z" | "z", _) => 0,
      (sign, offset) => {
         let (hours, minutes) = offset.split_once(':').unwrap_or((offset, "0"));
         let (hours, minutes): (i64, i64) = (hours.parse().ok()?, minutes.parse().ok()?);
         if !(0..=24).contains(&hours) || !(0..=59).contains(&minutes) {
            return None;
         }
         let ahead = hours * 60 + minutes;
         if sign == "-" { -ahead } else { ahead }
      },
   };
   // Bounded before the arithmetic, since the file can say anything.
   if !(1970..=9999).contains(&year)
      || !(1..=12).contains(&month)
      || !(1..=31).contains(&day)
      || !(0..=24).contains(&hour)
      || !(0..=60).contains(&minute)
      || !(0.0..=61.0).contains(&seconds)
      || ahead.abs() > 1440
   {
      return None;
   }
   let year = if month <= 2 { year - 1 } else { year };
   let era = year / 400;
   let yoe = year - era * 400;
   let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
   let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
   let minutes = days * 1440 + hour * 60 + minute - ahead;
   u64::try_from(minutes * 60_000 + (seconds * 1000.0) as i64).ok()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text()
}

fn id(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn list(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|list| list.items()).unwrap_or_default()
}

/// Gives `value`'s `old` field Discord's own name for it.
fn rename(value: &Value, old: &str, new: &str) {
   if let Some(found) = value.get(old) {
      if value
         .get(new)
         .is_none_or(|known| known.kind() == Kind::Null)
      {
         value.set(new, &found.to_text());
      }
      value.remove(old);
   }
}

/// The original's copy of a message, its records' names turned back into the
/// ones Discord sends.
fn restored(message: &Value) -> Option<Value> {
   let copy = Value::parse(&message.to_text())?;
   if copy.get("attachments").is_some() {
      let attachments = list(&copy, "attachments");
      for attachment in &attachments {
         attachment.remove("deleted");
      }
      copy.set("attachments", &attachments.to_json());
   }
   for (old, new) in [
      ("editedTimestamp", "edited_timestamp"),
      ("mentionEveryone", "mention_everyone"),
      ("stickerItems", "sticker_items"),
      ("messageReference", "message_reference"),
      ("webhookId", "webhook_id"),
   ] {
      rename(&copy, old, new);
   }
   if let Some(author) = copy.get("author") {
      rename(&author, "globalName", "global_name");
      copy.set("author", &author.to_text());
   }
   for own in [
      "editHistory",
      "deleted",
      "deletedTimestamp",
      "guildId",
      "ghostPinged",
      "ourCache",
      "diffViewDisabled",
   ] {
      copy.remove(own);
   }
   let unused: Vec<String> = UNUSED_FIELDS
      .iter()
      .chain(&UNUSED_AUTHOR_FIELDS)
      .map(|&key| key.to_owned())
      .collect();
   copy.remove_deep(&unused, None);
   Some(copy)
}

fn files(list: &[Value]) -> Vec<AttachmentData> {
   list
      .iter()
      .filter_map(|file| {
         Some(AttachmentData {
            id:       id(file, "id")?,
            filename: text(file, "filename").unwrap_or_default(),
         })
      })
      .collect()
}

/// One record of an export, or `None` for one without a message or anything
/// logged about it.
fn entry(record: &Value) -> Option<(u64, Entry)> {
   let message = record
      .get("message")
      .filter(|message| message.kind() == Kind::Object);
   let field = |own: &str, theirs: &str| id(record, own).or_else(|| id(message.as_ref()?, theirs));
   let message_id = field("message_id", "id")?;
   let own = record.get("edit_history").is_some();
   let mut changes: Vec<Change> = if own {
      list(record, "edit_history")
         .iter()
         .filter_map(|change| {
            Some(Change {
               text:    text(change, "content")?,
               removed: change
                  .get("removed")
                  .and_then(|on| on.boolean())
                  .unwrap_or(false),
               at:      id(change, "at").filter(|at| *at > 0)?,
            })
         })
         .collect()
   } else {
      list(message.as_ref()?, "editHistory")
         .iter()
         .filter_map(|change| {
            Some(Change {
               text:    text(change, "content")?,
               removed: false,
               at:      text(change, "timestamp").as_deref().and_then(time)?,
            })
         })
         .collect()
   };
   if changes.len() > CHANGES_LIMIT {
      changes.drain(..changes.len() - CHANGES_LIMIT);
   }
   let deleted_at = if own {
      id(record, "deleted_at")
   } else {
      let message = message.as_ref()?;
      let gone = message
         .get("deleted")
         .and_then(|on| on.boolean())
         .unwrap_or(false)
         || matches!(
            text(record, "status").as_deref(),
            Some("DELETED" | "GHOST_PINGED")
         );
      let at = text(message, "deletedTimestamp").as_deref().and_then(time);
      gone.then(|| at.unwrap_or_else(|| sent(message_id)))
   };
   if deleted_at.is_none() && changes.is_empty() {
      return None;
   }
   let author = message.as_ref().and_then(|message| message.get("author"));
   let copy = message.as_ref().and_then(restored).filter(|copy| {
      text(copy, "timestamp").is_some() && author.as_ref().is_some_and(|by| id(by, "id").is_some())
   });
   let attachments = if own {
      files(&list(record, "removed_attachments"))
   } else {
      message
         .as_ref()
         .map(|message| files(&list(message, "attachments")))
         .unwrap_or_default()
   };
   // The original marks those an edit took off in the message.
   let gone = message
      .as_ref()
      .map(|message| list(message, "attachments"))
      .unwrap_or_default()
      .iter()
      .filter(|file| file.get("deleted").and_then(|on| on.boolean()) == Some(true))
      .filter_map(|file| id(file, "id"))
      .collect::<Vec<_>>();
   let guild = id(record, "guild_id").or_else(|| {
      let message = message.as_ref()?;
      id(message, "guildId").or_else(|| id(message, "guild_id"))
   });
   Some((message_id, Entry {
      content: text(record, "content")
         .or_else(|| text(message.as_ref()?, "content"))
         .unwrap_or_default(),
      gone: still_gone(&gone, &attachments),
      attachments,
      changes,
      deleted_at,
      silent_at: None,
      channel: field("channel_id", "channel_id"),
      guild,
      author: id(record, "author_id").or_else(|| id(author.as_ref()?, "id")),
      bot: author
         .as_ref()
         .and_then(|author| author.get("bot")?.boolean()),
      message: copy.map(|copy| copy.to_text()),
   }))
}

/// Every log in `file`: a list under `messages`, or the original's older files,
/// which name each record by its message.
pub fn read(file: &Value) -> Vec<(u64, Entry)> {
   let records = match file
      .get("messages")
      .filter(|list| list.kind() == Kind::Array)
   {
      Some(list) => list.items(),
      None if file.kind() == Kind::Array => file.items(),
      None => {
         file
            .entries()
            .into_iter()
            .map(|(_, record)| record)
            .collect()
      },
   };
   records.iter().filter_map(entry).collect()
}
