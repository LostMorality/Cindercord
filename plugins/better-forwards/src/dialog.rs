//! What of a message goes along, picked in Discord's own forward dialog.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::BTreeSet,
};

use sunbird_sdk::{
   BoxPlace,
   BoxSide,
};

use crate::{
   Hook,
   look::{
      PLAIN,
      icon,
      label,
      put,
      row,
   },
   lookup::words,
   snapshot_of,
   sunbird::plugin::{
      host::sleep,
      json::Value,
      log::{
         Level,
         write,
      },
      stores::find_message,
      types::Icon,
      ui::{
         BoxHover,
         BoxStyle,
         Checkbox,
         Component,
         Mounted,
         Node,
         UiError,
         mount_in_box,
      },
   },
};

/// Discord's box around the message in the dialog, which has the message's ID.
/// Not every client says where it is.
pub const PREVIEW: &str = "forward-preview";
/// What is written along with the message, right under the message.
const COMMENT: &str = "forward-message-input";
/// The room the dialog leaves at its sides.
const SIDES: f32 = 24.0;
const NOTE: &str = "Message text will not be forwarded when this option is disabled";
/// Equicord's `InfoIcon`.
const INFO: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" clip-rule="evenodd" d="M23 12a11 11 0 1 1-22 0 11 11 0 0 1 22 0Zm-9.5-4.75a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 0 1 2.5 0Zm-.77 3.96a1 1 0 1 0-1.96-.42l-1.04 4.86a2.77 2.77 0 0 0 4.31 2.83l.24-.17a1 1 0 1 0-1.16-1.62l-.24.17a.77.77 0 0 1-1.2-.79l1.05-4.86Z"/></svg>"#;

struct File {
   id:    u64,
   name:  String,
   glyph: &'static str,
}

/// One of Discord's embeds, or one more picture of the one before it.
struct Part {
   name: String,
   main: bool,
}

