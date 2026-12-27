//! How to install what TIDAL needs, on the settings page with its link.

use std::cell::RefCell;

use crate::{
   Hook,
   options,
   sunbird::plugin::{
      http::open_url,
      log::{
         Level,
         write,
      },
      ui::{
         Align,
         BoxStyle,
         Justify,
         Label,
         Mounted,
         Node,
         UiError,
         mount,
      },
   },
};

const TIDALUNA: &str = "https://github.com/Inrixia/TidaLuna#installation";
const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          8,
   align:        Align::Start,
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

thread_local! {
   static SHOWN: RefCell<Option<Mounted>> = const { RefCell::new(None) };
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Install.into(), &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

/// `text` in a box of its own.
fn boxed(text: &Node, style: BoxStyle) -> Result<Node, UiError> {
   let node = Node::create_box(Hook::Install.into(), &style)?;
   node.insert(text, None);
   Ok(node)
}

fn put() -> Result<Mounted, UiError> {
   let small = BoxStyle {
      gap: 0,
      fill: false,
      ..COLUMN
   };
   let words = Node::create_box(Hook::Install.into(), &BoxStyle {
      row: true,
      gap: 4,
      align: Align::Center,
      wrap: true,
      ..COLUMN
   })?;
   words.insert(&label("Install", 16, 400, "text-default")?, None);
   let link = boxed(&label("TidaLuna", 16, 400, "text-link")?, BoxStyle {
      pressable: true,
      ..small.clone()
   })?;
   words.insert(&link, None);
   for part in [
      "from here, then go to",
      "TidalLuna settings \u{2192}",
      "Plugin stores \u{2192}",
      "Install",
   ] {
      words.insert(&label(part, 16, 400, "text-default")?, None);
   }
   let code = boxed(
      &label("@vmohammad/api", 14, 400, "text-default")?,
      BoxStyle {
         padding: (4, 0),
         radius: 4,
         background: Some("background-mod-subtle".to_owned()),
         ..small
      },
   )?;
   words.insert(&code, None);
   let root = boxed(&label("How to install", 16, 600, "text-strong")?, COLUMN)?;
   root.insert(&words, None);
   mount(&format!("settings-page:{}", options::INSTALL), &root)
}

/// Puts the instructions in place of the notice that says the same without a
/// link.
pub fn embed() {
   match put() {
      Ok(shown) => SHOWN.set(Some(shown)),
      Err(err) => write(Level::Info, &format!("plain instructions: {}", err.name())),
   }
}

pub fn open() {
   if let Err(err) = open_url(TIDALUNA) {
      write(
         Level::Warn,
         &format!("opening TidaLuna's page: {}", err.name()),
      );
   }
}
