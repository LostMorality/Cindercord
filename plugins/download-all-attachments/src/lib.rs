mod zip;

use std::{
   cell::RefCell,
   collections::HashSet,
   future::poll_fn,
   task::Poll,
};

use sunbird::plugin::{
   entities::{
      Attachment,
      Message,
   },
   files::save,
   host::{
      local_offset,
      now,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   log::{
      Level,
      write,
   },
   surfaces::call,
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
use sunbird_sdk::{
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

const LABEL: &str = "Download All Attachments";
/// Past this the attachments aren't saved together.
const MAX_ZIP: u64 = 1 << 30;
/// The host saves files of up to 100 MiB, so more than this goes to Downloads
/// file by file rather than as one archive.
const MAX_ARCHIVE: u64 = 95 << 20;
/// Downloads running at once.
const AT_ONCE: usize = 4;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "every_type",
      title = "Download All File Types",
      description = "Also download non-media attachments. Only enable this if you trust what \
                     people send you.",
      default = false
   )]
   every_type: bool,
}

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static HOVER: RefCell<Option<HoverAction>> = const { RefCell::new(None) };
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

/// `originals` with `_1`, `_2` and so on before the extension of each name
/// taken by one before it, whatever its case.
fn unique_names(originals: &[String]) -> Vec<String> {
   let mut used = HashSet::new();
   originals
      .iter()
      .map(|original| {
         let (base, ext) = match original.rfind('.') {
            Some(dot) if dot > 0 => original.split_at(dot),
            _ => (original.as_str(), ""),
         };
         let mut name = original.clone();
         let mut number = 1;
         while !used.insert(name.to_lowercase()) {
            name = format!("{base}_{number}{ext}");
            number += 1;
         }
         name
      })
      .collect()
}

/// The file's bytes, from the original CDN link first. The media proxy
/// (media.discordapp.net) can hand back a re-encoded copy, so it is only the
/// fallback. A native client has no CORS limit, unlike the web original that
/// had to go through the proxy.
async fn download(attachment: &Attachment, every_type: bool) -> Result<Vec<u8>, String> {
   if !every_type && !is_media(attachment) {
      return Err("not a picture, video or sound".to_owned());
   }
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

/// [`download`] for each of `attachments`, [`AT_ONCE`] at a time.
async fn download_all(
   attachments: &[Attachment],
   every_type: bool,
) -> Vec<Result<Vec<u8>, String>> {
   let mut waiting = attachments.iter().enumerate();
   let mut running = Vec::with_capacity(AT_ONCE);
   let mut results = attachments
      .iter()
      .map(|_| Err("not downloaded".to_owned()))
      .collect::<Vec<_>>();
   poll_fn(|cx| {
      loop {
         while running.len() < AT_ONCE
            && let Some((index, attachment)) = waiting.next()
         {
            running.push((index, Box::pin(download(attachment, every_type))));
         }
         if running.is_empty() {
            return Poll::Ready(());
         }
         let before = running.len();
         running.retain_mut(|(index, download)| {
            match download.as_mut().poll(cx) {
               Poll::Ready(result) => {
                  results[*index] = result;
                  false
               },
               Poll::Pending => true,
            }
         });
         if running.len() == before {
            return Poll::Pending;
         }
      }
   })
   .await;
   results
}

async fn write_file(name: &str, bytes: Vec<u8>) -> bool {
   save(name.to_owned(), bytes)
      .await
      .map_err(|err| write(Level::Warn, &format!("saving {name}: {err}")))
      .is_ok()
}

/// Downloads `attachments` and saves them, one as it is and more as an archive
/// named after the message `id`. Answers how many were saved.
async fn save_together(
   id: u64,
   attachments: &[Attachment],
   names: Vec<String>,
   every_type: bool,
) -> usize {
   let mut files = Vec::with_capacity(names.len());
   for (name, result) in names
      .into_iter()
      .zip(download_all(attachments, every_type).await)
   {
      match result {
         Ok(bytes) => files.push((name, bytes)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Failed to download attachment: {name}: {err}"),
            )
         },
      }
   }
   let count = files.len();
   if count <= 1 {
      return match files.pop() {
         Some((name, bytes)) => usize::from(write_file(&name, bytes).await),
         None => 0,
      };
   }
   let at = now();
   let stamp = i64::try_from(at / 1000)
      .ok()
      .and_then(|seconds| zip::stamp(seconds + i64::from(local_offset(at).unwrap_or(0))))
      // The first day DOS can write.
      .unwrap_or(1 << 21 | 1 << 16);
   let Some(archive) = zip::pack(files, stamp) else {
      write(Level::Warn, "the attachments don't fit an archive");
      return 0;
   };
   if write_file(&format!("attachments-{id}.zip"), archive).await {
      count
   } else {
      0
   }
}

