//! The dialog that asks when to send and the list of what waits.

use crate::{
   CANCEL,
   CLEAR,
   CLOSE,
   DELAY,
   DELETE,
   FIELD,
   LIST,
   Queued,
   SCHEDULE,
   SPECIFIC,
   WHEN,
   files::Loaded,
   picker::Picker,
   places::Info,
   sunbird::plugin::{
      host::now,
      types::Icon,
      ui::{
         Align,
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
         MarkupLook,
         Mounted,
         Node,
         Scroll,
         Space,
         Stack,
         UiError,
         open_dialog,
      },
   },
   time,
};

pub const CALENDAR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M19 3h-1V1h-2v2H8V1H6v2H5c-1.11 0-1.99.9-1.99 2L3 19a2 2 0 0 0 2 2h14c1.1 0 2-.9 2-2V5c0-1.1-.9-2-2-2zm0 16H5V8h14v11zM9 10H7v2h2v-2zm4 0h-2v2h2v-2zm4 0h-2v2h2v-2zm-8 4H7v2h2v-2zm4 0h-2v2h2v-2zm4 0h-2v2h2v-2z"/></svg>"##;
const TIMER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M15 1H9v2h6V1zm-4 13h2V8h-2v6zm8.03-6.61l1.42-1.42c-.43-.51-.9-.99-1.41-1.41l-1.42 1.42A8.962 8.962 0 0 0 12 4c-4.97 0-9 4.03-9 9s4.03 9 9 9 9-4.03 9-9c0-2.12-.74-4.07-1.97-5.61zM12 20c-3.87 0-7-3.13-7-7s3.13-7 7-7 7 3.13 7 7-3.13 7-7 7z"/></svg>"##;
const ERROR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path class="status-danger" fill="#f23f43" d="M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 15h-2v-2h2v2zm0-4h-2V7h2v6z"/></svg>"##;

/// The most of a message the list shows.
const MOST: usize = 200;

pub const COLUMN: BoxStyle = BoxStyle {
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

pub const LINE: BoxStyle = BoxStyle {
   row: true,
   align: Align::Center,
   ..COLUMN
};

pub fn around(tag: u32, style: &BoxStyle, children: &[&Node]) -> Result<Node, UiError> {
   let node = Node::create_box(tag, style)?;
   for child in children {
      node.insert(child, None);
   }
   Ok(node)
}

pub fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(0, &words_of(text, size, weight, color))
}

pub fn words_of(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         // Solid red, like Discord's own.
         active: style == ButtonStyle::Danger,
         disabled: false,
      }),
   )
}

fn footer(tag: u32, buttons: &[Node]) -> Result<Node, UiError> {
   let row = Node::create(
      tag,
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )?;
   for button in buttons {
      row.insert(button, None);
   }
   Ok(row)
}

fn dialog(title: &str, size: DialogSize, root: &Node, footer: &Node) -> Result<Mounted, UiError> {
   open_dialog(
      &Dialog {
         title: title.to_owned(),
         subtitle: None,
         size,
      },
      root,
      Some(footer),
   )
}

/// The dialog that asks when a message goes out.
pub struct When {
   /// The account it was opened for.
   pub account: Option<u64>,
   pub channel: u64,
   pub text:    String,
   pub files:   Vec<Loaded>,
   specific:    bool,
   delay:       String,
   picker:      Picker,
   error:       Option<String>,
   root:        Node,
   body:        Node,
   _footer:     Node,
   _dialog:     Mounted,
}

impl When {
   pub fn open(
      account: Option<u64>,
      channel: u64,
      text: String,
      files: Vec<Loaded>,
      info: &Info,
   ) -> Result<Self, UiError> {
      let target = Node::create_box(WHEN, &BoxStyle {
         gap: 10,
         padding: (12, 12),
         background: Some("background-secondary".to_owned()),
         radius: 8,
         ..LINE
      })?;
      if let Some(picture) = &info.picture {
         target.insert(&Node::create_avatar(0, picture, 32)?, None);
      }
      let words = around(
         0,
         &BoxStyle {
            gap: 4,
            wrap: true,
            ..LINE
         },
         &[
            &label("Scheduling for:", 16, 400, "text-default")?,
            &label(&info.title(), 16, 700, "text-strong")?,
         ],
      )?;
      target.insert(&words, None);
      let picker = Picker::new()?;
      let body = Self::draw(false, "5", &picker, None)?;
      let root = around(WHEN, &COLUMN, &[&target, &body])?;
      let footer = footer(WHEN, &[
         button(SCHEDULE, "Schedule", ButtonStyle::Primary)?,
         button(CANCEL, "Cancel", ButtonStyle::Secondary)?,
      ])?;
      Ok(Self {
         account,
         channel,
         text,
         files,
         specific: false,
         delay: "5".to_owned(),
         picker,
         error: None,
         _dialog: dialog("Schedule Message", DialogSize::Small, &root, &footer)?,
         root,
         body,
         _footer: footer,
      })
   }