/// What the client shows as one embed.
struct Group {
   title: String,
   /// By the first's place in the message's list, which the rest follow.
   first: usize,
   parts: Vec<Part>,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Picks {
   pub attachments: BTreeSet<u64>,
   pub embeds:      BTreeSet<usize>,
}

impl Picks {
   /// The request's `forward_only`. The API takes nothing picked for all, but
   /// not an attachment there isn't, as the original found.
   pub fn json(&self) -> String {
      let mut files = self.attachments.iter().map(|id| format!("\"{id}\"")).collect::<Vec<_>>();
      if files.is_empty() && self.embeds.is_empty() {
         files.push("\"0\"".to_owned());
      }
      let embeds = self.embeds.iter().map(usize::to_string).collect::<Vec<_>>();
      format!(
         r#"{{"attachment_ids":[{}],"embed_indices":[{}]}}"#,
         files.join(","),
         embeds.join(",")
      )
   }
}

struct Open {
   message:  u64,
   files:    Vec<File>,
   groups:   Vec<Group>,
   /// `None` forwards everything.
   picks:    Option<Picks>,
   tags:     Node,
   checkbox: Node,
   _mounted: Vec<Mounted>,
}

thread_local! {
   static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
   /// How often a dialog opened or closed.
   static TURN: Cell<u32> = const { Cell::new(0) };
}

fn number(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

/// Discord's icon for the kind of a file.
fn glyph(file: &Value, name: &str) -> &'static str {
   const CLIP: u64 = 1;
   const TEXTS: [&str; 44] = [
      "txt", "log", "md", "json", "xml", "yml", "yaml", "toml", "ini", "cfg", "conf", "csv", "js",
      "jsx", "ts", "tsx", "css", "scss", "html", "htm", "py", "rs", "go", "c", "h", "cpp", "hpp",
      "cs", "java", "kt", "lua", "php", "rb", "sh", "bat", "ps1", "sql", "swift", "diff", "patch",
      "vue", "svelte", "r", "pl",
   ];
   if number(file, "flags").unwrap_or(0) & CLIP != 0 {
      return "Clips";
   }
   let kind = words(file, "content_type").unwrap_or_default();
   let extension = name.rsplit_once('.').map(|(_, end)| end.to_lowercase());
   match kind.split('/').next().unwrap_or_default() {
      "image" => "Image",
      "video" => "Video",
      "audio" => "Music",
      _ if extension.is_some_and(|end| TEXTS.contains(&end.as_str())) => "A",
      _ => "ImageFile",
   }
}

fn files(message: &Value) -> Vec<File> {
   let list = message
      .get("attachments")
      .map(|list| list.items())
      .unwrap_or_default();
   list
      .iter()
      .filter_map(|file| {
         let name = words(file, "filename").unwrap_or_default();
         Some(File {
            id:    number(file, "id")?,
            glyph: glyph(file, &name),
            name:  words(file, "title").unwrap_or(name),
         })
      })
      .collect()
}

/// A group as its embeds are read.
struct Read {
   url:    Option<String>,
   group:  Group,
   /// How wide and high its pictures are.
   images: Vec<(u64, u64)>,
   video:  bool,
}

/// The embeds of `message` as the client groups them: one without words of its
/// own and the link of the one before is one more picture of that.
fn groups(message: &Value) -> Vec<Group> {
   let list = message
      .get("embeds")
      .map(|list| list.items())
      .unwrap_or_default();
   let size = |embed: &Value| {
      // A video has an empty one.
      let image = embed
         .get("image")
         .filter(|image| words(image, "url").is_some())?;
      Some((
         number(&image, "width").unwrap_or(0),
         number(&image, "height").unwrap_or(0),
      ))
   };
   let mut out = Vec::<Read>::new();
   for (at, embed) in list.iter().enumerate() {
      let url = words(embed, "url");
      let image = size(embed);
      if let Some(before) = out.last_mut()
         && let Some(image) = image
         && url.is_some()
         && before.url == url
         && !before.images.is_empty()
      {
         before.images.push(image);
         continue;
      }
      let said = |key: &str| {
         words(embed, key)
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
      };
      let title = said("title")
         .or_else(|| said("description"))
         .unwrap_or_else(|| format!("Embed {}", out.len() + 1));
      let group = Group {
         title,
         first: at,
         parts: Vec::new(),
      };
      let video = embed
         .get("video")
         .is_some_and(|video| !video.entries().is_empty());
      out.push(Read {
         url,
         group,
         images: image.into_iter().collect(),
         video,
      });
   }
   out.into_iter()
      .map(|read| {
         let Read {
            mut group,
            images,
            video,
            ..
         } = read;
         group.parts = if images.is_empty() {
            vec![Part {
               name: if video { "Embed + Video" } else { "Embed" }.to_owned(),
               main: true,
            }]
         } else {
            let several = images.len() > 1;
            images
               .iter()
               .enumerate()
               .map(|(at, (width, height))| {
                  let head = if at == 0 { "Embed + " } else { "" };
                  let place = if several {
                     format!("{} ", at + 1)
                  } else {
                     String::new()
                  };
                  Part {
                     name: format!("{head}Image {place}({width} x {height})"),
                     main: at == 0,
                  }
               })
               .collect()
         };
         group
      })
      .collect()
}

/// One of Mana's small tags, on or off.
fn tag(press: Hook, glyph: &str, name: &str, on: bool, enabled: bool) -> Result<Node, UiError> {
   let color = if on { "text-strong" } else { "text-subtle" };
   let node = put(press, &BoxStyle {
      padding: (8, 3),
      radius: 8,
      border_width: 1,
      border: Some(if on { "brand-500" } else { "border-subtle" }.to_owned()),
      background: Some(if on { "brand-500/30" } else { "background-mod-subtle" }.to_owned()),
      opacity: if enabled { 1.0 } else { 0.5 },
      hover: enabled.then(|| {
         BoxHover {
            background: Some(if on { "brand-500/45" } else { "background-mod-normal" }.to_owned()),
            border:     None,
            opacity:    1.0,
         }
      }),
      pressable: enabled,
      ..row(4)
   })?;
   node.insert(&icon(Icon::Mana(glyph.to_owned()), color)?, None);
   node.insert(&label(name, 12, 500, color)?, None);
   Ok(node)
}

fn tags_row() -> Result<Node, UiError> {
   put(Hook::Still, &BoxStyle {
      wrap: true,
      fill: true,
      ..row(4)
   })
}

impl Open {
   fn everything(&self) -> Picks {
      Picks {
         attachments: self.files.iter().map(|file| file.id).collect(),
         embeds:      (0..self.groups.iter().map(|group| group.parts.len()).sum()).collect(),
      }
   }

   fn body(&self) -> Result<Node, UiError> {
      let enabled = self.picks.is_some();
      let picks = self.picks.clone().unwrap_or_else(|| self.everything());
      let body = put(Hook::Still, &BoxStyle {
         gap: 12,
         fill: true,
         ..PLAIN
      })?;
      if !self.files.is_empty() {
         let row = tags_row()?;
         for (at, file) in self.files.iter().enumerate() {
            let press = Hook::File(u32::try_from(at).unwrap_or(u32::MAX));
            let on = picks.attachments.contains(&file.id);
            row.insert(&tag(press, file.glyph, &file.name, on, enabled)?, None);
         }
         body.insert(&row, None);
      }
      for group in &self.groups {
         let held = put(Hook::Still, &BoxStyle {
            gap: 4,
            fill: true,
            ..PLAIN
         })?;
         let title = Node::create_label(Hook::Still.into(), &crate::sunbird::plugin::ui::Label {
            text:    group.title.replace('\n', " "),
            size:    14,
            weight:  400,
            color:   Some("text-subtle".to_owned()),
            opacity: if enabled { 1.0 } else { 0.5 },
            clip:    true,
         })?;
         held.insert(&title, None);
         let row = tags_row()?;
         for (at, part) in group.parts.iter().enumerate() {
            let index = group.first + at;
            let glyph = if part.main { "Embed" } else { "Image" };
            let press = Hook::Embed(u32::try_from(index).unwrap_or(u32::MAX));
            let on = picks.embeds.contains(&index);
            row.insert(&tag(press, glyph, &part.name, on, enabled)?, None);
         }
         held.insert(&row, None);
         body.insert(&held, None);
      }
      Ok(body)
   }