/// Downloads and saves one attachment after another. Answers how many were
/// saved.
async fn save_apart(attachments: &[Attachment], names: &[String], every_type: bool) -> usize {
   let mut saved = 0;
   for (attachment, name) in attachments.iter().zip(names) {
      match download(attachment, every_type).await {
         Ok(bytes) => saved += usize::from(write_file(name, bytes).await),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Failed to download attachment: {name}: {err}"),
            )
         },
      }
   }
   saved
}

/// A toast that looks like `kind`, or a plain one where the client has no others.
fn show(kind: ToastKind, text: &str) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

async fn save_all(message: &Message) {
   let attachments = message.attachments();
   let size = message
      .json()
      .get("attachments")
      .map(|list| list.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|attachment| attachment.get("size")?.unsigned())
      .sum::<u64>();
   if size > MAX_ZIP {
      show(ToastKind::Critical, "These attachments are too large to zip. Save them one by one instead.");
      return;
   }
   let names = attachments
      .iter()
      .map(|attachment| {
         attachment
            .filename()
            .unwrap_or_else(|| format!("attachment-{}", attachment.id().unwrap_or_default()))
            .replace(['/', '\\'], "_")
      })
      .collect::<Vec<_>>();
   let names = unique_names(&names);
   let every_type = Options::load().every_type;
   let total = attachments.len();
   let saved = if size > MAX_ARCHIVE {
      save_apart(&attachments, &names, every_type).await
   } else {
      save_together(
         message.id().unwrap_or_default(),
         &attachments,
         names,
         every_type,
      )
      .await
   };
   let kind = if saved > 0 && saved == total {
      ToastKind::Success
   } else {
      ToastKind::Critical
   };
   let text = match saved {
      0 => "Could not download any attachments.".to_owned(),
      1 if total == 1 => "Saved 1 attachment.".to_owned(),
      saved if saved == total => format!("Saved {saved} attachments."),
      saved => {
         format!(
            "Saved {saved} of {total} attachments. {} failed.",
            total - saved
         )
      },
   };
   show(kind, &text);
}

struct DownloadAllAttachments;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [http, files, surfaces],
   description: "Adds a popover button to download all attachments in a message at once.",
   version: "0.2.1",
   author: "Cindercord",
)]
impl Plugin for DownloadAllAttachments {
   async fn init() -> Result<(), String> {
      let row = || {
         Choice {
            label:  LABEL.to_owned(),
            icon:   Some(Icon::Mana("CloudDownload".to_owned())),
            danger: false,
         }
      };
      match add_hover_button(1, &HoverButton {
         row:         row(),
         priority:    0,
         conditional: true,
      }) {
         Ok(button) => HOVER.set(Some(button)),
         // The menu takes over only where the hover bar can't be reached.
         Err(err) => {
            write(Level::Info, &format!("no hover bar button: {}", err.name()));
            let action = add_message_action(0, &MessageAction {
               row:         row(),
               priority:    0,
               conditional: true,
               children:    Vec::new(),
            })?;
            ACTION.set(Some(action));
         },
      }
      Ok(())
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      !message.attachments().is_empty()
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      save_all(message).await;
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_taken_name_gets_a_number_before_its_extension() {
      let names = ["a.png", "A.png", "a_1.png", "b", "b", ".env", ".env"].map(str::to_owned);
      assert_eq!(unique_names(&names), [
         "a.png",
         "A_1.png",
         "a_1_1.png",
         "b",
         "b_1",
         ".env",
         ".env_1"
      ]);
   }
}
