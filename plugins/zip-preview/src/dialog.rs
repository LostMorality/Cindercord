//! The windows a file of the ZIP opens in.

use std::cell::RefCell;

use sunbird_sdk::{
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

use super::{
   Hook,
   Kind,
   sunbird::plugin::{
      files::{
         FileError,
         save,
         save_as,
         show_picture,
      },
      log::{
         Level,
         write,
      },
      surfaces::call,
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
         Text,
         TextStyle,
         UiError,
         copy,
         open_dialog,
      },
   },
};

/// The room a picture has in the window.
const WIDE: f64 = 740.0;
const TALL: f64 = 520.0;
/// Extensions whose text has no colors to give.
const PLAIN: [&str; 3] = ["csv", "log", "txt"];

struct Open {
   tag:      Hook,
   _mounted: Mounted,
   name:     String,
   bytes:    Vec<u8>,
}

thread_local! {
   static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn button(tag: Hook, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag.into(),
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn long(bytes: &[u8], at: usize) -> Option<u32> {
   Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn short(bytes: &[u8], at: usize) -> Option<u32> {
   bytes
      .get(at..)?
      .first_chunk()
      .map(|two| u32::from(u16::from_be_bytes(*two)))
}

fn little(bytes: &[u8], at: usize) -> Option<u32> {
   bytes
      .get(at..)?
      .first_chunk()
      .map(|two| u32::from(u16::from_le_bytes(*two)))
}

/// How wide and tall the picture `bytes` is.
fn measure(bytes: &[u8]) -> Option<(u32, u32)> {
   if bytes.starts_with(b"\x89PNG") {
      return Some((long(bytes, 16)?, long(bytes, 20)?));
   }
   if bytes.starts_with(b"GIF8") {
      return Some((little(bytes, 6)?, little(bytes, 8)?));
   }
   if bytes.starts_with(b"\xff\xd8") {
      let mut at = 2;
      loop {
         let marker = short(bytes, at)?;
         if matches!(marker, 0xFFC0..=0xFFCF) && !matches!(marker, 0xFFC4 | 0xFFC8 | 0xFFCC) {
            return Some((short(bytes, at + 7)?, short(bytes, at + 5)?));
         }
         at += 2 + usize::try_from(short(bytes, at + 2)?).ok()?;
      }
   }
   if bytes.starts_with(b"RIFF") {
      return match bytes.get(12..16)? {
         b"VP8X" => {
            let side = |at: usize| {
               let [a, b, c] = *bytes.get(at..)?.first_chunk()?;
               Some(u32::from_le_bytes([a, b, c, 0]) + 1)
            };
            Some((side(24)?, side(27)?))
         },
         b"VP8L" => {
            let sides = u32::from_le_bytes(*bytes.get(21..)?.first_chunk()?);
            Some(((sides & 0x3FFF) + 1, (sides >> 14 & 0x3FFF) + 1))
         },
         _ => Some((little(bytes, 26)? & 0x3FFF, little(bytes, 28)? & 0x3FFF)),
      };
   }
   None
}

/// As large as the window has room for, and no larger than it is.
fn fitted((width, height): (u32, u32)) -> (u32, u32) {
   let (wide, tall) = (f64::from(width.max(1)), f64::from(height.max(1)));
   let share = (WIDE / wide).min(TALL / tall).min(1.0);
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "between 1 and the window's own size"
   )]
   let side = |side: f64| (side * share).round().max(1.0) as u32;
   (side(wide), side(tall))
}

fn text(bytes: &[u8]) -> String {
   String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).into_owned()
}

fn try_open(name: String, kind: Kind, extension: &str, bytes: Vec<u8>) -> Result<(), UiError> {
   let is_text = kind == Kind::Text;
   // A press can overtake the dismissal of the window before it, which then
   // comes with that window's tag.
   let tag = OPEN.with_borrow(|open| {
      match open {
         Some(open) if open.tag == Hook::Window => Hook::NextWindow,
         _ => Hook::Window,
      }
   });
   let root = Node::create(
      tag.into(),
      &Component::Column(stack(
         Space::Md,
         if is_text {
            Align::Stretch
         } else {
            Align::Center
         },
      )),
   )?;
   if is_text {
      let code = Node::create(
         Hook::Still.into(),
         &Component::Text(Text {
            value: text(&bytes),
            style: TextStyle::Code,
            color: None,
         }),
      )?;
      if !PLAIN.contains(&extension) {
         let _ = code.set_code_highlight(true);
      }
      root.insert(&code, None);
   } else {
      match show_picture(&bytes) {
         Ok(url) => {
            let (width, height) = fitted(measure(&bytes).unwrap_or((512, 512)));
            let picture = Component::Image(Image { url, width, height });
            root.insert(&Node::create(Hook::Still.into(), &picture)?, None);
         },
         // As a browser draws a picture it can't read: its name alone.
         Err(why) => {
            write(Level::Info, &format!("a picture can't be drawn: {why}"));
            let named = Component::Text(Text {
               value: name.clone(),
               style: TextStyle::Body,
               color: None,
            });
            root.insert(&Node::create(Hook::Still.into(), &named)?, None);
         },
      }
   }
   let footer = Node::create(
      Hook::Still.into(),
      &Component::Row(stack(Space::Sm, Align::Center)),
   )?;
   if is_text {
      footer.insert(&button(Hook::Copy, "Copy", ButtonStyle::Secondary)?, None);
   }
   footer.insert(
      &button(Hook::Download, "Download", ButtonStyle::Primary)?,
      None,
   );
   drop(OPEN.take());
   let mounted = open_dialog(
      &Dialog {
         title:    name.clone(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      Some(&footer),
   )?;
   OPEN.set(Some(Open {
      tag,
      _mounted: mounted,
      name,
      bytes,
   }));
   Ok(())
}

pub fn open(name: String, kind: Kind, extension: &str, bytes: Vec<u8>) {
   if let Err(err) = try_open(name, kind, extension, bytes) {
      write(
         Level::Warn,
         &format!("the window did not open: {}", err.name()),
      );
   }
}

/// Lets go of the window that was opened with `tag`.
pub fn close(tag: Hook) {
   drop(OPEN.with_borrow_mut(|open| open.take_if(|open| open.tag == tag)));
}

pub fn copy_text() {
   let Some(words) = OPEN.with_borrow(|open| open.as_ref().map(|open| text(&open.bytes))) else {
      return;
   };
   copy(&words);
   let _ = call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args("File contents copied to clipboard!", ToastKind::Success),
   );
}

pub async fn download() {
   let Some((name, bytes)) = OPEN.with_borrow(|open| {
      open
         .as_ref()
         .map(|open| (open.name.clone(), open.bytes.clone()))
   }) else {
      return;
   };
   let saved = match save_as(name.clone()).await {
      Ok(Some(file)) => file.write(bytes).await.map_err(|err| err.name().to_owned()),
      Ok(None) => Ok(()),
      Err(FileError::NotOnThisPlatform) => save(name, bytes).await.map(drop),
      Err(err) => Err(err.name().to_owned()),
   };
   if let Err(why) = saved {
      write(Level::Warn, &format!("saving a file: {why}"));
   }
}
