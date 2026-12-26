//! The custom status dialog, with the original's Keep beside Save. Discord's
//! own takes no button of a plugin.

use std::cell::RefCell;

use crate::{
   ClearAfter,
   Emoji,
   Hook,
   Preset,
   SAVED,
   proto::Custom,
   sunbird::plugin::{
      log::{
         Level,
         write,
      },
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Image,
         Input,
         InputStyle,
         Justify,
         Label,
         Mounted,
         Node,
         Select,
         SelectEntry,
         Space,
         Stack,
         UiError,
         open_dialog,
      },
   },
};

const HOUR_MS: u64 = 3_600_000;
/// The most Discord takes in a custom status.
const TEXT_MAX: usize = 128;
/// Discord's own choices, the first the default.
const CLEAR_AFTER: [(&str, &str, ClearAfter); 5] = [
   ("today", "Today", ClearAfter::Today),
   ("4h", "4 hours", ClearAfter::After(4 * HOUR_MS)),
   ("1h", "1 hour", ClearAfter::After(HOUR_MS)),
   ("30m", "30 minutes", ClearAfter::After(HOUR_MS / 2)),
   ("never", "Don't clear", ClearAfter::Never),
];

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          8,
   align:        Align::Stretch,
   justify:      Justify::Start,
   wrap:         false,
   fill:         true,
   width:        None,
   min_width:    None,
   max_width:    None,
   height:       None,
   padding:      (0, 0),
   margin:       (0, 0),
   background:   None,
   border:       None,
   border_width: 0,
   radius:       0,
   opacity:      1.0,
   hover:        None,
   pressable:    false,
};

struct Editor {
   text:        String,
   emoji:       Option<Emoji>,
   clear_after: ClearAfter,
   input:       Node,
   root:        Node,
   presets:     Option<Node>,
   _footer:     Node,
   _dialog:     Mounted,
}

thread_local! {
   static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(Hook::Dialog.into(), style)
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Dialog.into(), &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: true,
   })
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn emoji_node(emoji: &Emoji) -> Result<Node, UiError> {
   match &emoji.id {
      Some(id) => {
         Node::create(
            Hook::Dialog.into(),
            &Component::Image(Image {
               url:    format!("https://cdn.discordapp.com/emojis/{id}.webp?size=48"),
               width:  24,
               height: 24,
            }),
         )
      },
      None => label(&emoji.name, 20, 400, "text-default"),
   }
}

/// The kept presets, each with its Delete Preset, none without any.
fn preset_rows() -> Result<Option<Node>, UiError> {
   let presets = SAVED.with_borrow(Clone::clone);
   if presets.is_empty() {
      return Ok(None);
   }
   let list = boxed(&BoxStyle {
      margin: (16, 0),
      ..COLUMN
   })?;
   list.insert(&label("Status Presets", 14, 600, "header-secondary")?, None);
   for (preset, tag) in presets.iter().zip(u32::from(Hook::Delete)..) {
      let row = boxed(&BoxStyle {
         row: true,
         align: Align::Center,
         justify: Justify::Between,
         ..COLUMN
      })?;
      let name = boxed(&BoxStyle {
         row: true,
         align: Align::Center,
         fill: false,
         max_width: Some(280),
         ..COLUMN
      })?;
      if let Some(emoji) = &preset.emoji {
         name.insert(&emoji_node(emoji)?, None);
      }
      name.insert(&label(&preset.text, 16, 400, "text-default")?, None);
      row.insert(&name, None);
      row.insert(&button(tag, "Delete Preset", ButtonStyle::Danger)?, None);
      list.insert(&row, None);
   }
   Ok(Some(list))
}

