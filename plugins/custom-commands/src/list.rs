//! The cards of the registered tags on the settings page.

use std::cell::RefCell;

use crate::{
   dialog::{
      COLUMN,
      boxed,
      words,
   },
   sunbird::plugin::{
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Mounted,
         Node,
         UiError,
         mount,
      },
   },
};

/// The settings page's notice the cards are drawn in place of.
pub const PLACE: &str = "cards";
/// The buttons of the tag [`number`]ed `n` are `FIRST + n * 2`, which edits it,
/// and the one after, which deletes it.
const FIRST: u32 = 100;
const DELETE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M15 3.999V2H9V3.999H3V5.999H21V3.999H15Z"/><path d="M5 6.99902V18.999C5 20.101 5.897 20.999 7 20.999H17C18.103 20.999 19 20.101 19 18.999V6.99902H5ZM11 17H9V11H11V17ZM15 17H13V11H15V17Z"/></svg>"#;

thread_local! {
   /// Every name that had a card, by its number. A number never moves to
   /// another tag, so a press still waiting when the cards change can't land on
   /// the next one.
   static NAMES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn number(name: &str) -> u32 {
   let at = NAMES.with_borrow_mut(|names| {
      names
         .iter()
         .position(|known| known == name)
         .unwrap_or_else(|| {
            names.push(name.to_owned());
            names.len() - 1
         })
   });
   u32::try_from(at).unwrap_or(u32::MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
   Edit,
   Delete,
}

/// The name of the tag whose button has the number `tag`, and what it does.
pub fn pressed(tag: u32) -> Option<(String, Press)> {
   let at = tag.checked_sub(FIRST)?;
   let press = if at % 2 == 0 {
      Press::Edit
   } else {
      Press::Delete
   };
   let name = NAMES.with_borrow(|names| names.get(usize::try_from(at / 2).ok()?).cloned())?;
   Some((name, press))
}

pub struct List {
   _mounted: Mounted,
   root:     Node,
   cards:    Node,
}

fn button(tag: u32, icon: Icon, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: String::new(),
         icon: Some(icon),
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn cards<'a>(names: impl Iterator<Item = &'a str>) -> Result<Node, UiError> {
   let all = boxed(&BoxStyle { gap: 8, ..COLUMN })?;
   for name in names {
      let tag = FIRST.saturating_add(number(name).saturating_mul(2));
      let card = boxed(&BoxStyle {
         row: true,
         gap: 4,
         align: Align::Center,
         padding: (8, 8),
         background: Some("card-background-default".to_owned()),
         border: Some("border-subtle".to_owned()),
         border_width: 1,
         radius: 8,
         ..COLUMN
      })?;
      let title = boxed(&BoxStyle {
         padding: (8, 0),
         ..COLUMN
      })?;
      title.insert(&words(name, 16, 500, "text-default")?, None);
      card.insert(&title, None);
      let edit = Icon::Mana("Pencil".to_owned());
      card.insert(&button(tag, edit, ButtonStyle::Secondary)?, None);
      let delete = Icon::Svg(DELETE.to_owned());
      card.insert(
         &button(tag.saturating_add(1), delete, ButtonStyle::Danger)?,
         None,
      );
      all.insert(&card, None);
   }
   Ok(all)
}

impl List {
   pub fn open<'a>(names: impl Iterator<Item = &'a str>) -> Result<Self, UiError> {
      let root = boxed(&COLUMN)?;
      let cards = cards(names)?;
      root.insert(&cards, None);
      Ok(Self {
         _mounted: mount(&format!("settings-page:{PLACE}"), &root)?,
         root,
         cards,
      })
   }

   pub fn show<'a>(&mut self, names: impl Iterator<Item = &'a str>) -> Result<(), UiError> {
      let cards = cards(names)?;
      self.root.remove(&self.cards);
      self.root.insert(&cards, None);
      self.cards = cards;
      Ok(())
   }
}
