//! The dictionary on the settings page.

use std::cell::RefCell;

use crate::{
   LICENSE_NOTE,
   PANEL,
   State,
   sunbird::plugin::{
      log::{
         Level,
         write,
      },
      ui::{
         Align,
         BoxHover,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Input,
         InputStyle,
         Justify,
         Label,
         Mounted,
         Node,
         Scroll,
         UiError,
         mount,
      },
   },
};

const STILL: u32 = 0;
const RETRY: u32 = 1;
const NEW_WORD: u32 = 2;
const ADD: u32 = 3;
const SEARCH: u32 = 4;
const IMPORT: u32 = 5;
const EXPORT: u32 = 6;
const FORGET: u32 = 7;
/// The remove button of the `n`th word shown is `WORD + n`.
const WORD: u32 = 1000;
const NEVER: u32 = 2000;
const MAX_SHOWN: usize = 300;
const SEARCH_FROM: usize = 12;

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

const LINE: BoxStyle = BoxStyle {
   row: true,
   gap: 8,
   align: Align::Center,
   margin: (12, 12),
   ..COLUMN
};

/// What a press or a keystroke in the panel asks for.
pub enum Ask {
   Add(String),
   Remove(String),
   Unblock(String),
   Retry,
   Import,
   Export,
   Forget,
   Nothing,
}

struct Panel {
   status:   Node,
   input:    Node,
   add:      Node,
   search:   Node,
   words:    Node,
   buttons:  Node,
   note:     Node,
   never:    Node,
   /// The search box while there are enough words for one.
   field:    Option<Node>,
   typed:    String,
   filter:   String,
   /// The words whose remove buttons are on screen, by place.
   shown:    Vec<String>,
   blocked:  Vec<String>,
   _mounted: Mounted,
}

thread_local! {
   static SHOWN: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

fn text(value: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(STILL, &Label {
      text: value.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

fn button(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled,
   })
}

fn input(tag: u32, placeholder: String) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Input(Input {
         initial: String::new(),
         placeholder,
         style: InputStyle::Plain,
         multiline: false,
      }),
   )
}

/// Puts `children` in a box in place of what `slot` held.
fn fill(slot: &mut Node, parent: &Node, style: &BoxStyle, children: &[Node]) -> Result<(), UiError> {
   let new = Node::create_box(STILL, style)?;
   for child in children {
      new.insert(child, None);
   }
   parent.insert(&new, Some(&*slot));
   parent.remove(slot);
   *slot = new;
   Ok(())
}

/// `n` with a comma between every three digits.
pub fn grouped(n: u64) -> String {
   let digits = n.to_string();
   let mut out = String::with_capacity(digits.len() + digits.len() / 3);
   for (i, digit) in digits.chars().enumerate() {
      if i > 0 && (digits.len() - i) % 3 == 0 {
         out.push(',');
      }
      out.push(digit);
   }
   out
}

fn chip(tag: u32, word: &str) -> Result<Node, UiError> {
   let remove = Node::create_box(tag, &BoxStyle {
      align: Align::Center,
      justify: Justify::Center,
      fill: false,
      width: Some(18),
      height: Some(18),
      radius: 9,
      hover: Some(BoxHover {
         background: Some("interactive-background-hover".to_owned()),
         border:     None,
         opacity:    1.0,
      }),
      pressable: true,
      ..COLUMN
   })?;
   remove.insert(&text("\u{d7}", 14, 400, "text-muted")?, None);
   let chip = Node::create_box(STILL, &BoxStyle {
      row: true,
      gap: 4,
      align: Align::Center,
      fill: false,
      padding: (4, 2),
      background: Some("background-mod-normal".to_owned()),
      radius: 999,
      ..COLUMN
   })?;
   // The word's side has 6 pixels more room than the button's.
   let room = Node::create_box(STILL, &BoxStyle {
      fill: false,
      width: Some(2),
      ..COLUMN
   })?;
   chip.insert(&room, None);
   chip.insert(&text(word, 14, 400, "text-default")?, None);
   chip.insert(&remove, None);
   Ok(chip)
}

/// The first words as chips, and how many more there are.
fn chips(first: u32, words: &[String]) -> Result<Node, UiError> {
   let row = Node::create_box(STILL, &BoxStyle {
      row: true,
      gap: 6,
      align: Align::Center,
      wrap: true,
      ..COLUMN
   })?;
   for (tag, word) in (first..).zip(words.iter().take(MAX_SHOWN)) {
      row.insert(&chip(tag, word)?, None);
   }
   if words.len() > MAX_SHOWN {
      let more = format!("and {} more", words.len() - MAX_SHOWN);
      row.insert(&text(&more, 14, 400, "text-muted")?, None);
   }
   let scroll = Node::create(
      STILL,
      &Component::Scroll(Scroll {
         max_height: Some(240),
         columns:    1,
      }),
   )?;
   scroll.insert(&row, None);
   Ok(scroll)
}