   fn draw(
      specific: bool,
      delay: &str,
      picker: &Picker,
      error: Option<&str>,
   ) -> Result<Node, UiError> {
      let body = Node::create_box(0, &COLUMN)?;
      let heading = |text: &str| {
         around(
            0,
            &BoxStyle {
               margin: (16, 8),
               ..COLUMN
            },
            &[&label(text, 12, 700, "text-muted")?],
         )
      };
      let style = |chosen| {
         if chosen {
            ButtonStyle::Primary
         } else {
            ButtonStyle::Secondary
         }
      };
      body.insert(&heading("SCHEDULE TYPE")?, None);
      body.insert(
         &around(0, &BoxStyle { gap: 8, ..LINE }, &[
            &button(DELAY, "Delay", style(!specific))?,
            &button(SPECIFIC, "Specific Time", style(specific))?,
         ])?,
         None,
      );
      if specific {
         body.insert(&heading("DATE & TIME")?, None);
         body.insert(&picker.root, None);
      } else {
         body.insert(&heading("DELAY (MINUTES)")?, None);
         body.insert(
            &Node::create(
               FIELD,
               &Component::Input(Input {
                  initial:     delay.to_owned(),
                  placeholder: "5".to_owned(),
                  style:       InputStyle::Plain,
                  multiline:   false,
               }),
            )?,
            None,
         );
      }
      if let Some(error) = error {
         body.insert(
            &around(
               0,
               &BoxStyle {
                  gap: 10,
                  padding: (12, 12),
                  margin: (0, 16),
                  background: Some("background-feedback-critical".to_owned()),
                  radius: 5,
                  ..LINE
               },
               &[
                  &icon(ERROR, 20, 1.0)?,
                  &label(error, 14, 400, "text-default")?,
               ],
            )?,
            None,
         );
      }
      Ok(body)
   }

   fn redraw(&mut self) -> Result<(), UiError> {
      let body = Self::draw(
         self.specific,
         &self.delay,
         &self.picker,
         self.error.as_deref(),
      )?;
      self.root.remove(&self.body);
      self.root.insert(&body, None);
      self.body = body;
      Ok(())
   }

   pub fn choose(&mut self, specific: bool) -> Result<(), UiError> {
      self.specific = specific;
      self.redraw()
   }

   pub fn typed(&mut self, text: String) -> Result<(), UiError> {
      if self.specific {
         return self.picker.typed(&text);
      }
      self.delay = text;
      Ok(())
   }

   /// A press on the part `tag` of the date and time field.
   pub fn pressed(&mut self, tag: u32) -> Result<(), UiError> {
      self.picker.pressed(tag)
   }

   /// A press outside the popup of that field.
   pub fn left(&mut self) -> Result<(), UiError> {
      self.picker.left()
   }

   pub fn fail(&mut self, error: String) -> Result<(), UiError> {
      self.error = Some(error);
      self.redraw()
   }

   /// Closes it and gives back the account it was for, the channel and the
   /// files.
   pub fn close(self) -> (Option<u64>, u64, Vec<Loaded>) {
      (self.account, self.channel, self.files)
   }

   /// When the message goes out, else what is wrong with what was typed.
   pub fn at(&self) -> Result<u64, &'static str> {
      let now = now();
      if self.specific {
         self
            .picker
            .local()
            .and_then(time::utc)
            .filter(|at| *at > now)
            .ok_or("Please select a future date and time")
      } else {
         time::delay(&self.delay)
            .and_then(|delay| now.checked_add(delay))
            .ok_or("Please enter a valid delay (minimum 1 minute)")
      }
   }
}

/// The start of `text` that the list shows.
fn short(text: &str) -> String {
   let mut units = 0;
   for (at, letter) in text.char_indices() {
      units += letter.len_utf16();
      if units > MOST {
         return format!("{}...", &text[..at]);
      }
   }
   text.to_owned()
}

