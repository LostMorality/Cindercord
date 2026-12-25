//! The Timestamp Picker behind the chat bar button.

use crate::{
   Hook,
   date,
   shown::{
      lines,
      shown,
   },
   sunbird::plugin::{
      host::now,
      types::Icon,
      ui::{
         Align,
         BoxHover,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Input,
         InputStyle,
         Justify,
         Label,
         Mounted,
         Node,
         Space,
         Stack,
         UiError,
         open_dialog,
      },
   },
};

/// The original's picture at the 1.2 times size it is drawn in.
const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="2 2 20 20"><path fill="#000" fill-rule="evenodd" d="M19 3h-1V1h-2v2H8V1H6v2H5c-1.11 0-1.99.9-1.99 2L3 19a2 2 0 0 0 2 2h14c1.1 0 2-.9 2-2V5c0-1.1-.9-2-2-2zm0 16H5V8h14v11zM7 10h5v5H7v-5z"/></svg>"##;

const COLUMNS: usize = 3;
const FORMATS: [(Hook, char); 9] = [
   (Hook::Relative, 'R'),
   (Hook::ShortTime, 't'),
   (Hook::LongTime, 'T'),
   (Hook::ShortDate, 'd'),
   (Hook::ShortBoth, 's'),
   (Hook::ShortBothSeconds, 'S'),
   (Hook::LongDate, 'D'),
   (Hook::LongBoth, 'f'),
   (Hook::Full, 'F'),
];
const FIRST_FORMAT: char = 'f';

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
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

/// One format's button, showing the time picked in it.
struct Choice {
   hook:   Hook,
   letter: char,
   frame:  Node,
   sample: Node,
}

pub struct Picker {
   value:   String,
   format:  char,
   choices: Vec<Choice>,
   raw:     Node,
   _root:   Node,
   _footer: Node,
   _dialog: Mounted,
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(Hook::Dialog.into(), style)
}

fn words(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn heading(text: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Dialog.into(), &words(text, 16, 500, "text-strong"))
}

fn code(text: &str) -> Label {
   words(text, 14, 400, "text-default")
}

