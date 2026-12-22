use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   entities::{
      Attachment,
      Message,
   },
   files::save,
   http::{
      Method,
      Request,
      fetch,
   },
   log::{
      Level,
      write,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      HoverAction,
      HoverButton,
      MessageAction,
      add_hover_button,
      add_message_action,
      toast,
   },
};

/// An arrow into a tray, for the hover bar.
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path d="M 9 2 L 11 2 L 11 10.6 L 13.3 8.3 L 14.7 9.7 L 10 14.4 L 5.3 9.7 L 6.7 8.3 L 9 10.6 Z M 3 13 L 5 13 L 5 16 L 15 16 L 15 13 L 17 13 L 17 18 L 3 18 Z"/></svg>"#;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "every_type",
      title = "Every file type",
      description = "Also save files that aren't pictures, video or audio. Only turn this on if \
                     you trust what people send you",
      default = false
   )]
   every_type: bool,
}

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static HOVER: RefCell<Option<HoverAction>> = const { RefCell::new(None) };
   /// Set while a download runs, so a second press doesn't start another.
   static BUSY: Cell<bool> = const { Cell::new(false) };
}

const MEDIA_EXTENSIONS: [&str; 16] = [
   "png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "mp4", "webm", "mov", "mkv", "mp3", "ogg",
   "wav", "flac", "m4a",
];

/// Whether the attachment is a picture, video or audio file. The sender sets
/// the content type, so the saved name's extension must be a media one too,
/// or `run.exe` sent as `image/png` would land in Downloads as a program.
fn is_media(attachment: &Attachment) -> bool {
   let media_type = attachment.content_type().is_none_or(|kind| {
      ["image/", "video/", "audio/"]
         .iter()
         .any(|prefix| kind.starts_with(prefix))
   });
   media_type
      && attachment.filename().is_some_and(|name| {
         name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| MEDIA_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
      })
}

/// The attachments the button saves, by the setting.
fn wanted(message: &Message) -> Vec<Attachment> {
   let every_type = Options::load().every_type;
   message
      .attachments()
      .into_iter()
      .filter(|attachment| every_type || is_media(attachment))
      .collect()
}

/// The file's bytes, from the original CDN link first. The media proxy
/// (media.discordapp.net) can hand back a re-encoded copy, so it is only the
/// fallback. A native client has no CORS limit, unlike the web original that
/// had to go through the proxy.
async fn download(attachment: &Attachment) -> Result<Vec<u8>, String> {
   let sources = [attachment.url(), attachment.proxy_url()];
   let mut last = "no link".to_owned();
   for url in sources.into_iter().flatten() {
      let response = fetch(Request {
         method: Method::Get,
         url,
         headers: Vec::new(),
         body: None,
      })
      .await;
      match response {
         Ok(response) if response.status == 200 => return Ok(response.body),
         Ok(response) => last = format!("HTTP {}", response.status),
         Err(err) => last = err.into(),
      }
   }
   Err(last)
}

async fn save_all(message: &Message) {
   let attachments = wanted(message);
   if attachments.is_empty() {
      toast("Nothing to save");
      return;
   }
   let total = attachments.len();
   let mut saved = 0usize;
   let mut last_path = None;
   for attachment in &attachments {
      let name = attachment
         .filename()
         .unwrap_or_else(|| format!("attachment-{}", attachment.id().unwrap_or_default()));
      let bytes = match download(attachment).await {
         Ok(bytes) => bytes,
         Err(err) => {
            write(Level::Warn, &format!("downloading {name}: {err}"));
            continue;
         },
      };
      match save(name.clone(), bytes).await {
         Ok(path) => {
            saved += 1;
            last_path = Some(path);
         },
         Err(err) => write(Level::Warn, &format!("saving {name}: {err}")),
      }
   }
   let text = match (saved, last_path) {
      (0, _) => "Couldn't save any attachments".to_owned(),
      (1, Some(path)) if total == 1 => format!("Saved to {path}"),
      (count, _) if count == total => format!("Saved {count} attachments to Downloads"),
      (count, _) => format!("Saved {count} of {total}, {} failed", total - count),
   };
   toast(&text);
}

struct DownloadAllAttachments;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [http, files],
   description: "Adds Download all to the message menu and hover bar, which saves every attachment of a message to your Downloads folder",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for DownloadAllAttachments {
   async fn init() -> Result<(), String> {
      let action = add_message_action(0, &MessageAction {
         row:         Choice {
            label:  "Download all".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })?;
      ACTION.set(Some(action));
      match add_hover_button(1, &HoverButton {
         row:         Choice {
            label:  "Download all".to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
      }) {
         Ok(button) => HOVER.set(Some(button)),
         Err(err) => write(Level::Info, &format!("no hover bar button: {}", err.name())),
      }
      Ok(())
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      !wanted(message).is_empty()
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      if BUSY.replace(true) {
         toast("Already saving, hang on");
         return;
      }
      save_all(message).await;
      BUSY.set(false);
   }
}
