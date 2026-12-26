use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   entities::{
      Attachment,
      Message,
      MessageFlags,
   },
   files::save,
   http::{
      Method,
      Request,
      fetch,
      open_url,
   },
   log::{
      Level,
      write,
   },
   stores::find_message,
   surfaces::{
      Listener,
      listen,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
      toast,
   },
};

use sunbird_sdk::{
   DecorationsKind,
   Pin,
   PinLayer,
   Surface,
   pin_ids,
};

/// The original's icon.
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2a1 1 0 0 1 1 1v10.59l3.3-3.3a1 1 0 1 1 1.4 1.42l-5 5a1 1 0 0 1-1.4 0l-5-5a1 1 0 1 1 1.4-1.42l3.3 3.3V3a1 1 0 0 1 1-1ZM3 20a1 1 0 1 0 0 2h18a1 1 0 1 0 0-2H3Z"/></svg>"#;

thread_local! {
   /// The button on the player, after its volume control.
   static BUTTON: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   /// Set while a download runs, so a second press doesn't start another.
   static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// The name Discord's web client gives a downloaded voice message.
const DEFAULT_NAME: &str = "voice-message.ogg";

/// The voice clip: the first audio attachment of a voice message.
fn voice_clip(message: &Message) -> Option<Attachment> {
   if !message.flags().contains(MessageFlags::IS_VOICE_MESSAGE) {
      return None;
   }
   let attachments = message.attachments();
   let index = attachments
      .iter()
      .position(|attachment| {
         attachment
            .content_type()
            .is_some_and(|kind| kind.starts_with("audio/"))
      })
      .unwrap_or(0);
   attachments.into_iter().nth(index)
}

/// The saved file's name: the attachment's own when it ends in `.ogg`, else the default, so a
/// sender can't make the clip land in Downloads as something runnable.
fn file_name(attachment: &Attachment) -> String {
   attachment
      .filename()
      .filter(|name| name.to_ascii_lowercase().ends_with(".ogg"))
      .unwrap_or_else(|| DEFAULT_NAME.to_owned())
}

/// The clip's bytes, from Discord's media proxy first and the original link after.
async fn download(attachment: &Attachment) -> Result<Vec<u8>, String> {
   let mut last = "no link".to_owned();
   for url in [attachment.proxy_url(), attachment.url()].into_iter().flatten() {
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

/// Saves the clip to Downloads. When that fails it opens the clip in the browser, which is what
/// the original does on Discord's desktop app.
async fn save_clip(attachment: &Attachment) {
   let name = file_name(attachment);
   let failure = match download(attachment).await {
      Ok(bytes) => match save(name.clone(), bytes).await {
         Ok(path) => {
            toast(&format!("Saved to {path}"));
            return;
         },
         Err(err) => format!("saving {name}: {err}"),
      },
      Err(err) => format!("downloading {name}: {err}"),
   };
   write(Level::Warn, &failure);
   let Some(url) = attachment.url() else {
      toast("Couldn't save the voice message");
      return;
   };
   match open_url(&url) {
      Ok(()) => toast("Couldn't save it, opened it in your browser"),
      Err(err) => {
         write(Level::Warn, &format!("opening the voice message: {}", err.name()));
         toast("Couldn't save the voice message");
      },
   }
}

async fn save_once(attachment: &Attachment) {
   if BUSY.replace(true) {
      toast("Already saving a voice message");
      return;
   }
   save_clip(attachment).await;
   BUSY.set(false);
}

struct VoiceDownload;

#[sunbird_sdk::plugin(
   grants: [gateway, http, files, surfaces],
   description: "Adds a download to voice messages. (Saves to your Downloads folder)",
   version: "1.2.0",
   author: "puv",
)]
impl Plugin for VoiceDownload {
   async fn init() -> Result<(), String> {
      let button = Pin {
         on: "voice-message",
         size: Some(24.0),
         icon: &[PinLayer {
            svg:   ICON,
            color: Some("interactive-icon-default"),
         }],
         press: true,
         ..Pin::default()
      };
      match listen(
         0,
         Surface::Decorations.name(),
         DecorationsKind::Pin.name(),
         &button.json(),
      ) {
         Ok(button) => {
            BUTTON.set(Some(button));
            return Ok(());
         },
         Err(err) => {
            write(Level::Info, &format!("no button on the player: {}", err.name()));
         },
      }
      let action = add_message_action(0, &MessageAction {
         row:         Choice {
            label:  "Download voice message".to_owned(),
            icon:   Some(Icon::Mana("Download".to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })?;
      ACTION.set(Some(action));
      Ok(())
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      voice_clip(message).is_some()
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      let Some(attachment) = voice_clip(message) else {
         return;
      };
      save_once(&attachment).await;
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      for id in pin_ids(&payload) {
         let message = find_message(id).await;
         if let Some(attachment) = message.as_ref().and_then(voice_clip) {
            save_once(&attachment).await;
            return;
         }
      }
      toast("Couldn't save the voice message");
   }
}