fn button(hook: Hook, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      hook.into(),
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn frame(chosen: bool) -> BoxStyle {
   let kind = if chosen { "primary" } else { "secondary" };
   BoxStyle {
      align: Align::Center,
      justify: Justify::Center,
      padding: (4, 6),
      background: Some(format!("control-{kind}-background-default")),
      radius: 8,
      hover: Some(BoxHover {
         background: Some(format!("control-{kind}-background-hover")),
         border:     None,
         opacity:    1.0,
      }),
      pressable: true,
      ..COLUMN
   }
}

fn stamp(seconds: u64, format: char) -> String {
   format!("<t:{seconds}:{format}>")
}

/// The button's words, centred on as many lines as they need.
fn sample(seconds: u64, format: char, chosen: bool) -> Result<Node, UiError> {
   let kind = if chosen { "primary" } else { "secondary" };
   let color = format!("control-{kind}-text-default");
   let sample = boxed(&BoxStyle {
      align: Align::Center,
      ..COLUMN
   })?;
   for line in lines(&shown(seconds, format)) {
      let line = Node::create_label(Hook::Dialog.into(), &words(&line, 13, 500, &color))?;
      sample.insert(&line, None);
   }
   Ok(sample)
}

/// The button that opens the picker.
pub fn opener() -> Result<Node, UiError> {
   Node::create(
      Hook::Open.into(),
      &Component::Button(Button {
         label:    "Insert Timestamp".to_owned(),
         icon:     Some(Icon::Svg(ICON.to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   )
}

impl Picker {
   pub fn open() -> Result<Self, UiError> {
      let root = boxed(&COLUMN)?;
      let field = boxed(&BoxStyle {
         margin: (0, 16),
         ..COLUMN
      })?;
      field.insert(
         &Node::create(
            Hook::Date.into(),
            &Component::Input(Input {
               initial:     String::new(),
               placeholder: "mm/dd/yyyy, hh:mm AM".to_owned(),
               style:       InputStyle::Plain,
               multiline:   false,
            }),
         )?,
         None,
      );
      root.insert(&field, None);
      let title = boxed(&BoxStyle {
         margin: (0, 8),
         ..COLUMN
      })?;
      title.insert(&heading("Format")?, None);
      root.insert(&title, None);

      let seconds = now() / 1000;
      let grid = boxed(&BoxStyle {
         gap: 8,
         margin: (0, 16),
         ..COLUMN
      })?;
      let mut choices = Vec::with_capacity(FORMATS.len());
      for formats in FORMATS.chunks(COLUMNS) {
         let row = boxed(&BoxStyle {
            row: true,
            gap: 8,
            ..COLUMN
         })?;
         for &(hook, letter) in formats {
            let frame = Node::create_box(hook.into(), &frame(letter == FIRST_FORMAT))?;
            let sample = sample(seconds, letter, letter == FIRST_FORMAT)?;
            frame.insert(&sample, None);
            row.insert(&frame, None);
            choices.push(Choice {
               hook,
               letter,
               frame,
               sample,
            });
         }
         grid.insert(&row, None);
      }
      root.insert(&grid, None);

      let line = boxed(&BoxStyle {
         row: true,
         gap: 5,
         align: Align::Center,
         ..COLUMN
      })?;
      line.insert(&heading("Raw Markdown:")?, None);
      let raw = Node::create_label(Hook::Dialog.into(), &code(&stamp(seconds, FIRST_FORMAT)))?;
      let around = boxed(&BoxStyle {
         fill: false,
         padding: (4, 2),
         background: Some("background-secondary".to_owned()),
         border: Some("border-subtle".to_owned()),
         border_width: 1,
         radius: 4,
         ..COLUMN
      })?;
      around.insert(&raw, None);
      line.insert(&around, None);
      root.insert(&line, None);

      let footer = Node::create(
         Hook::Dialog.into(),
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      footer.insert(&button(Hook::Copy, "Copy", ButtonStyle::Secondary)?, None);
      footer.insert(&button(Hook::Insert, "Insert", ButtonStyle::Primary)?, None);
      let dialog = open_dialog(
         &Dialog {
            title:    "Timestamp Picker".to_owned(),
            subtitle: None,
            size:     DialogSize::Small,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         value: String::new(),
         format: FIRST_FORMAT,
         choices,
         raw,
         _root: root,
         _footer: footer,
         _dialog: dialog,
      })
   }

   /// The time picked, or now while there is none.
   fn seconds(&self) -> u64 {
      date(&self.value).unwrap_or_else(now) / 1000
   }

   pub fn stamp(&self) -> String {
      stamp(self.seconds(), self.format)
   }

   fn draw_samples(&mut self) -> Result<(), UiError> {
      let seconds = self.seconds();
      for choice in &mut self.choices {
         let sample = sample(seconds, choice.letter, choice.letter == self.format)?;
         choice.frame.remove(&choice.sample);
         choice.frame.insert(&sample, None);
         choice.sample = sample;
      }
      Ok(())
   }

   pub fn pick_time(&mut self, value: String) -> Result<(), UiError> {
      self.value = value;
      self.draw_samples()?;
      self.raw.update_label(&code(&self.stamp()))
   }

   pub fn pick_format(&mut self, hook: Hook) -> Result<(), UiError> {
      let Some(letter) = self
         .choices
         .iter()
         .find(|choice| choice.hook == hook)
         .map(|choice| choice.letter)
      else {
         return Ok(());
      };
      self.format = letter;
      for choice in &self.choices {
         choice.frame.update_box(&frame(choice.letter == letter))?;
      }
      self.draw_samples()?;
      self.raw.update_label(&code(&self.stamp()))
   }
}
