//! The preview in the file card itself: a chevron at its bottom that opens the
//! list over it, drawn with the original's own sizes and colors.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
};

use sunbird_sdk::BoxPlace;

use super::{
   DOWN,
   FOLDER,
   Hook,
   Kind,
   LINK,
   MAX_ENTRIES,
   MUTED,
   PREVIEWS,
   State,
   UP,
   Zip,
   format_bytes,
   sunbird::plugin::{
      host::sleep,
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Component,
         Justify,
         Label,
         Mounted,
         Node,
         Reveal,
         UiError,
         mount_in_box,
         set_hover_color,
         set_reveal,
         set_underline,
      },
   },
   visible,
};

/// How long the list takes to open or close.
const MOVES_MS: u32 = 180;
const HOVERED_SEGMENT: &str = "text-link-low-saturation";
/// The room above the preview while it is closed, and with its list there.
const CLOSED_TOP: u32 = 4;
const OPEN_TOP: u32 = 14;
const FONT: u32 = 14;
/// Above and below a line of text, which make it 20 pixels high.
const LEADING: u32 = 1;
const LINE: u32 = 20;

/// What a press in a card does.
#[derive(Clone, PartialEq, Eq)]
pub enum Press {
   Toggle,
   /// Goes to the folder at this path.
   Go(String),
   File(usize),
}

struct Card {
   url:      String,
   root:     Node,
   list:     Node,
   /// What is in the list, while the preview is open or closing.
   body:     Option<Node>,
   height:   u32,
   icon:     Node,
   /// How often it was to [`settle`].
   turn:     u32,
   _mounted: Mounted,
}

#[derive(Default)]
struct Presses {
   next: u32,
   by:   HashMap<u32, (u64, usize, Press)>,
}

thread_local! {
   static CARDS: RefCell<HashMap<(u64, usize), Card>> = RefCell::default();
   static PRESSES: RefCell<Presses> = RefCell::default();
   static REFUSED: Cell<bool> = const { Cell::new(false) };
}

fn plain() -> BoxStyle {
   BoxStyle {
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
   }
}

fn outer(top: u32) -> BoxStyle {
   BoxStyle {
      fill: true,
      align: Align::Center,
      margin: (top, 0),
      ..plain()
   }
}

fn icon(svg: &str) -> Component {
   Component::Icon(Icon::Svg(svg.to_owned()))
}

fn small_icon(svg: &str) -> Result<Node, UiError> {
   let node = Node::create(Hook::Still.into(), &icon(svg))?;
   // Any color makes it 16 pixels, of which the theme's then goes over it.
   node.set_active_color(Some(0))?;
   node.set_icon_color(Some(MUTED))?;
   Ok(node)
}

fn label(text: &str, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Still.into(), &Label {
      text:    text.to_owned(),
      size:    FONT,
      weight:  400,
      color:   Some(color.to_owned()),
      opacity: 1.0,
      clip:    false,
   })
}

fn tag(card: (u64, usize), press: Press) -> u32 {
   PRESSES.with_borrow_mut(|presses| {
      let slot = presses.next;
      presses.next = presses.next.wrapping_add(1) % Hook::SLOTS;
      presses.by.insert(slot, (card.0, card.1, press));
      Hook::Slot(slot).into()
   })
}

/// The message, the ZIP's place on it and what to do for a press on `slot`.
pub fn pressed(slot: u32) -> Option<(u64, usize, Press)> {
   PRESSES.with_borrow(|presses| presses.by.get(&slot).cloned())
}

/// One line of text of the list, `press` done by a click on it.
fn line(card: (u64, usize), press: Option<Press>, fill: bool) -> Result<Node, UiError> {
   let pressable = press.is_some();
   let tag = press.map_or_else(|| Hook::Still.into(), |press| tag(card, press));
   Node::create_box(tag, &BoxStyle {
      row: true,
      fill,
      padding: (0, LEADING),
      pressable,
      ..plain()
   })
}

fn say(text: &str) -> Result<Node, UiError> {
   let row = line((0, 0), None, true)?;
   row.insert(&label(text, MUTED)?, None);
   Ok(row)
}