   fn draw(&self, before: Option<&Node>) -> Result<Node, UiError> {
      let body = self.body()?;
      self.tags.insert(&body, None);
      if let Some(before) = before {
         self.tags.remove(before);
      }
      self.checkbox.update_checkbox(&checkbox(self.picks.is_none()))?;
      Ok(body)
   }
}

thread_local! {
   /// What is drawn of [`Open::tags`].
   static BODY: RefCell<Option<Node>> = const { RefCell::new(None) };
}

fn checkbox(checked: bool) -> Checkbox {
   Checkbox {
      label: "Forward everything".to_owned(),
      checked,
   }
}

fn redraw(open: &Open) {
   let before = BODY.take();
   match open.draw(before.as_ref()) {
      Ok(body) => BODY.set(Some(body)),
      Err(_) => BODY.set(before),
   }
}

fn mount(
   message: u64,
   framed: bool,
   files: Vec<File>,
   groups: Vec<Group>,
) -> Result<Open, UiError> {
   let tags = put(Hook::Still, &BoxStyle {
      fill: true,
      ..PLAIN
   })?;
   let everything = put(Hook::Still, &row(8))?;
   let checkbox = Node::create_checkbox(Hook::Everything.into(), &checkbox(true))?;
   everything.insert(&checkbox, None);
   let info = Node::create(
      Hook::Still.into(),
      &Component::Icon(Icon::Svg(INFO.to_owned())),
   )?;
   let _ = info.set_tooltip(Some(NOTE));
   everything.insert(&info, None);
   let ids = [message];
   // Over the row to write a comment in, which is right under the message.
   let above = BoxPlace {
      on: COMMENT,
      side: BoxSide::Above,
      // What tells screen readers of changes comes after the row.
      below: 1,
      margin: [16.0, SIDES],
      ..BoxPlace::default()
   };
   let inside = BoxPlace {
      on: PREVIEW,
      ids: &ids,
      wrap: true,
      max_height: Some(250.0),
      ..BoxPlace::default()
   };
   let within = if framed { above } else { inside };
   // Where the preview is known it is the last thing in it.
   let after = if framed {
      above
   } else {
      BoxPlace {
         margin: [16.0, 0.0],
         max_height: None,
         ..inside
      }
   };
   let mounted = vec![
      mount_in_box(&within.json(), &tags)?,
      mount_in_box(&after.json(), &everything)?,
   ];
   Ok(Open {
      message,
      files,
      groups,
      picks: None,
      tags,
      checkbox,
      _mounted: mounted,
   })
}

/// The dialog opened on `message`, told by the client itself when `framed`.
pub async fn opened(message: u64, framed: bool) {
   close();
   let turn = TURN.get();
   let found = find_message(message).await;
   // It can have closed, or be on another message, by now.
   let Some(found) = found.filter(|_| TURN.get() == turn) else {
      return;
   };
   let value = found.json();
   let content = snapshot_of(&value).unwrap_or(value);
   let (files, groups) = (files(&content), groups(&content));
   if files.is_empty() && groups.is_empty() {
      return;
   }
   match mount(message, framed, files, groups) {
      Ok(open) => {
         redraw(&open);
         OPEN.set(Some(open));
      },
      Err(err) => {
         write(
            Level::Warn,
            &format!("the forward dialog's choices can't be drawn: {err:?}"),
         )
      },
   }
}

pub fn close() {
   TURN.set(TURN.get().wrapping_add(1));
   OPEN.take();
   BODY.take();
}

fn change(edit: impl FnOnce(&mut Open)) {
   OPEN.with_borrow_mut(|open| {
      if let Some(open) = open {
         edit(open);
         redraw(open);
      }
   });
}

/// Turns "Forward everything" on or off.
pub fn everything(on: bool) {
   change(|open| open.picks = (!on).then(|| open.everything()));
}

fn flip<T: Ord>(set: &mut BTreeSet<T>, item: T) {
   if !set.remove(&item) {
      set.insert(item);
   }
}

pub fn file(at: u32) {
   change(|open| {
      if let Some(file) = open.files.get(at as usize)
         && let Some(picks) = &mut open.picks
      {
         flip(&mut picks.attachments, file.id);
      }
   });
}

pub fn embed(at: u32) {
   change(|open| {
      if let Some(picks) = &mut open.picks {
         flip(&mut picks.embeds, at as usize);
      }
   });
}

/// What was picked of `message` in the dialog last opened.
pub fn picks(message: u64) -> Option<Picks> {
   OPEN.with_borrow(|open| {
      open
         .as_ref()
         .filter(|open| open.message == message)?
         .picks
         .clone()
   })
}

/// Starts over once the forwards of `message` are all on their way, for a
/// dialog nobody tells is opened again.
pub async fn sent(message: u64) {
   /// Between the first and last of a forward to several places.
   const SENDING: u32 = 5000;
   sleep(SENDING).await;
   if OPEN.with_borrow(|open| open.as_ref().is_some_and(|open| open.message == message)) {
      everything(true);
   }
}
