//! What the nodes of the players, the lyrics and their dialog send back, and
//! the pieces they are made of.

use crate::sunbird::plugin::{
   types::Icon,
   ui::{
      Align,
      BoxStyle,
      Button,
      ButtonStyle,
      Component,
      Image,
      Justify,
      Label,
      Node,
      UiError,
   },
};

/// Where the tags of nodes start, after those of `Hook`.
pub const FIRST: u32 = 100;
const LINKS: u32 = 1_000;
const LINES: u32 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
   Open,
   CopyName,
   CopyLink,
}

/// Something of a player that is pressed, dragged or picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
   Seek,
   Cover,
   Picture,
   OpenAlbum,
   Volume,
   Strip,
   CopyLyric,
   Provider,
   Dialog,
   Link(usize, Act),
   /// A line's time in the dialog.
   Line(usize),
}

const PLAIN: [View; 9] = [
   View::Seek,
   View::Cover,
   View::Picture,
   View::OpenAlbum,
   View::Volume,
   View::Strip,
   View::CopyLyric,
   View::Provider,
   View::Dialog,
];
const ACTS: [Act; 3] = [Act::Open, Act::CopyName, Act::CopyLink];

fn small(at: usize) -> u32 {
   u32::try_from(at).unwrap_or(0)
}

/// The tag of `view` in Spotify's or TIDAL's player.
pub fn tag(tidal: bool, view: View) -> u32 {
   let plain = |view| small(PLAIN.iter().position(|known| *known == view).unwrap_or(0));
   let (first, at) = match view {
      View::Line(line) => (LINES, small(line)),
      View::Link(link, act) => {
         let act = ACTS.iter().position(|known| *known == act).unwrap_or(0);
         (LINKS, small(link * ACTS.len() + act))
      },
      _ => (FIRST, plain(view)),
   };
   first + at * 2 + u32::from(tidal)
}

/// Whose player `tag` is in, and what of it.
pub fn of(tag: u32) -> Option<(bool, View)> {
   let split = |first: u32| ((tag - first) % 2 == 1, ((tag - first) / 2) as usize);
   Some(match tag {
      LINES.. => {
         let (tidal, at) = split(LINES);
         (tidal, View::Line(at))
      },
      LINKS.. => {
         let (tidal, at) = split(LINKS);
         (tidal, View::Link(at / ACTS.len(), ACTS[at % ACTS.len()]))
      },
      FIRST.. => {
         let (tidal, at) = split(FIRST);
         (tidal, *PLAIN.get(at)?)
      },
      _ => return None,
   })
}

pub const COLUMN: BoxStyle = BoxStyle {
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

pub const ROW: BoxStyle = BoxStyle {
   row: true,
   align: Align::Center,
   ..COLUMN
};

pub fn boxed(tag: u32, style: &BoxStyle, inside: &[&Node]) -> Result<Node, UiError> {
   let node = Node::create_box(tag, style)?;
   for child in inside {
      node.insert(child, None);
   }
   Ok(node)
}

pub fn look(text: &str, size: u32, weight: u32, color: &str, clip: bool) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip,
   }
}

pub fn label(text: &str, size: u32, weight: u32, color: &str, clip: bool) -> Result<Node, UiError> {
   Node::create_label(0, &look(text, size, weight, color, clip))
}

pub fn image(url: &str, size: u32, radius: u32) -> Result<Node, UiError> {
   let image = Node::create(
      0,
      &Component::Image(Image {
         url:    url.to_owned(),
         width:  size,
         height: size,
      }),
   )?;
   image.set_image_radius(radius)?;
   Ok(image)
}

pub fn icon(svg: String) -> Result<Node, UiError> {
   Node::create(0, &Component::Icon(Icon::Svg(svg)))
}

/// A row of a menu.
pub fn item(tag: u32, label: &str, disabled: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style: ButtonStyle::Secondary,
         active: false,
         disabled,
      }),
   )
}

/// `inside` with a menu of `rows` on a right click.
pub fn with_menu(inside: &Node, rows: &[Node]) -> Result<Node, UiError> {
   let menu = Node::create_context_menu(0)?;
   menu.insert(inside, None);
   for row in rows {
      menu.insert(row, None);
   }
   Ok(menu)
}
