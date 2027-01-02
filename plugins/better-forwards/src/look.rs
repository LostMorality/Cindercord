//! The nodes the footer and the dialog are made of.

use crate::{
   Hook,
   sunbird::plugin::{
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Component,
         Justify,
         Label,
         Node,
         UiError,
      },
   },
};

pub const PLAIN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
   align:        Align::Start,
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

pub fn row(gap: u32) -> BoxStyle {
   BoxStyle {
      row: true,
      gap,
      align: Align::Center,
      ..PLAIN
   }
}

pub fn put(tag: Hook, style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(tag.into(), style)
}

pub fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Still.into(), &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

/// `art` 16 pixels high in the theme variable `color`.
pub fn icon(art: Icon, color: &str) -> Result<Node, UiError> {
   let node = Node::create(Hook::Still.into(), &Component::Icon(art))?;
   // Any color makes it 16 pixels, of which the theme's then goes over it.
   node.set_active_color(Some(0))?;
   node.set_icon_color(Some(color))?;
   Ok(node)
}