/// The dictionary in the order a reader looks words up.
pub fn sorted(words: &[String]) -> Vec<String> {
   let mut words = words.to_vec();
   words.sort_by_cached_key(|word| (word.to_lowercase(), std::cmp::Reverse(word.clone())));
   words
}

const SPACED: BoxStyle = BoxStyle {
   margin: (12, 12),
   ..COLUMN
};

impl Panel {
   fn open(root: &Node) -> Result<Self, UiError> {
      let head = Node::create_box(STILL, &BoxStyle {
         gap: 4,
         margin: (0, 4),
         ..COLUMN
      })?;
      head.insert(&text("Your dictionary", 16, 500, "text-strong")?, None);
      let about = "Words here are never changed, and they show up as suggestions.";
      head.insert(&text(about, 14, 400, "text-default")?, None);
      root.insert(&head, None);
      let place = || -> Result<Node, UiError> {
         let node = Node::create_box(STILL, &COLUMN)?;
         root.insert(&node, None);
         Ok(node)
      };
      let status = place()?;
      let line = Node::create_box(STILL, &LINE)?;
      let wide = Node::create_box(STILL, &COLUMN)?;
      let input = input(NEW_WORD, "Add a word".to_owned())?;
      let _ = input.set_input_keys(true, false);
      wide.insert(&input, None);
      line.insert(&wide, None);
      let add = Node::create(ADD, &button("Add", ButtonStyle::Primary, true))?;
      line.insert(&add, None);
      root.insert(&line, None);
      let (search, words, buttons, note, never) = (place()?, place()?, place()?, place()?, place()?);
      let credit = Node::create_box(STILL, &BoxStyle {
         margin: (20, 0),
         ..COLUMN
      })?;
      credit.insert(&text(LICENSE_NOTE, 12, 400, "text-muted")?, None);
      root.insert(&credit, None);
      Ok(Self {
         status,
         input,
         add,
         search,
         words,
         buttons,
         note,
         never,
         field: None,
         typed: String::new(),
         filter: String::new(),
         shown: Vec::new(),
         blocked: Vec::new(),
         _mounted: mount(&format!("settings-page:{PANEL}"), root)?,
      })
   }

   fn show_status(&mut self, root: &Node, state: &State) -> Result<(), UiError> {
      let list = if state.engine.is_full() {
         "the full English word list"
      } else {
         "the built in starter list"
      };
      let mut line = format!("Using {list}.");
      if state.fixed > 0 {
         let typos = if state.fixed == 1 { "typo" } else { "typos" };
         line.push_str(&format!(" Fixed {} {typos} so far.", grouped(state.fixed)));
      }
      if state.lists_failed {
         line.push_str(" Some word lists couldn't be downloaded, so suggestions are more limited.");
      }
      let mut children = vec![text(&line, 14, 400, "text-muted")?];
      if state.lists_failed {
         let again = Node::create_box(RETRY, &BoxStyle {
            fill: false,
            hover: Some(BoxHover {
               background: None,
               border:     None,
               opacity:    0.8,
            }),
            pressable: true,
            ..COLUMN
         })?;
         again.insert(&text("Try again", 16, 400, "text-link")?, None);
         children.push(again);
      }
      let style = BoxStyle {
         align: Align::Start,
         ..SPACED
      };
      fill(&mut self.status, root, &style, &children)
   }

   fn show_words(&mut self, root: &Node, state: &State) -> Result<(), UiError> {
      let words = sorted(&state.words);
      let searched = words.len() > SEARCH_FROM;
      if searched {
         let placeholder = format!("Search {} words", words.len());
         let field = input(SEARCH, placeholder)?;
         if !self.filter.is_empty() {
            field.set_input(&self.filter);
         }
         fill(&mut self.search, root, &SPACED, std::slice::from_ref(&field))?;
         self.field = Some(field);
      } else if self.field.take().is_some() {
         fill(&mut self.search, root, &COLUMN, &[])?;
      }
      self.show_chips(root, words)?;
      let buttons = [
         (IMPORT, "Import", ButtonStyle::Secondary, false),
         (EXPORT, "Export", ButtonStyle::Secondary, state.words.is_empty()),
         (FORGET, "Forget learned typing", ButtonStyle::Danger, false),
      ]
      .into_iter()
      .map(|(tag, label, style, disabled)| Node::create(tag, &button(label, style, disabled)))
      .collect::<Result<Vec<_>, _>>()?;
      fill(&mut self.buttons, root, &LINE, &buttons)?;

      self.blocked.clone_from(&state.blocked);
      self.blocked.sort();
      if self.blocked.is_empty() {
         return fill(&mut self.never, root, &COLUMN, &[]);
      }
      let title = text("Never suggested", 14, 600, "text-default")?;
      let style = BoxStyle { gap: 24, ..SPACED };
      fill(&mut self.never, root, &style, &[title, chips(NEVER, &self.blocked)?])
   }

