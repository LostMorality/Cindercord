use std::cell::RefCell;

use exports::sunbird::plugin::discord_write_handler;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::intercept_requests,
   entities::{
      Attachment,
      Body,
   },
   log::{
      Level,
      write,
   },
};
use sunbird_sdk::Api;

/// Each odd extension and the supported one Discord previews it as.
const EXTENSIONS: &[(&str, &str)] = &[
   ("ogv", "ogg"),
   ("oga", "ogg"),
   ("ogx", "ogg"),
   ("ogm", "ogg"),
   ("spx", "ogg"),
   ("aac", "ogg"),
   ("wma", "ogg"),
   ("jpe", "jpg"),
   ("jif", "jpg"),
   ("jfi", "jpg"),
   ("pjpeg", "jpg"),
   ("pjp", "jpg"),
   ("bmp", "jpg"),
   ("tiff", "jpg"),
   ("tif", "jpg"),
   ("svgz", "svg"),
   ("ai", "svg"),
   ("eps", "svg"),
   ("m4v", "mp4"),
   ("m4r", "mp4"),
   ("m4p", "mp4"),
   ("avi", "mp4"),
   ("mkv", "mp4"),
   ("wmv", "mp4"),
   ("flv", "mp4"),
   ("3gp", "mp4"),
   ("m4b", "m4a"),
   ("aiff", "m4a"),
   ("movie", "mov"),
   ("qt", "mov"),
   ("asf", "mov"),
   ("rm", "mov"),
   ("rmvb", "mov"),
   ("ico", "png"),
   ("cur", "png"),
];

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Upload,
   Message,
   Edit,
}

thread_local! {
   static HOOKS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
}

/// `filename` with a supported extension, or none when it needs no change. Names ending in
/// `.tar.<ext>` keep their double extension, as Equicord's version does.
fn fixed(filename: &str) -> Option<String> {
   let dot = filename.rfind('.')?;
   if dot == 0 {
      return None;
   }
   let stem = &filename[..dot];
   if stem.len() >= 4 && stem.as_bytes()[stem.len() - 4..].eq_ignore_ascii_case(b".tar") {
      return None;
   }
   let ext = filename[dot + 1..].to_ascii_lowercase();
   let (_, target) = EXTENSIONS.iter().find(|(from, _)| *from == ext)?;
   Some(format!("{stem}.{target}"))
}

fn fix(attachment: &Attachment) {
   let Some(filename) = attachment.filename() else {
      return;
   };
   let Some(new) = fixed(&filename) else {
      return;
   };
   if let Err(err) = attachment.set_filename(&new) {
      write(
         Level::Warn,
         &format!("could not rename {filename}: {err:?}"),
      );
   }
}

struct FixFileExtensions;

#[sunbird_sdk::plugin(
   tags: Hook,
   grants: [discord_write],
   description: "Renames uploads with odd file extensions to a supported format so Discord previews them",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for FixFileExtensions {
   async fn init() -> Result<(), String> {
      let upload = intercept_requests(Hook::Upload.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Api::Attachments.into(),
      });
      let message = intercept_requests(Hook::Message.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      });
      let edit = intercept_requests(Hook::Edit.into(), &Route {
         method:   Some(Method::Patch),
         endpoint: Api::Message.into(),
      });
      HOOKS.set(vec![upload, message, edit]);
      Ok(())
   }

   fn discord_request(
      tag: Hook,
      _request: Request,
      body: &Body,
   ) -> discord_write_handler::RequestVerdict {
      match tag {
         Hook::Upload => {
            for attachment in body.uploads() {
               fix(&attachment);
            }
         },
         // The message that posts new uploads names them again, and its names must match.
         // Attachments the message already had carry no uploaded name and keep theirs.
         Hook::Message | Hook::Edit => {
            for message in body.messages() {
               for attachment in message.attachments() {
                  if attachment.uploaded_filename().is_some() {
                     fix(&attachment);
                  }
               }
            }
         },
      }
      discord_write_handler::RequestVerdict::Keep
   }
}
