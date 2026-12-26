//! The palette's own look: its colors and the pieces its pages share.

use crate::{
   commands::Picture,
   icons::Glyph,
   sunbird::plugin::ui::{
      Align,
      BoxHover,
      BoxStyle,
      Component,
      Input,
      InputStyle,
      Justify,
      Label,
      Node,
      Scroll,
      UiError,
   },
};

pub const BACKGROUND: &str = "#111114";
pub const ELEVATED: &str = "#0e0e11";
pub const FOOTER: &str = "#151518";
pub const TEXT: &str = "#a0a0a0";
pub const BRIGHT: &str = "#f0f0f0";
pub const MUTED: &str = "#6b6b6b";
pub const RAISED: &str = "#1c1c20";
pub const SOFT: &str = "#252528";
pub const SELECTION: &str = "#2a2a2e";
pub const HAIRLINE: &str = "#ffffff1f";

pub const WIDTH: u32 = 680;

pub const BOX: BoxStyle = BoxStyle {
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
   ..BOX
};

pub type Drawn = Result<Node, UiError>;

pub fn some(color: &str) -> Option<String> {
   Some(color.to_owned())
}

pub fn boxed(style: &BoxStyle) -> Drawn {
   Node::create_box(0, style)
}

/// A box around `children`.
pub fn around(style: &BoxStyle, children: &[Node]) -> Drawn {
   let node = boxed(style)?;
   for child in children {
      node.insert(child, None);
   }
   Ok(node)
}

pub fn words(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: some(color),
      opacity: 1.0,
      clip: false,
   }
}

pub fn label(text: &str, size: u32, weight: u32, color: &str) -> Drawn {
   Node::create_label(0, &words(text, size, weight, color))
}

/// One line of text that is cut off where it doesn't fit.
pub fn line(text: &str, size: u32, weight: u32, color: &str) -> Drawn {
   Node::create_label(0, &Label {
      clip: true,
      ..words(text, size, weight, color)
   })
}

pub fn rule() -> Drawn {
   boxed(&BoxStyle {
      height: Some(1),
      background: some(HAIRLINE),
      ..BOX
   })
}

pub fn glyph(glyph: Glyph, color: &str) -> Drawn {
   Node::create(0, &Component::Icon(glyph.icon(color)))
}

/// An icon on its raised square.
pub fn chip(icon: Option<&Picture>, size: u32, color: &str) -> Drawn {
   let chip = boxed(&BoxStyle {
      align: Align::Center,
      justify: Justify::Center,
      fill: false,
      width: Some(size),
      min_width: Some(size),
      height: Some(size),
      background: some(RAISED),
      radius: if size > 22 { 7 } else { 6 },
      ..BOX
   })?;
   match icon {
      Some(Picture::Glyph(icon)) => chip.insert(&glyph(*icon, color)?, None),
      Some(Picture::Url(url)) => chip.insert(&Node::create_avatar(0, url, size)?, None),
      None => {},
   }
   Ok(chip)
}

pub fn hovered(color: &str) -> Option<BoxHover> {
   Some(BoxHover {
      background: some(color),
      border:     None,
      opacity:    1.0,
   })
}

/// `keys` as the palette and its hotkeys show them.
pub fn keys(keys: &[String], mac: bool) -> Drawn {
   let row = boxed(&BoxStyle {
      gap: 3,
      fill: false,
      ..LINE
   })?;
   for key in keys {
      let name = match key.as_str() {
         "ctrl" if mac => "\u{2318}".to_owned(),
         "shift" if mac => "\u{21e7}".to_owned(),
         "alt" if mac => "\u{2325}".to_owned(),
         "enter" => "\u{21b5}".to_owned(),
         "up" => "\u{2191}".to_owned(),
         "down" => "\u{2193}".to_owned(),
         "left" => "\u{2190}".to_owned(),
         "right" => "\u{2192}".to_owned(),
         "backspace" => "\u{232b}".to_owned(),
         "escape" => "esc".to_owned(),
         key => {
            let mut letters = key.chars();
            letters
               .next()
               .map(|first| first.to_uppercase().chain(letters).collect())
               .unwrap_or_default()
         },
      };
      let cap = boxed(&BoxStyle {
         align: Align::Center,
         justify: Justify::Center,
         fill: false,
         min_width: Some(19),
         height: Some(19),
         padding: (5, 0),
         background: some(SOFT),
         radius: 5,
         ..BOX
      })?;
      cap.insert(&label(&name, 11, 400, TEXT)?, None);
      row.insert(&cap, None);
   }
   Ok(row)
}

pub fn input(tag: u32, initial: &str, placeholder: &str, multiline: bool) -> Drawn {
   Node::create(
      tag,
      &Component::Input(Input {
         initial: initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style: InputStyle::Plain,
         multiline,
      }),
   )
}

/// `rows` in a column that scrolls past `height`.
pub fn scrolled(rows: &Node, height: u32) -> Drawn {
   let scroll = Node::create(
      0,
      &Component::Scroll(Scroll {
         max_height: Some(height),
         columns:    1,
      }),
   )?;
   scroll.insert(rows, None);
   Ok(scroll)
}

/// Where one drawing at a time goes.
pub struct Slot {
   pub place: Node,
   held:      Option<Node>,
}

impl Slot {
   pub fn new() -> Result<Self, UiError> {
      Self::styled(&BOX)
   }

   pub fn styled(style: &BoxStyle) -> Result<Self, UiError> {
      Ok(Self {
         place: boxed(style)?,
         held:  None,
      })
   }

   pub fn put(&mut self, node: Option<Node>) {
      if let Some(old) = self.held.take() {
         self.place.remove(&old);
      }
      if let Some(node) = &node {
         self.place.insert(node, None);
      }
      self.held = node;
   }
}

/// How the window of rows that is drawn moves so that `selected` is in it.
pub fn follow(first: usize, selected: usize, visible: usize) -> usize {
   if selected < first {
      selected
   } else {
      first.max((selected + 1).saturating_sub(visible))
   }
}