   fn show_chips(&mut self, root: &Node, mut words: Vec<String>) -> Result<(), UiError> {
      let searching = words.len() > SEARCH_FROM && !self.filter.is_empty();
      if searching {
         let wanted = self.filter.to_lowercase();
         words.retain(|word| word.to_lowercase().contains(&wanted));
      }
      self.shown = words;
      let content = if !self.shown.is_empty() {
         chips(WORD, &self.shown)?
      } else if searching {
         text("No words match.", 14, 400, "text-muted")?
      } else {
         text("No words yet. Right click a suggestion to add one.", 14, 400, "text-muted")?
      };
      fill(&mut self.words, root, &SPACED, &[content])
   }

   fn show_note(&mut self, root: &Node, note: &str) -> Result<(), UiError> {
      if note.is_empty() {
         return fill(&mut self.note, root, &COLUMN, &[]);
      }
      let note = text(note, 14, 400, "text-muted")?;
      fill(&mut self.note, root, &SPACED, &[note])
   }

   /// Lets the Add button be pressed once there is something to add.
   fn sync_add(&self) -> Result<(), UiError> {
      let empty = self.typed.trim().is_empty();
      self.add.update(&button("Add", ButtonStyle::Primary, empty))
   }
}

thread_local! {
   static ROOT: RefCell<Option<Node>> = const { RefCell::new(None) };
}

fn with(what: impl FnOnce(&mut Panel, &Node) -> Result<(), UiError>) {
   ROOT.with_borrow(|root| {
      SHOWN.with_borrow_mut(|panel| {
         if let (Some(root), Some(panel)) = (root, panel)
            && let Err(err) = what(panel, root)
         {
            write(Level::Warn, &format!("the dictionary panel: {}", err.name()));
         }
      });
   });
}

/// Puts the dictionary on the settings page.
pub fn open(state: &State) {
   let opened = Node::create_box(STILL, &COLUMN).and_then(|root| Ok((Panel::open(&root)?, root)));
   match opened {
      Ok((panel, root)) => {
         SHOWN.set(Some(panel));
         ROOT.set(Some(root));
         update(state);
      },
      Err(err) => write(Level::Warn, &format!("no dictionary panel: {}", err.name())),
   }
}

/// Draws what changed in `state`.
pub fn update(state: &State) {
   status(state);
   with(|panel, root| panel.show_words(root, state));
}

pub fn status(state: &State) {
   with(|panel, root| panel.show_status(root, state));
}

pub fn note(note: &str) {
   with(|panel, root| panel.show_note(root, note));
}

/// A press at `tag`.
pub fn pressed(tag: u32) -> Ask {
   let mut ask = Ask::Nothing;
   with(|panel, root| {
      let at = |first: u32| tag.checked_sub(first).and_then(|at| usize::try_from(at).ok());
      ask = match tag {
         RETRY => Ask::Retry,
         ADD => {
            panel.show_note(root, "")?;
            panel.input.set_input("");
            let typed = std::mem::take(&mut panel.typed);
            panel.sync_add()?;
            Ask::Add(typed)
         },
         IMPORT => Ask::Import,
         EXPORT => Ask::Export,
         FORGET => Ask::Forget,
         NEVER.. => {
            at(NEVER)
               .and_then(|at| panel.blocked.get(at))
               .map_or(Ask::Nothing, |word| Ask::Unblock(word.clone()))
         },
         WORD.. => {
            at(WORD)
               .and_then(|at| panel.shown.get(at))
               .map_or(Ask::Nothing, |word| Ask::Remove(word.clone()))
         },
         _ => Ask::Nothing,
      };
      Ok(())
   });
   ask
}

/// Enter in the box at `tag`.
pub fn submitted(tag: u32) -> Ask {
   if tag == NEW_WORD {
      pressed(ADD)
   } else {
      Ask::Nothing
   }
}

/// `typed` stands in the box at `tag` now.
pub fn typed(tag: u32, typed: String, state: &State) {
   with(|panel, root| {
      match tag {
         NEW_WORD => {
            panel.typed = typed;
            panel.sync_add()
         },
         SEARCH => {
            panel.filter = typed;
            panel.show_chips(root, sorted(&state.words))
         },
         _ => Ok(()),
      }
   });
}
