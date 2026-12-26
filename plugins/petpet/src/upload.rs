//! The finished GIF shown before it is sent, and its upload, where the message
//! box can't be given it.

use crate::{
   FromJson,
   Hook,
   ToJson,
   sunbird::plugin::{
      discord_write::{
         Write,
         WriteMethod,
         send as write_to_discord,
      },
      files::show_picture,
      host::current_user,
      http::{
         Method,
         Request,
         fetch,
      },
      json::Value,
      ui::{
         Align,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Image,
         Mounted,
         Node,
         Space,
         Stack,
         UiError,
         open_dialog,
      },
   },
};

pub const SWITCHED: &str = "You switched accounts, so the gif was not sent.";
pub const NAME: &str = "petpet.gif";
/// The widest the GIF is shown.
const WIDEST: u32 = 400;

pub struct Prompt {
   gif:     Vec<u8>,
   account: Option<u64>,
   channel: u64,
   _root:   Node,
   _footer: Node,
   _dialog: Mounted,
}

impl Prompt {
   pub fn open(
      gif: Vec<u8>,
      account: Option<u64>,
      channel: u64,
      resolution: u16,
   ) -> Result<Self, UiError> {
      let stack = |gap| {
         Stack {
            gap,
            align: Align::Center,
            wrap: false,
         }
      };
      let root = Node::create(Hook::Dialog.into(), &Component::Column(stack(Space::None)))?;
      // Where the picture can't be shown, the title still names the file.
      if let Ok(url) = show_picture(&gif) {
         let side = u32::from(resolution).min(WIDEST);
         let picture = Component::Image(Image {
            url,
            width: side,
            height: side,
         });
         root.insert(&Node::create(Hook::Dialog.into(), &picture)?, None);
      }
      let footer = Node::create(Hook::Dialog.into(), &Component::Row(stack(Space::Sm)))?;
      for (hook, label, style) in [
         (Hook::Cancel, "Cancel", ButtonStyle::Secondary),
         (Hook::Send, "Send", ButtonStyle::Primary),
      ] {
         let button = Component::Button(Button {
            label: label.to_owned(),
            icon: None,
            style,
            active: false,
            disabled: false,
         });
         footer.insert(&Node::create(hook.into(), &button)?, None);
      }
      let dialog = open_dialog(
         &Dialog {
            title:    NAME.to_owned(),
            subtitle: None,
            size:     DialogSize::Small,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         gif,
         account,
         channel,
         _root: root,
         _footer: footer,
         _dialog: dialog,
      })
   }

   /// Closes it and gives back the account that asked, the channel and the GIF.
   pub fn close(self) -> (Option<u64>, u64, Vec<u8>) {
      (self.account, self.channel, self.gif)
   }
}

#[derive(sunbird_sdk::ToJson)]
struct Reservation {
   files: Vec<Reserved>,
}

#[derive(sunbird_sdk::ToJson)]
struct Reserved {
   id:        String,
   filename:  String,
   file_size: usize,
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

#[derive(sunbird_sdk::ToJson)]
struct Message {
   content:     String,
   attachments: Vec<Attached>,
}

#[derive(sunbird_sdk::ToJson)]
struct Attached {
   id:                String,
   filename:          String,
   uploaded_filename: String,
}

async fn post(path: String, body: String) -> Result<String, String> {
   let answer = write_to_discord(Write {
      method: WriteMethod::Post,
      path,
      body: Some(body),
   })
   .await
   .map_err(|_| "Could not reach Discord.".to_owned())?;
   if (200..300).contains(&answer.status) {
      return Ok(answer.body);
   }
   let why = Value::parse(&answer.body).and_then(|refusal| refusal.get("message")?.text());
   Err(why.unwrap_or_else(|| format!("Discord refused the gif ({}).", answer.status)))
}

pub async fn send(account: Option<u64>, channel: u64, gif: Vec<u8>) -> Result<(), String> {
   // Requests go out as the account in front.
   if current_user() != account {
      return Err(SWITCHED.to_owned());
   }
   let reservation = Reservation {
      files: vec![Reserved {
         id:        "0".to_owned(),
         filename:  NAME.to_owned(),
         file_size: gif.len(),
         is_clip:   false,
      }],
   };
   let answer = post(
      format!("/channels/{channel}/attachments"),
      reservation.to_json(),
   )
   .await?;
   let slot = Slots::parse(&answer)
      .and_then(|slots| slots.attachments.into_iter().next())
      .ok_or("Discord gave no place to upload the gif to.")?;
   let put = fetch(Request {
      method:  Method::Put,
      url:     slot.upload_url,
      headers: vec![("Content-Type".to_owned(), "image/gif".to_owned())],
      body:    Some(gif),
   })
   .await;
   // The error can quote the address, which lets anyone write to it.
   if !put.is_ok_and(|answer| (200..300).contains(&answer.status)) {
      return Err("The upload failed.".to_owned());
   }
   if current_user() != account {
      return Err(SWITCHED.to_owned());
   }
   let message = Message {
      content:     String::new(),
      attachments: vec![Attached {
         id:                "0".to_owned(),
         filename:          NAME.to_owned(),
         uploaded_filename: slot.upload_filename,
      }],
   };
   post(format!("/channels/{channel}/messages"), message.to_json())
      .await
      .map(drop)
}