pub fn icon(svg: &str, size: u32, opacity: f32) -> Result<Node, UiError> {
   around(
      0,
      &BoxStyle {
         fill: false,
         width: Some(size),
         height: Some(size),
         opacity,
         ..COLUMN
      },
      &[&Node::create(
         0,
         &Component::Icon(Icon::Svg(svg.replacen(
            " viewBox",
            &format!(r#" width="{size}" height="{size}" viewBox"#),
            1,
         ))),
      )?],
   )
}

fn item(index: u32, queued: &Queued, info: &Info) -> Result<Node, UiError> {
   let name = Node::create_box(0, &BoxStyle { gap: 8, ..LINE })?;
   if let Some(picture) = &info.picture {
      name.insert(&Node::create_avatar(0, picture, 20)?, None);
   }
   name.insert(&label(&info.title(), 16, 600, "text-strong")?, None);
   let at = Node::create_markup(0, &time::stamp(queued.at))?;
   at.set_markup_look(&MarkupLook {
      centered: false,
      color:    Some("text-muted".to_owned()),
      size:     Some(12),
      weight:   None,
   })?;
   let when = around(0, &BoxStyle { gap: 4, ..LINE }, &[
      &icon(TIMER, 14, 1.0)?,
      &at,
   ])?;
   let about = around(0, &BoxStyle { gap: 4, ..COLUMN }, &[
      &name,
      &when,
      &around(
         0,
         &BoxStyle {
            margin: (4, 0),
            ..COLUMN
         },
         &[&label(&short(&queued.content), 16, 400, "text-default")?],
      )?,
   ])?;
   around(
      0,
      &BoxStyle {
         gap: 12,
         align: Align::Start,
         justify: Justify::Between,
         padding: (12, 12),
         background: Some("background-secondary".to_owned()),
         radius: 8,
         ..LINE
      },
      &[
         &about,
         &button(DELETE + index, "Delete", ButtonStyle::Danger)?,
      ],
   )
}

/// The list of what waits.
pub struct List {
   /// The messages listed, each at its Delete button's place.
   pub ids: Vec<String>,
   root:    Node,
   rows:    Node,
   footer:  Node,
   clear:   Option<Node>,
   _dialog: Mounted,
}

fn rows(items: &[(Queued, Info)]) -> Result<Node, UiError> {
   if items.is_empty() {
      return around(
         0,
         &BoxStyle {
            gap: 12,
            align: Align::Center,
            padding: (32, 48),
            ..COLUMN
         },
         &[
            &icon(CALENDAR, 48, 0.5)?,
            &label("No scheduled messages", 16, 400, "text-muted")?,
         ],
      );
   }
   let rows = Node::create_box(0, &BoxStyle { gap: 12, ..COLUMN })?;
   for (index, (queued, info)) in (0..).zip(items) {
      rows.insert(&item(index, queued, info)?, None);
   }
   let scroll = Node::create(
      0,
      &Component::Scroll(Scroll {
         max_height: Some(400),
         columns:    1,
      }),
   )?;
   scroll.insert(&rows, None);
   Ok(scroll)
}

fn ids(items: &[(Queued, Info)]) -> Vec<String> {
   items.iter().map(|(queued, _)| queued.id.clone()).collect()
}

impl List {
   pub fn open(items: &[(Queued, Info)]) -> Result<Self, UiError> {
      let rows = rows(items)?;
      let root = around(LIST, &COLUMN, &[&rows])?;
      let close = button(CLOSE, "Close", ButtonStyle::Secondary)?;
      let (footer, clear) = if items.is_empty() {
         (footer(LIST, &[close])?, None)
      } else {
         let clear = button(CLEAR, "Clear All", ButtonStyle::Danger)?;
         let footer = footer(LIST, &[])?;
         footer.insert(&clear, None);
         footer.insert(&close, None);
         (footer, Some(clear))
      };
      Ok(Self {
         ids: ids(items),
         _dialog: dialog("Scheduled Messages", DialogSize::Medium, &root, &footer)?,
         root,
         rows,
         footer,
         clear,
      })
   }

   /// Lists `items` in place of what was there.
   pub fn show(&mut self, items: &[(Queued, Info)]) -> Result<(), UiError> {
      let rows = rows(items)?;
      self.root.remove(&self.rows);
      self.root.insert(&rows, None);
      self.rows = rows;
      self.ids = ids(items);
      if items.is_empty()
         && let Some(clear) = self.clear.take()
      {
         self.footer.remove(&clear);
      }
      Ok(())
   }
}
