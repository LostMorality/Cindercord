//! The cards over Discord while a DM is being picked.

use crate::{
   Hook,
   cache::Direct,
   sunbird::plugin::ui::{
      Align,
      BoxShadow,
      BoxStyle,
      Justify,
      Label,
      Mounted,
      Node,
      UiError,
      open_dimmed_overlay,
   },
};

const CARD_WIDTH: u32 = 168;
const CARD_GAP: u32 = 12;
/// How dark Discord gets behind the panel, in percent.
const BACKDROP: u8 = 38;

const PLAIN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
   align:        Align::Center,
   justify:      Justify::Center,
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

fn frame(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(Hook::Overlay.into(), style)
}

/// A shadow straight below what casts it.
fn below(y: i32, blur: i32, color: &str) -> BoxShadow {
   BoxShadow {
      x: 0,
      y,
      blur,
      spread: 0,
      color: color.to_owned(),
      inset: false,
   }
}

/// What to draw: the page of `list` that `picked` is on, `per_page` at a time.
pub struct View<'a> {
   pub list:     &'a [Direct],
   pub picked:   usize,
   pub per_page: usize,
   pub pictures: bool,
}

impl View<'_> {
   fn card(&self, direct: &Direct, picked: bool) -> Result<Node, UiError> {
      let card = frame(&BoxStyle {
         gap: 6,
         width: Some(CARD_WIDTH),
         height: Some(95),
         radius: 10,
         background: Some("background-floating".to_owned()),
         ..PLAIN
      })?;
      if picked {
         card.set_box_shadow(&[
            BoxShadow {
               x:      0,
               y:      0,
               blur:   0,
               spread: 2,
               color:  "brand-500".to_owned(),
               inset:  true,
            },
            below(4, 12, "#00000040"),
         ])?;
      } else {
         card.set_box_shadow(&[below(2, 8, "#00000026")])?;
      }
      if let Some(url) = direct.picture.as_ref().filter(|_| self.pictures) {
         card.insert(&Node::create_avatar(Hook::Overlay.into(), url, 48)?, None);
      }
      let line = frame(&BoxStyle {
         max_width: Some(CARD_WIDTH - 16),
         margin: (8, 0),
         ..PLAIN
      })?;
      line.insert(
         &Node::create_label(Hook::Overlay.into(), &Label {
            text:    direct.name.clone(),
            size:    12,
            weight:  400,
            color:   Some("text-strong".to_owned()),
            opacity: 1.0,
            clip:    true,
         })?,
         None,
      );
      card.insert(&line, None);
      Ok(card)
   }

   fn draw(&self) -> Result<Node, UiError> {
      let all = frame(&BoxStyle {
         gap: 8,
         padding: (16, 12),
         radius: 12,
         background: Some("background-floating/85".to_owned()),
         ..PLAIN
      })?;
      all.set_box_shadow(&[below(6, 24, "#00000040")])?;
      let cards = frame(&BoxStyle {
         row: true,
         gap: CARD_GAP,
         ..PLAIN
      })?;
      let page = self.picked / self.per_page;
      let start = page * self.per_page;
      for (at, direct) in self.list.iter().enumerate().skip(start).take(self.per_page) {
         cards.insert(&self.card(direct, at == self.picked)?, None);
      }
      all.insert(&cards, None);
      let pages = self.list.len().div_ceil(self.per_page);
      if pages > 1 {
         let dots = frame(&BoxStyle {
            row: true,
            gap: 8,
            margin: (10, 0),
            ..PLAIN
         })?;
         for at in 0..pages {
            let here = at == page;
            dots.insert(
               &frame(&BoxStyle {
                  width: Some(8),
                  height: Some(8),
                  radius: 4,
                  background: Some(
                     if here {
                        "brand-500"
                     } else {
                        "interactive-muted"
                     }
                     .to_owned(),
                  ),
                  opacity: if here { 1.0 } else { 0.6 },
                  ..PLAIN
               })?,
               None,
            );
         }
         all.insert(&dots, None);
      }
      Ok(all)
   }
}

pub struct Overlay {
   _shown: Mounted,
   root:   Node,
   drawn:  Node,
}

impl Overlay {
   pub fn open(view: &View) -> Result<Self, UiError> {
      let root = frame(&PLAIN)?;
      let drawn = view.draw()?;
      root.insert(&drawn, None);
      Ok(Self {
         _shown: open_dimmed_overlay(&root, BACKDROP)?,
         root,
         drawn,
      })
   }

   pub fn show(&mut self, view: &View) -> Result<(), UiError> {
      let drawn = view.draw()?;
      self.root.insert(&drawn, Some(&self.drawn));
      self.root.remove(&self.drawn);
      self.drawn = drawn;
      Ok(())
   }
}
