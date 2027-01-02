//! The Draft Navigator dialog.

use crate::{
   CLOSE,
   JUMP,
   PANEL,
   SEARCH,
   places::Entry,
   sunbird::plugin::ui::{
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
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      UiError,
      open_dialog,
   },
};

/// How much of a draft its preview shows, in how many lines, how tall one is
/// by its text's size, and how wide it is beside the Jump button.
const MOST: usize = 500;
const LINES: u32 = 3;
const LINE_HEIGHT: f32 = 1.4;
const WIDTH: u32 = 440;
/// How tall the list gets before it scrolls.
const HEIGHT: u32 = 400;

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

pub struct Panel {
   entries: Vec<Entry>,
   query:   String,
   root:    Node,
   count:   Node,
   list:    Node,
   _footer: Node,
   _dialog: Mounted,
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(PANEL, style)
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

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(PANEL, &words(text, size, weight, color))
}

fn button(tag: u32, label: &str, style: ButtonStyle, disabled: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled,
      }),
   )
}

/// The start of `text` its preview shows, of which three lines are drawn.
pub fn preview(text: &str) -> String {
   let mut units = 0;
   let end = text.char_indices().find_map(|(at, letter)| {
      units += letter.len_utf16();
      (units > MOST).then_some(at)
   });
   end.map_or_else(
      || text.to_owned(),
      |end| format!("{}\u{2026}", &text[..end]),
   )
}

fn row(index: u32, entry: &Entry) -> Result<Node, UiError> {
   let row = boxed(&BoxStyle {
      row: true,
      gap: 16,
      align: Align::Center,
      justify: Justify::Between,
      padding: (14, 14),
      background: Some("background-secondary".to_owned()),
      border: Some("border-subtle".to_owned()),
      border_width: 1,
      radius: 8,
      ..COLUMN
   })?;
   let details = boxed(&COLUMN)?;
   let name = boxed(&BoxStyle {
      margin: (0, 4),
      ..COLUMN
   })?;
   name.insert(&label(&entry.name, 16, 600, "text-default")?, None);
   details.insert(&name, None);
   details.insert(&label(&entry.location, 12, 400, "text-muted")?, None);
   let text = boxed(&BoxStyle {
      margin: (8, 0),
      ..COLUMN
   })?;
   let content = label(&preview(&entry.content), 16, 400, "text-default")?;
   content.set_label_lines(LINES, LINE_HEIGHT, WIDTH)?;
   text.insert(&content, None);
   details.insert(&text, None);
   row.insert(&details, None);
   row.insert(
      &button(JUMP + index, "Jump", ButtonStyle::Primary, !entry.known)?,
      None,
   );
   Ok(row)
}

impl Panel {
   pub fn open(entries: Vec<Entry>) -> Result<Self, UiError> {
      let root = boxed(&BoxStyle { gap: 12, ..COLUMN })?;
      let search = Node::create(
         SEARCH,
         &Component::Input(Input {
            initial:     String::new(),
            placeholder: "Search channels, servers, or draft text".to_owned(),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      )?;
      let _ = search.focus_input();
      root.insert(&search, None);
      let count = label("", 12, 400, "text-muted")?;
      root.insert(&count, None);
      let list = boxed(&COLUMN)?;
      root.insert(&list, None);

      let footer = Node::create(
         PANEL,
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      footer.insert(
         &button(CLOSE, "Close", ButtonStyle::Secondary, false)?,
         None,
      );
      // Filled first, so the dialog opens at its full height.
      let list = Self::draw(&entries, "", &root, &count, &list)?;
      let dialog = open_dialog(
         &Dialog {
            title:    "Draft Navigator".to_owned(),
            subtitle: None,
            size:     DialogSize::Medium,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         entries,
         query: String::new(),
         root,
         count,
         list,
         _footer: footer,
         _dialog: dialog,
      })
   }

   /// Puts the drafts that match `query` in place of `old`.
   fn draw(
      entries: &[Entry],
      query: &str,
      root: &Node,
      count: &Node,
      old: &Node,
   ) -> Result<Node, UiError> {
      let query = query.trim().to_lowercase();
      let list = boxed(&BoxStyle { gap: 8, ..COLUMN })?;
      let mut found = 0;
      for (index, entry) in (0..).zip(entries) {
         let id = entry.channel.to_string();
         if [&entry.name, &entry.location, &entry.content, &id]
            .iter()
            .any(|text| text.to_lowercase().contains(&query))
         {
            found += 1;
            list.insert(&row(index, entry)?, None);
         }
      }
      let all = entries.len();
      if found == 0 {
         let empty = boxed(&BoxStyle {
            align: Align::Center,
            padding: (16, 32),
            ..COLUMN
         })?;
         let words = if all == 0 {
            "No unsent drafts."
         } else {
            "No matching drafts."
         };
         empty.insert(&label(words, 16, 400, "text-muted")?, None);
         list.insert(&empty, None);
      }
      let number = if query.is_empty() {
         all.to_string()
      } else {
         format!("{found} of {all}")
      };
      let noun = if all == 1 { "draft" } else { "drafts" };
      count.update_label(&words(&format!("{number} {noun}"), 12, 400, "text-muted"))?;
      let scroll = Node::create(
         PANEL,
         &Component::Scroll(Scroll {
            max_height: Some(HEIGHT),
            columns:    1,
         }),
      )?;
      scroll.insert(&list, None);
      root.remove(old);
      root.insert(&scroll, None);
      Ok(scroll)
   }

   fn redraw(&mut self) -> Result<(), UiError> {
      self.list = Self::draw(
         &self.entries,
         &self.query,
         &self.root,
         &self.count,
         &self.list,
      )?;
      Ok(())
   }

   pub fn show(&mut self, entries: Vec<Entry>) -> Result<(), UiError> {
      self.entries = entries;
      self.redraw()
   }

   pub fn search(&mut self, query: &str) -> Result<(), UiError> {
      query.clone_into(&mut self.query);
      self.redraw()
   }

   /// The address of the channel of draft `index`.
   pub fn link(&self, index: u32) -> Option<String> {
      let entry = self
         .entries
         .get(usize::try_from(index).ok()?)
         .filter(|entry| entry.known)?;
      let guild = entry
         .guild
         .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
      Some(format!("discord://-/channels/{guild}/{}", entry.channel))
   }
}
