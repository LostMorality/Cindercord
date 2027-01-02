//! The list of aliases on the settings page, and the button that deletes them
//! all.

use std::cell::RefCell;

use super::aliases::{
   Alias,
   Emoji,
   normal,
   refused,
   set,
};
use crate::{
   STATE,
   change,
   exports::sunbird::plugin::ui_handler::Event,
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
         Image,
         Input,
         InputStyle,
         Justify,
         Label,
         Mounted,
         Node,
         UiError,
         mount,
      },
   },
};

pub const LIST: &str = "list";
pub const CLEAR: &str = "clearAll";

const PLAIN: u32 = 0;
pub const ASK_CLEAR: u32 = 4;
/// From here on, a tag is one of [`Act`]'s on the row of a [`number`]ed alias.
const ROWS: u32 = 2000;
const ACTS: u32 = 3;
const BAD: &str = "text-feedback-critical";

#[derive(Clone, Copy)]
enum Act {
   Edit,
   Remove,
   Type,
}

struct Editing {
   alias: String,
   typed: String,
   error: Option<Node>,
}

struct Page {
   list:     Node,
   clear:    Node,
   listed:   Vec<Node>,
   button:   Option<Node>,
   editing:  Option<Editing>,
   _mounted: [Mounted; 2],
}

thread_local! {
   static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
   /// Every alias that had a row, by its number. A number never moves to another
   /// alias, so an event still waiting when the rows change can't land on the
   /// next one.
   static NUMBERS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn number(alias: &str) -> u32 {
   let at = NUMBERS.with_borrow_mut(|known| {
      known
         .iter()
         .position(|one| one == alias)
         .unwrap_or_else(|| {
            known.push(alias.to_owned());
            known.len() - 1
         })
   });
   u32::try_from(at).unwrap_or(u32::MAX)
}

const BOX: BoxStyle = BoxStyle {
   row:          false,
   gap:          8,
   align:        Align::Stretch,
   justify:      Justify::Start,
   wrap:         false,
   fill:         false,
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

fn boxed(style: &BoxStyle, nodes: &[Node]) -> Result<Node, UiError> {
   let node = Node::create_box(PLAIN, style)?;
   for inside in nodes {
      node.insert(inside, None);
   }
   Ok(node)
}

pub fn label(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

pub fn words(text: &str, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(PLAIN, &label(text, 14, weight, color))
}

/// Words that say what is wrong, empty while nothing is.
pub fn wrong(text: &str) -> Label {
   label(text, 14, 400, BAD)
}

fn button(
   tag: u32,
   label: &str,
   icon: Option<Icon>,
   style: ButtonStyle,
   disabled: bool,
) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon,
         style,
         active: false,
         disabled,
      }),
   )
}

fn picture(emoji: &Emoji) -> Result<Node, UiError> {
   let Some(id) = emoji.id else {
      return Node::create_label(PLAIN, &label(&emoji.shown(), 17, 400, "text-default"));
   };
   let kind = if emoji.animated { "gif" } else { "png" };
   Node::create(
      PLAIN,
      &Component::Image(Image {
         url:    format!("https://cdn.discordapp.com/emojis/{id}.{kind}?size=32"),
         width:  20,
         height: 20,
      }),
   )
}