fn build(current: Option<Custom>) -> Result<Editor, UiError> {
   let (text, emoji) = current.map_or_else(Default::default, |custom| {
      let emoji = (!custom.emoji_name.is_empty() || custom.emoji_id != 0).then(|| {
         Emoji {
            animated: false,
            id:       (custom.emoji_id != 0).then(|| custom.emoji_id.to_string()),
            name:     custom.emoji_name,
         }
      });
      (custom.text, emoji)
   });
   let root = boxed(&COLUMN)?;
   let line = boxed(&BoxStyle {
      row: true,
      align: Align::Center,
      ..COLUMN
   })?;
   if let Some(emoji) = &emoji {
      line.insert(&emoji_node(emoji)?, None);
   }
   let input = Node::create(
      Hook::Text.into(),
      &Component::Input(Input {
         initial:     text.clone(),
         placeholder: "What's on your mind?".to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )?;
   line.insert(&input, None);
   root.insert(&line, None);
   let clear = boxed(&BoxStyle {
      margin: (16, 0),
      ..COLUMN
   })?;
   clear.insert(&label("Clear after", 14, 600, "header-secondary")?, None);
   let select = Node::create_select(Hook::ClearAfter.into(), &Select {
      entries:  CLEAR_AFTER
         .iter()
         .map(|(value, label, _)| {
            SelectEntry {
               value: (*value).to_owned(),
               label: (*label).to_owned(),
            }
         })
         .collect(),
      selected: Some(CLEAR_AFTER[0].0.to_owned()),
   })?;
   clear.insert(&select, None);
   root.insert(&clear, None);
   let presets = preset_rows()?;
   if let Some(presets) = &presets {
      root.insert(presets, None);
   }
   let footer = Node::create(
      Hook::Dialog.into(),
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )?;
   for (tag, label, style) in [
      (Hook::Cancel, "Cancel", ButtonStyle::Secondary),
      (Hook::Keep, "Keep", ButtonStyle::Secondary),
      (Hook::Save, "Save", ButtonStyle::Primary),
   ] {
      footer.insert(&button(tag.into(), label, style)?, None);
   }
   let dialog = open_dialog(
      &Dialog {
         title:    "Set your status".to_owned(),
         subtitle: None,
         size:     DialogSize::Small,
      },
      &root,
      Some(&footer),
   )?;
   Ok(Editor {
      text,
      emoji,
      clear_after: CLEAR_AFTER[0].2,
      input,
      root,
      presets,
      _footer: footer,
      _dialog: dialog,
   })
}

pub fn open(current: Option<Custom>) {
   close();
   match build(current) {
      Ok(editor) => EDITOR.set(Some(editor)),
      Err(err) => write(Level::Error, &format!("opening the dialog: {}", err.name())),
   }
}

pub fn close() {
   EDITOR.take();
}

fn with(act: impl FnOnce(&mut Editor)) {
   EDITOR.with_borrow_mut(|editor| {
      if let Some(editor) = editor {
         act(editor);
      }
   });
}

pub fn type_text(text: String) {
   with(|editor| {
      let mut units = 0;
      let cut = text.char_indices().find(|(_, letter)| {
         units += letter.len_utf16();
         units > TEXT_MAX
      });
      editor.text = match cut {
         Some((at, _)) => {
            editor.input.set_input(&text[..at]);
            text[..at].to_owned()
         },
         None => text,
      };
   });
}

pub fn pick_clear_after(picked: &str) {
   with(|editor| {
      if let Some((_, _, after)) = CLEAR_AFTER.iter().find(|(value, ..)| *value == picked) {
         editor.clear_after = *after;
      }
   });
}

/// What the dialog holds.
pub fn preset() -> Option<Preset> {
   EDITOR.with_borrow(|editor| {
      editor.as_ref().map(|editor| {
         Preset {
            emoji:       editor.emoji.clone(),
            text:        editor.text.clone(),
            clear_after: editor.clear_after,
         }
      })
   })
}

pub fn draw_presets() {
   with(|editor| {
      let presets = match preset_rows() {
         Ok(presets) => presets,
         Err(err) => {
            write(Level::Warn, &format!("listing the presets: {}", err.name()));
            return;
         },
      };
      if let Some(old) = editor.presets.take() {
         editor.root.remove(&old);
      }
      if let Some(presets) = &presets {
         editor.root.insert(presets, None);
      }
      editor.presets = presets;
   });
}