fn breadcrumb(card: (u64, usize), path: &str) -> Result<Node, UiError> {
   let row = Node::create_box(Hook::Still.into(), &BoxStyle {
      row: true,
      gap: 4,
      align: Align::Center,
      margin: (0, 4),
      ..plain()
   })?;
   row.insert(&small_icon(FOLDER)?, None);
   let still = |text: &str| {
      let segment = line(card, None, false)?;
      segment.insert(&label(text, MUTED)?, None);
      Ok::<_, UiError>(segment)
   };
   if path.is_empty() {
      row.insert(&still("/")?, None);
      return Ok(row);
   }
   let link = |text: &str, to: String| {
      let segment = line(card, Some(Press::Go(to)), false)?;
      let label = label(text, LINK)?;
      set_underline(&label, Some(LINK))?;
      segment.insert(&label, None);
      let _ = set_hover_color(&segment, Some(HOVERED_SEGMENT));
      Ok::<_, UiError>(segment)
   };
   row.insert(&link("/", String::new())?, None);
   let mut above = String::new();
   let mut parts = path.split('/').peekable();
   while let Some(part) = parts.next() {
      if parts.peek().is_none() {
         row.insert(&still(&format!("{part}/"))?, None);
      } else {
         above.push_str(part);
         row.insert(&link(part, above.clone())?, None);
         above.push('/');
      }
   }
   Ok(row)
}

fn files(body: &Node, card: (u64, usize), zip: &Zip, path: &str) -> Result<u32, UiError> {
   let (folders, files) = visible(&zip.entries, path);
   if folders.is_empty() && files.is_empty() {
      body.insert(&say("This folder is empty.")?, None);
      return Ok(LINE);
   }
   let lines = u32::try_from(folders.len() + files.len()).unwrap_or(u32::MAX);
   for folder in folders {
      let to = if path.is_empty() {
         folder.to_owned()
      } else {
         format!("{path}/{folder}")
      };
      let row = line(card, Some(Press::Go(to)), true)?;
      set_underline(&row, Some(LINK))?;
      row.insert(&label(&format!("{folder}/"), LINK)?, None);
      body.insert(&row, None);
   }
   for file in files {
      let entry = &zip.entries[file];
      let shows = entry.kind != Kind::Unsupported;
      let row = line(card, shows.then_some(Press::File(file)), true)?;
      if shows {
         set_underline(&row, Some(LINK))?;
      }
      let color = if shows { LINK } else { MUTED };
      row.insert(&label(&entry.name, color)?, None);
      let size = format!(" ({})", format_bytes(entry.packed.size));
      row.insert(&label(&size, MUTED)?, None);
      body.insert(&row, None);
   }
   Ok(lines.saturating_mul(LINE))
}

/// The list as it is by now, and about how high it is.
fn body(card: (u64, usize), state: Option<&State>, path: &str) -> Result<(Node, u32), UiError> {
   let body = Node::create_box(Hook::Still.into(), &BoxStyle {
      fill: true,
      ..plain()
   })?;
   let said = match state {
      None | Some(State::Pending) => "Loading ZIP preview...",
      Some(State::Failed(why)) => why,
      Some(State::Ready(zip)) if zip.entries.is_empty() => "This ZIP is empty.",
      Some(State::Ready(zip)) => {
         body.insert(&breadcrumb(card, path)?, None);
         let mut height = LINE + 4;
         if zip.truncated {
            body.insert(
               &say(&format!("Only showing first {MAX_ENTRIES} entries."))?,
               None,
            );
            height += LINE;
         }
         height = height.saturating_add(files(&body, card, zip, path)?);
         return Ok((body, height));
      },
   };
   body.insert(&say(said)?, None);
   Ok((body, LINE))
}