fn row(one: &Alias, editing: Option<&mut Editing>) -> Result<Node, UiError> {
   let first = ROWS.saturating_add(number(&one.alias).saturating_mul(ACTS));
   let tag = |act: Act| first.saturating_add(act as u32);
   let mut left = Vec::new();
   let editing = editing.filter(|editing| editing.alias == one.alias);
   if let Some(editing) = &editing {
      let input = Node::create(
         tag(Act::Type),
         &Component::Input(Input {
            initial:     editing.typed.clone(),
            placeholder: String::new(),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      )?;
      let _ = input.focus_input();
      let _ = input.set_input_keys(true, true);
      left.push(boxed(
         &BoxStyle {
            width: Some(180),
            ..BOX
         },
         &[input],
      )?);
   } else {
      left.push(words(&format!(":{}:", one.alias), 600, "text-default")?);
   }
   left.push(words("→", 400, "text-muted")?);
   left.push(picture(&one.emoji)?);
   left.push(words(
      &format!(":{}:", one.emoji.name),
      400,
      "text-default",
   )?);
   if let Some(editing) = editing {
      let error = Node::create_label(PLAIN, &wrong(""))?;
      left.push(boxed(&BOX, std::slice::from_ref(&error))?);
      editing.error = Some(error);
   }
   let part = BoxStyle {
      row: true,
      align: Align::Center,
      ..BOX
   };
   let pencil = Icon::Mana("Pencil".to_owned());
   let right = [
      button(tag(Act::Edit), "", Some(pencil), ButtonStyle::Secondary, false)?,
      button(tag(Act::Remove), "Remove", None, ButtonStyle::Danger, false)?,
   ];
   boxed(
      &BoxStyle {
         gap: 12,
         justify: Justify::Between,
         fill: true,
         padding: (8, 8),
         radius: 8,
         background: Some("background-secondary".to_owned()),
         ..part.clone()
      },
      &[boxed(&part, &left)?, boxed(&part, &right)?],
   )
}

impl Page {
   fn draw(&mut self, all: &[Alias]) -> Result<(), UiError> {
      let mut listed = Vec::with_capacity(all.len());
      if all.is_empty() {
         listed.push(words("No aliases set yet.", 400, "text-default")?);
      }
      for one in all {
         listed.push(row(one, self.editing.as_mut())?);
      }
      let clear = button(
         ASK_CLEAR,
         "Delete all aliases",
         None,
         ButtonStyle::Danger,
         all.is_empty(),
      )?;
      for node in self.listed.drain(..) {
         self.list.remove(&node);
      }
      for node in &listed {
         self.list.insert(node, None);
      }
      self.listed = listed;
      if let Some(old) = self.button.take() {
         self.clear.remove(&old);
      }
      self.clear.insert(&clear, None);
      self.button = Some(clear);
      Ok(())
   }
}

/// Puts both on the settings page, in place of the notices of those names.
pub fn embed() -> Result<(), UiError> {
   let list = Node::create_box(PLAIN, &BoxStyle { fill: true, ..BOX })?;
   let clear = Node::create_box(PLAIN, &BoxStyle {
      align: Align::Start,
      fill: true,
      ..BOX
   })?;
   let mounted = [
      mount(&format!("settings-page:{LIST}"), &list)?,
      mount(&format!("settings-page:{CLEAR}"), &clear)?,
   ];
   PAGE.set(Some(Page {
      list,
      clear,
      listed: Vec::new(),
      button: None,
      editing: None,
      _mounted: mounted,
   }));
   Ok(())
}

/// Draws the aliases there are now. False where the page can't hold them.
pub fn draw() -> bool {
   let all = STATE.with_borrow(|state| state.aliases.clone());
   PAGE.with_borrow_mut(|page| {
      let Some(page) = page else {
         return false;
      };
      if let Err(err) = page.draw(&all) {
         write(Level::Warn, &format!("drawing the aliases: {}", err.name()));
      }
      true
   })
}

/// Takes what happened on a row. The alias to remove, when its button was
/// pressed.
pub fn event(tag: u32, event: Event) -> Option<String> {
   let place = tag.checked_sub(ROWS)?;
   let alias =
      NUMBERS.with_borrow(|known| known.get(usize::try_from(place / ACTS).ok()?).cloned())?;
   if !STATE.with_borrow(|state| state.aliases.iter().any(|one| one.alias == alias)) {
      return None;
   }
   match (place % ACTS, event) {
      (0, Event::Press) => {
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page {
               // Not every client hears Escape, so the pencil also takes the box away
               // again.
               let open = page
                  .editing
                  .take()
                  .is_some_and(|editing| editing.alias == alias);
               page.editing = (!open).then(|| {
                  Editing {
                     typed: alias.clone(),
                     alias,
                     error: None,
                  }
               });
            }
         });
         draw();
      },
      (1, Event::Press) => return Some(alias),
      (2, Event::Input(typed)) if is_editing(&alias) => typing(typed, ""),
      (2, Event::Submit(typed)) if is_editing(&alias) => save(&alias, typed),
      (2, Event::Dismissed) if is_editing(&alias) => {
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page {
               page.editing = None;
            }
         });
         draw();
      },
      _ => {},
   }
   None
}

fn is_editing(alias: &str) -> bool {
   PAGE.with_borrow(|page| {
      page
         .as_ref()
         .and_then(|page| page.editing.as_ref())
         .is_some_and(|editing| editing.alias == alias)
   })
}

fn typing(typed: String, error: &str) {
   PAGE.with_borrow_mut(|page| {
      if let Some(editing) = page.as_mut().and_then(|page| page.editing.as_mut()) {
         editing.typed = typed;
         if let Some(node) = &editing.error {
            let _ = node.update_label(&wrong(error));
         }
      }
   });
}

fn save(alias: &str, typed: String) {
   let Some((emoji, error)) = STATE.with_borrow(|state| {
      let one = state.aliases.iter().find(|one| one.alias == alias)?;
      Some((
         one.emoji.clone(),
         refused(&typed, &one.emoji, &state.aliases),
      ))
   }) else {
      return;
   };
   if let Some(error) = error {
      typing(typed, error);
      return;
   }
   let editing = PAGE.with_borrow_mut(|page| page.as_mut()?.editing.take());
   if normal(&typed) == alias {
      draw();
      return;
   }
   if let Err(err) = change(|all| set(all, &typed, emoji)) {
      write(Level::Error, &err);
      PAGE.with_borrow_mut(|page| {
         if let Some(page) = page {
            page.editing = editing;
         }
      });
      typing(typed, "Failed to save alias.");
   }
}
