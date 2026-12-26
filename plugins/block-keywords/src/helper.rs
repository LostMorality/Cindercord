//! The Regex Helper: which of the patterns a sample text matches.

use std::cell::RefCell;

use crate::{
   Hook,
   Matcher,
   Options,
   entries,
   sunbird::plugin::ui::{
      Align,
      BoxStyle,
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
      Text,
      TextStyle,
      UiError,
      mount,
      open_dialog,
   },
};

struct Helper {
   text:    String,
   root:    Node,
   /// A card for each pattern, under the input.
   cards:   Node,
   /// The settings page, or a dialog of its own where that takes no nodes.
   _shown:  Mounted,
}

thread_local! {
   static HELPER: RefCell<Option<Helper>> = const { RefCell::new(None) };
}

/// How a card looks, by the theme's names for each kind.
#[derive(Clone, Copy)]
enum Look {
   Primary,
   Success,
   Warning,
   Danger,
}

impl Look {
   /// Its background, border and text.
   const fn colors(self) -> (&'static str, &'static str, &'static str) {
      match self {
         Self::Primary => ("card-background-default", "border-subtle", "text-default"),
         Self::Success => {
            (
               "background-feedback-mod-positive",
               "background-feedback-positive",
               "text-feedback-positive",
            )
         },
         Self::Warning => {
            (
               "background-feedback-mod-warning",
               "background-feedback-warning",
               "text-feedback-warning",
            )
         },
         Self::Danger => {
            (
               "background-feedback-mod-critical",
               "background-feedback-critical",
               "text-feedback-critical",
            )
         },
      }
   }
}

const fn column(gap: Space) -> Component {
   Component::Column(Stack {
      gap,
      align: Align::Stretch,
      wrap: false,
   })
}

fn label(text: &str, size: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Helper.into(), &Label {
      text: text.to_owned(),
      size,
      weight: 400,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
   // Phones have no labels.
   .or_else(|_| {
      Node::create(
         Hook::Helper.into(),
         &Component::Text(Text {
            value: text.to_owned(),
            style: TextStyle::Body,
            color: None,
         }),
      )
   })
}

fn card(text: &str, look: Look, error: Option<&str>) -> Result<Node, UiError> {
   let (background, border, color) = look.colors();
   let card = Node::create_box(Hook::Helper.into(), &BoxStyle {
      row:          true,
      gap:          16,
      align:        Align::Center,
      justify:      Justify::Between,
      wrap:         false,
      fill:         true,
      width:        None,
      min_width:    None,
      max_width:    None,
      height:       None,
      padding:      (12, 6),
      margin:       (0, 0),
      background:   Some(background.to_owned()),
      border:       Some(border.to_owned()),
      border_width: 1,
      radius:       8,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   })
   .or_else(|_| Node::create(Hook::Helper.into(), &column(Space::Xs)))?;
   card.insert(&label(text, 14, color)?, None);
   if let Some(error) = error {
      card.insert(&label(error, 12, color)?, None);
   }
   Ok(card)
}

fn cards(text: &str, options: &Options) -> Result<Node, UiError> {
   let list = Node::create(Hook::Helper.into(), &column(Space::Sm))?;
   let patterns = entries(options);
   if patterns.is_empty() {
      list.insert(&card("No patterns configured", Look::Warning, None)?, None);
   }
   for pattern in &patterns {
      let drawn = match Matcher::compile(pattern, options.use_regex, options.case_sensitive) {
         Ok(matcher) if matcher.is_match(text) => card(pattern, Look::Success, None),
         Ok(_) => card(pattern, Look::Primary, None),
         Err(err) => card(pattern, Look::Danger, Some(&err)),
      };
      list.insert(&drawn?, None);
   }
   Ok(list)
}

/// The input and the cards under it, inside `root`.
fn fill(root: &Node, options: &Options) -> Result<Node, UiError> {
   root.insert(
      &Node::create(
         Hook::TestInput.into(),
         &Component::Input(Input {
            initial:     String::new(),
            placeholder: "Input to test...".to_owned(),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      )?,
      None,
   );
   let cards = cards("", options)?;
   root.insert(&cards, None);
   Ok(cards)
}

/// Puts the helper's card on the settings page in place of the notice `key`,
/// where it stays until [`close`].
pub fn embed(key: &str, options: &Options) -> Result<(), UiError> {
   if HELPER.with_borrow(Option::is_some) {
      return Ok(());
   }
   let root = Node::create_box(Hook::Helper.into(), &BoxStyle {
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
      padding:      (12, 12),
      margin:       (0, 0),
      background:   Some("card-background-default".to_owned()),
      border:       Some("border-subtle".to_owned()),
      border_width: 1,
      radius:       8,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   })?;
   root.insert(
      &Node::create_label(Hook::Helper.into(), &Label {
         text:    "Regex Helper".to_owned(),
         size:    16,
         weight:  600,
         color:   Some("text-strong".to_owned()),
         opacity: 1.0,
         clip:    false,
      })?,
      None,
   );
   let cards = fill(&root, options)?;
   let shown = mount(&format!("settings-page:{key}"), &root)?;
   HELPER.set(Some(Helper {
      text: String::new(),
      root,
      cards,
      _shown: shown,
   }));
   Ok(())
}

pub fn open(options: &Options) -> Result<(), UiError> {
   close();
   let root = Node::create(Hook::Helper.into(), &column(Space::Sm))?;
   let cards = fill(&root, options)?;
   let dialog = open_dialog(
      &Dialog {
         title:    "Regex Helper".to_owned(),
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )?;
   HELPER.set(Some(Helper {
      text: String::new(),
      root,
      cards,
      _shown: dialog,
   }));
   Ok(())
}

pub fn close() {
   HELPER.set(None);
}

/// Shows what `text` matches.
pub fn test(text: String, options: &Options) {
   HELPER.with_borrow_mut(|helper| {
      if let Some(helper) = helper {
         helper.text = text;
      }
   });
   redraw(options);
}

/// Draws the cards anew, if the helper is open.
pub fn redraw(options: &Options) {
   HELPER.with_borrow_mut(|helper| {
      if let Some(helper) = helper
         && let Ok(drawn) = cards(&helper.text, options)
      {
         helper.root.remove(&helper.cards);
         helper.root.insert(&drawn, None);
         helper.cards = drawn;
      }
   });
}
