//! The list of flagged words on the settings page.

use std::cell::RefCell;

use super::{
   WORDS,
   changed,
   exports::sunbird::plugin::ui_handler::Event,
   save,
   sunbird::plugin::{
      log::{
         Level,
         write,
      },
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Input,
         InputStyle,
         Justify,
         Mounted,
         Node,
         Space,
         Stack,
         Text,
         TextStyle,
         UiError,
         mount,
         open_page,
      },
   },
};

const DELETE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M15 3.999V2H9V3.999H3V5.999H21V3.999H15Z"/><path d="M5 6.99902V18.999C5 20.101 5.897 20.999 7 20.999H17C18.103 20.999 19 20.101 19 18.999V6.99902H5ZM11 17H9V11H11V17ZM15 17H13V11H15V17Z"/></svg>"#;
const STILL: u32 = 0;
/// The box of row `n` is `FIRST + n * 2`, and its button the one after.
const FIRST: u32 = 2;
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

struct Row {
   number: u32,
   node:   Node,
}

struct List {
   _mounted: Mounted,
   root:     Node,
   /// As many as there are words, in their order.
   rows:     Vec<Row>,
   next:     u32,
}

thread_local! {
   static LIST: RefCell<Option<List>> = const { RefCell::new(None) };
}

/// A box as `style` has it, or the plain one of a client without any.
fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   match Node::create_box(STILL, style) {
      Err(UiError::NotOnThisPlatform) => {
         let stack = Stack {
            gap:   Space::Sm,
            align: style.align,
            wrap:  false,
         };
         Node::create(
            STILL,
            &if style.row {
               Component::Row(stack)
            } else {
               Component::Column(stack)
            },
         )
      },
      made => made,
   }
}

fn delete(number: u32) -> Result<Node, UiError> {
   Node::create(
      FIRST + number * 2 + 1,
      &Component::Button(Button {
         label:    String::new(),
         icon:     Some(Icon::Svg(DELETE.to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   )
}

/// A word's box, with a button that takes it out unless it is the last.
fn row(number: u32, word: &str, last: bool) -> Result<Row, UiError> {
   let node = boxed(&BoxStyle {
      row: true,
      align: Align::Center,
      ..COLUMN
   })?;
   let holder = boxed(&COLUMN)?;
   let input = Node::create(
      FIRST + number * 2,
      &Component::Input(Input {
         initial:     word.to_owned(),
         placeholder: "Word".to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )?;
   holder.insert(&input, None);
   node.insert(&holder, None);
   if !last {
      node.insert(&delete(number)?, None);
   }
   Ok(Row { number, node })
}

/// Puts the list on the settings page in place of the notice `key`.
pub fn embed(key: &str) -> Result<(), UiError> {
   put(|root| mount(&format!("settings-page:{key}"), root))
}

/// The list as a page of its own, where a settings page takes none.
pub fn open() {
   if let Err(err) = put(|root| open_page("ContentWarning", root)) {
      write(Level::Warn, &format!("the list of words: {}", err.name()));
   }
}

fn put(show: impl FnOnce(&Node) -> Result<Mounted, UiError>) -> Result<(), UiError> {
   let root = boxed(&COLUMN)?;
   let title = Component::Text(Text {
      value: "Flagged Words".to_owned(),
      style: TextStyle::Heading,
      color: None,
   });
   root.insert(&Node::create(STILL, &title)?, None);
   let words = WORDS.with_borrow(Clone::clone);
   let count = words.len();
   let mut rows = Vec::with_capacity(count);
   for ((number, word), at) in (0..).zip(&words).zip(1..) {
      let row = row(number, word, at == count)?;
      root.insert(&row.node, None);
      rows.push(row);
   }
   let mounted = show(&root)?;
   LIST.set(Some(List {
      _mounted: mounted,
      root,
      next: u32::try_from(count).unwrap_or_default(),
      rows,
   }));
   Ok(())
}

impl List {
   fn typed(&mut self, at: usize, word: String) -> Result<(), UiError> {
      let last = at + 1 == self.rows.len();
      WORDS.with_borrow_mut(|words| {
         if let Some(known) = words.get_mut(at) {
            *known = word;
         }
      });
      // As in the original, the empty box at the end is not kept.
      save();
      if last {
         let number = self.rows[at].number;
         self.rows[at].node.insert(&delete(number)?, None);
         let row = row(self.next, "", true)?;
         self.next += 1;
         self.root.insert(&row.node, None);
         self.rows.push(row);
         WORDS.with_borrow_mut(|words| words.push(String::new()));
      }
      Ok(())
   }

   fn remove(&mut self, at: usize) {
      if self.rows.len() == 1 {
         return;
      }
      let row = self.rows.remove(at);
      self.root.remove(&row.node);
      WORDS.with_borrow_mut(|words| {
         if at < words.len() {
            words.remove(at);
         }
      });
      save();
   }
}

pub fn event(tag: u32, event: Event) {
   let Some(place) = tag.checked_sub(FIRST) else {
      return;
   };
   let known = LIST.with_borrow_mut(|list| {
      let Some(list) = list else {
         return false;
      };
      let Some(at) = list.rows.iter().position(|row| row.number == place / 2) else {
         return false;
      };
      match (event, place % 2) {
         (Event::Input(word), 0) => {
            if let Err(err) = list.typed(at, word) {
               write(Level::Warn, &format!("the list of words: {}", err.name()));
            }
         },
         (Event::Press, 1) => list.remove(at),
         _ => return false,
      }
      true
   });
   if known {
      changed();
   }
}
