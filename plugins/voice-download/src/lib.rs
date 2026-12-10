use std::cell::RefCell;

use sunbird::plugin::{
   entities::{
      Message,
      MessageFlags,
   },
   log::{
      Level,
      write,
   },
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
      open_url,
      toast,
   },
};

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
}

/// The voice clip's link: the first audio attachment of a voice message.
fn voice_url(message: &Message) -> Option<String> {
   if !message.flags().contains(MessageFlags::IS_VOICE_MESSAGE) {
      return None;
   }
   let attachments = message.attachments();
   attachments
      .iter()
      .find(|attachment| {
         attachment
            .content_type()
            .is_some_and(|kind| kind.starts_with("audio/"))
      })
      .or_else(|| attachments.first())
      .and_then(|attachment| attachment.url())
}

struct VoiceDownload;

#[sunbird_sdk::plugin(
   grants: [],
   description: "Adds a download to voice messages, which opens the clip in your browser",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for VoiceDownload {
   async fn init() -> Result<(), String> {
      let action = add_message_action(0, &MessageAction {
         row:         Choice {
            label:  "Download voice clip".to_owned(),
            icon:   None,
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
      voice_url(message).is_some()
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      let Some(url) = voice_url(message) else {
         return;
      };
      if let Err(err) = open_url(&url) {
         write(Level::Warn, &format!("opening the voice clip: {}", err.name()));
         toast("Couldn't open the voice clip");
      }
   }
}
