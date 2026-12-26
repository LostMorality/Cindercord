use crate::{
   ToJson as _,
   sunbird::plugin::{
      discord::Response,
      discord_write::{
         Write,
         WriteMethod,
         send,
      },
      host::current_user,
      http::{
         Method,
         Request,
         fetch,
      },
      json::Value,
   },
};

/// A quote on its way out.
pub struct File {
   pub name:  String,
   pub mime:  &'static str,
   pub bytes: Vec<u8>,
}

#[derive(sunbird_sdk::ToJson)]
struct Reservation<'a> {
   files: Vec<Reserved<'a>>,
}

#[derive(sunbird_sdk::ToJson)]
struct Reserved<'a> {
   id:                    &'a str,
   filename:              &'a str,
   file_size:             usize,
   original_content_type: &'a str,
}

#[derive(sunbird_sdk::ToJson)]
struct Message<'a> {
   content:     &'a str,
   attachments: Vec<Attached<'a>>,
}

#[derive(sunbird_sdk::ToJson)]
struct Attached<'a> {
   id:                &'a str,
   filename:          &'a str,
   uploaded_filename: &'a str,
}

/// Discord's answer when it took the request, else why it didn't.
fn accepted(response: Response) -> Result<String, String> {
   if (200..300).contains(&response.status) {
      return Ok(response.body);
   }
   let why = Value::parse(&response.body)
      .and_then(|refusal| refusal.get("message")?.text())
      .unwrap_or_else(|| format!("HTTP {}", response.status));
   Err(why)
}

async fn post(path: String, body: String) -> Result<String, String> {
   send(Write {
      method: WriteMethod::Post,
      path,
      body: Some(body),
   })
   .await
   .map_err(|_| "Discord could not be reached".to_owned())
   .and_then(accepted)
}

/// Uploads `file` and posts it in `channel`.
pub async fn post_file(file: File, channel: u64) -> Result<(), String> {
   let me = current_user();
   let reservation = Reservation {
      files: vec![Reserved {
         id:                    "0",
         filename:              &file.name,
         file_size:             file.bytes.len(),
         original_content_type: file.mime,
      }],
   };
   let slots = post(
      format!("/channels/{channel}/attachments"),
      reservation.to_json(),
   )
   .await?;
   let slot = Value::parse(&slots)
      .and_then(|slots| slots.get("attachments")?.items().into_iter().next())
      .ok_or("Discord gave it no place to upload to")?;
   let text = |key: &str| slot.get(key).and_then(|value| value.text());
   let (Some(url), Some(uploaded)) = (text("upload_url"), text("upload_filename")) else {
      return Err("Discord gave it no place to upload to".to_owned());
   };
   // An error quotes the address, which lets anyone write to it.
   let put = fetch(Request {
      method: Method::Put,
      url,
      headers: vec![("Content-Type".to_owned(), file.mime.to_owned())],
      body: Some(file.bytes),
   })
   .await
   .map_err(|_| "the upload failed".to_owned())?;
   if !(200..300).contains(&put.status) {
      return Err(format!("the upload failed (HTTP {})", put.status));
   }
   // Requests go out as whichever account is in front.
   if current_user() != me {
      return Err("you switched accounts during the upload".to_owned());
   }
   let message = Message {
      content:     "",
      attachments: vec![Attached {
         id:                "0",
         filename:          &file.name,
         uploaded_filename: &uploaded,
      }],
   };
   post(format!("/channels/{channel}/messages"), message.to_json())
      .await
      .map(drop)
}
