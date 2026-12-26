//! Opens DMs and sends the Send DM page's message.

use crate::{
   ToJson as _,
   data::{
      dm,
      unsigned,
   },
   sunbird::plugin::{
      discord_write::{
         Write,
         WriteMethod,
         send,
      },
      files::PickedFile,
      host::current_user,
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

#[derive(sunbird_sdk::ToJson)]
struct Reserved {
   filename:  String,
   file_size: u64,
   id:        String,
}

#[derive(sunbird_sdk::ToJson)]
struct Reservation {
   files: Vec<Reserved>,
}

#[derive(sunbird_sdk::ToJson)]
struct Attachment {
   id:                String,
   filename:          String,
   uploaded_filename: String,
}

#[derive(sunbird_sdk::ToJson)]
struct Message {
   content:     String,
   #[json(skip_if_none)]
   attachments: Option<Vec<Attachment>>,
}

async fn post(path: String, body: String) -> Option<Value> {
   let answer = send(Write {
      method: WriteMethod::Post,
      path,
      body: Some(body),
   })
   .await;
   match answer {
      Ok(answer) if (200..300).contains(&answer.status) => Value::parse(&answer.body),
      Ok(answer) => {
         write(
            Level::Warn,
            &format!("Discord answered HTTP {}", answer.status),
         );
         None
      },
      Err(err) => {
         write(Level::Warn, &format!("asking Discord: {}", err.name()));
         None
      },
   }
}

/// The DM with `user`, opened when there is none yet.
pub async fn dm_with(user: u64) -> Option<u64> {
   if let Some(open) = dm(user).await {
      return Some(open);
   }
   let body = format!(r#"{{"recipients":["{user}"]}}"#);
   unsigned(&post("/users/@me/channels".to_owned(), body).await?, "id")
}

/// The slot of each of `count` files, by the ids they were asked for with, or
/// in order where the answer has none. `None` when a file has no slot of its
/// own.
fn paired(slots: &[Value], count: usize) -> Option<Vec<&Value>> {
   if slots.len() != count {
      return None;
   }
   if slots.iter().all(|slot| unsigned(slot, "id").is_none()) {
      return Some(slots.iter().collect());
   }
   (0_u64..)
      .take(count)
      .map(|id| slots.iter().find(|slot| unsigned(slot, "id") == Some(id)))
      .collect()
}

async fn upload(channel: u64, files: &[PickedFile]) -> Option<Vec<Attachment>> {
   let reservation = Reservation {
      files: (0..)
         .zip(files)
         .map(|(id, file): (u32, _)| {
            Reserved {
               filename:  file.name.clone(),
               file_size: file.bytes.len() as u64,
               id:        id.to_string(),
            }
         })
         .collect(),
   };
   let slots = post(
      format!("/channels/{channel}/attachments"),
      reservation.to_json(),
   )
   .await?
   .get("attachments")?
   .items();
   let Some(slots) = paired(&slots, files.len()) else {
      write(Level::Warn, "not every file got a place to upload to");
      return None;
   };
   let mut attachments = Vec::new();
   for (index, (file, slot)) in files.iter().zip(slots).enumerate() {
      let put = fetch(Request {
         method:  Method::Put,
         url:     slot.get("upload_url")?.text()?,
         headers: Vec::new(),
         body:    Some(file.bytes.clone()),
      })
      .await;
      // An error could quote the address, which lets anyone write to it.
      if !put.is_ok_and(|answer| (200..300).contains(&answer.status)) {
         write(Level::Warn, "an upload failed");
         return None;
      }
      attachments.push(Attachment {
         id:                index.to_string(),
         filename:          file.name.clone(),
         uploaded_filename: slot.get("upload_filename")?.text()?,
      });
   }
   Some(attachments)
}

/// Sends `content` and `files` to `user`, else says what went wrong.
pub async fn send_dm(user: u64, content: &str, files: &[PickedFile]) -> Result<(), &'static str> {
   const FAILED: &str = "Something went wrong.";
   let me = current_user();
   let channel = dm_with(user)
      .await
      .ok_or("Unable to open a DM with that user.")?;
   let attachments = if files.is_empty() {
      None
   } else {
      Some(upload(channel, files).await.ok_or(FAILED)?)
   };
   // Requests go out as whichever account is in front.
   if current_user() != me {
      return Err(FAILED);
   }
   let message = Message {
      content: content.trim().to_owned(),
      attachments,
   };
   post(format!("/channels/{channel}/messages"), message.to_json())
      .await
      .map(drop)
      .ok_or(FAILED)
}