fn mount(key: (u64, usize), file: u64, url: &str) -> Result<Card, UiError> {
   let root = Node::create_box(Hook::Still.into(), &outer(CLOSED_TOP))?;
   let list = Node::create_box(Hook::Still.into(), &BoxStyle {
      fill: true,
      ..plain()
   })?;
   set_reveal(
      &list,
      Some(Reveal {
         open:   false,
         height: 0,
         ms:     MOVES_MS,
      }),
   )?;
   let toggle = Node::create_box(tag(key, Press::Toggle), &BoxStyle {
      row: true,
      align: Align::Center,
      justify: Justify::Center,
      width: Some(48),
      height: Some(18),
      pressable: true,
      ..plain()
   })?;
   let icon = small_icon(DOWN)?;
   toggle.insert(&icon, None);
   let _ = set_hover_color(&toggle, Some(LINK));
   root.insert(&list, None);
   root.insert(&toggle, None);
   let on = format!("file-card-{}-{file}", key.0);
   let place = BoxPlace {
      on: &on,
      wrap: true,
      ..BoxPlace::default()
   };
   let mounted = mount_in_box(&place.json(), &root)?;
   Ok(Card {
      url: url.to_owned(),
      root,
      list,
      body: None,
      height: 0,
      icon,
      turn: 0,
      _mounted: mounted,
   })
}

/// Puts a preview in the card of ZIP `file`, the one at `key`. Whether the
/// client can.
pub fn show(key: (u64, usize), file: u64, url: &str) -> bool {
   let known = CARDS.with_borrow(|cards| cards.get(&key).is_some_and(|card| card.url == url));
   if known {
      return true;
   }
   let card = match mount(key, file, url) {
      Ok(card) => card,
      Err(_) => {
         REFUSED.set(true);
         return false;
      },
   };
   CARDS.with_borrow_mut(|cards| cards.insert(key, card));
   refresh(key.0);
   true
}

/// Whether a card was refused, after which previews go under the message.
pub fn refused() -> bool {
   REFUSED.get()
}

fn update(key: (u64, usize), card: &mut Card) -> Result<(), UiError> {
   PRESSES.with_borrow_mut(|presses| {
      presses
         .by
         .retain(|_, (message, at, press)| (*message, *at) != key || *press == Press::Toggle);
   });
   let made = PREVIEWS.with_borrow(|previews| {
      let shown = previews
         .shown
         .get(&key)
         .filter(|shown| shown.open && shown.url == card.url)?;
      Some(body(key, previews.zips.get(&card.url), &shown.path))
   });
   let open = made.is_some();
   card.icon.update(&icon(if open { UP } else { DOWN }))?;
   let Some(made) = made else {
      return set_reveal(
         &card.list,
         Some(Reveal {
            open:   false,
            height: card.height,
            ms:     MOVES_MS,
         }),
      );
   };
   let (body, height) = made?;
   card.root.update_box(&outer(OPEN_TOP))?;
   card.list.insert(&body, None);
   if let Some(before) = card.body.replace(body) {
      card.list.remove(&before);
   }
   card.height = height;
   set_reveal(
      &card.list,
      Some(Reveal {
         open: true,
         height,
         ms: MOVES_MS,
      }),
   )
}

/// Draws the cards of `message` as they are by now.
pub fn refresh(message: u64) {
   CARDS.with_borrow_mut(|cards| {
      for (key, card) in cards.iter_mut().filter(|(key, _)| key.0 == message) {
         let _ = update(*key, card);
      }
   });
}

/// Takes the lists of `messages` out once they have closed, unless one moves
/// again until then.
pub async fn settle(messages: &[u64]) {
   let turns = CARDS.with_borrow_mut(|cards| {
      cards
         .iter_mut()
         .filter(|(key, _)| messages.contains(&key.0))
         .map(|(key, card)| {
            card.turn = card.turn.wrapping_add(1);
            (*key, card.turn)
         })
         .collect::<Vec<_>>()
   });
   sleep(MOVES_MS).await;
   CARDS.with_borrow_mut(|cards| {
      for (key, turn) in &turns {
         let Some(card) = cards.get_mut(key).filter(|card| card.turn == *turn) else {
            continue;
         };
         let open = PREVIEWS.with_borrow(|previews| {
            previews
               .shown
               .get(key)
               .is_some_and(|shown| shown.open && shown.url == card.url)
         });
         if open {
            continue;
         }
         if let Some(body) = card.body.take() {
            card.list.remove(&body);
            let _ = card.root.update_box(&outer(CLOSED_TOP));
         }
      }
   });
}
