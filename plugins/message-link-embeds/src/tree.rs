//! Previews drawn as Discord draws embeds and messages, with their pictures,
//! in a box at the end of the message's own text.

use std::{
   cell::RefCell,
   collections::VecDeque,
};

use sunbird_sdk::{
   BoxPlace,
   BoxSide,
};

use crate::{
   Hook,
   Link,
   Preview,
   avatar_url,
   card,
   escape_markup,
   field,
   no_content,
   place_label,
   sunbird::plugin::{
      host::{
         local_offset,
         now,
      },
      json::Value,
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Component,
         Image,
         Justify,
         Label,
         MarkupLook,
         Mounted,
         Node,
         UiError,
         mount_in_box,
         open_image,
         open_url,
      },
   },
};

/// Previews kept, the oldest of which is drawn anew once its message is.
const MOST: usize = 300;
/// The largest a picture gets in the automod style, and in a message.
const SMALL: (f64, f64) = (400.0, 300.0);
const LARGE: (f64, f64) = (550.0, 350.0);
const STICKER: u32 = 160;
/// Discord's embeds are this wide at most, a line of color included.
const EMBED: u32 = 520;
const MUTED: &str = "text-muted";
const FILE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 2a3 3 0 0 0-3 3v14a3 3 0 0 0 3 3h12a3 3 0 0 0 3-3V10h-5a3 3 0 0 1-3-3V2H6Zm9 .41V7a1 1 0 0 0 1 1h4.59L15 2.41Z"/></svg>"#;

/// A preview and those of the links in it.
#[derive(Clone)]
pub struct Drawn {
   pub link:    Link,
   pub preview: Preview,
   pub automod: bool,
   pub nested:  Vec<Self>,
}

/// What a press opens.
#[derive(Clone, PartialEq, Eq)]
enum Target {
   Picture(String),
   Page(String),
}

struct Held {
   message:  u64,
   root:     Node,
   body:     Node,
   _mounted: Mounted,
}

thread_local! {
   static HELD: RefCell<VecDeque<Held>> = RefCell::default();
   static TARGETS: RefCell<Vec<Target>> = const { RefCell::new(Vec::new()) };
}

fn target(target: Target) -> Hook {
   TARGETS.with_borrow_mut(|targets| {
      let at = targets
         .iter()
         .position(|known| *known == target)
         .unwrap_or_else(|| {
            targets.push(target);
            targets.len() - 1
         });
      Hook::Open(u32::try_from(at).unwrap_or(0))
   })
}

pub fn pressed(at: u32) {
   match TARGETS.with_borrow(|targets| targets.get(at as usize).cloned()) {
      Some(Target::Picture(url)) => {
         let _ = open_image(&url);
      },
      Some(Target::Page(url)) => {
         let _ = open_url(&url);
      },
      None => {},
   }
}

const PLAIN: BoxStyle = BoxStyle {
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

fn put(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(Hook::Still.into(), style)
}

fn column(gap: u32) -> BoxStyle {
   BoxStyle {
      gap,
      fill: true,
      ..PLAIN
   }
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Still.into(), &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

fn markup(text: &str, size: u32, weight: Option<u32>, color: &str) -> Result<Node, UiError> {
   let node = Node::create_markup(Hook::Still.into(), text)?;
   node.set_markup_look(&MarkupLook {
      centered: false,
      color: Some(color.to_owned()),
      size: Some(size),
      weight,
   })?;
   Ok(node)
}

/// Year, month, day and seconds of the day at `ms` where the device is.
fn civil(ms: u64) -> (i64, i64, i64, i64) {
   let seconds =
      i64::try_from(ms / 1000).unwrap_or(0) + i64::from(local_offset(ms).unwrap_or(0));
   let (days, of_day) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
   let shifted = days + 719_468;
   let era = shifted.div_euclid(146_097);
   let doe = shifted.rem_euclid(146_097);
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   (
      yoe + era * 400 + i64::from(month <= 2),
      month,
      doy - (153 * mp + 2) / 5 + 1,
      of_day,
   )
}

/// `ms` as Discord writes a message's time.
fn time(ms: u64) -> String {
   const DAY: u64 = 86_400_000;
   let (year, month, day, of_day) = civil(ms);
   let (hour, minute) = (of_day / 3600, of_day / 60 % 60);
   let half = if hour < 12 { "AM" } else { "PM" };
   let clock = format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1);
   let on = |ms: u64| {
      let (year, month, day, _) = civil(ms);
      (year, month, day)
   };
   let today = now();
   // From noon, so an hour a clock change adds or takes stays on that day.
   let noon = today
      .saturating_sub(u64::try_from(civil(today).3).unwrap_or(0) * 1000)
      .saturating_add(DAY / 2);
   if on(today) == (year, month, day) {
      clock
   } else if on(noon.saturating_sub(DAY)) == (year, month, day) {
      format!("Yesterday at {clock}")
   } else {
      format!("{month}/{day}/{:02}, {clock}", year.rem_euclid(100))
   }
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "between 1 and a few hundred"
)]
fn pixels(side: f64) -> u32 {
   side.round().max(1.0) as u32
}

/// The size of a picture whose longer side is no more than `most` has for it,
/// as the original's `computeWidthAndHeight`.
fn limited((width, height): (u32, u32), most: (f64, f64)) -> (u32, u32) {
   let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
   if width > height {
      let wide = width.min(most.0);
      (pixels(wide), pixels(height * wide / width))
   } else {
      let tall = height.min(most.1);
      (pixels(width * tall / height), pixels(tall))
   }
}

/// The size of a picture that fits in `most` whole.
fn fitted((width, height): (u32, u32), most: (f64, f64)) -> (u32, u32) {
   let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
   let share = (most.0 / width).min(most.1 / height).min(1.0);
   (pixels(width * share), pixels(height * share))
}

fn image(url: &str, (width, height): (u32, u32)) -> Result<Node, UiError> {
   Node::create(
      Hook::Still.into(),
      &Component::Image(Image {
         url: url.to_owned(),
         width,
         height,
      }),
   )
}

/// `node`, which opens `opened`.
fn pressable(node: &Node, opened: Target) -> Result<Node, UiError> {
   let held = Node::create_box(target(opened).into(), &BoxStyle {
      pressable: true,
      ..PLAIN
   })?;
   held.insert(node, None);
   Ok(held)
}

/// The server or person the linked message is with, and its channel.
fn origin(drawn: &Drawn) -> Result<Node, UiError> {
   let place = &drawn.preview.place;
   let row = put(&BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      ..PLAIN
   })?;
   if let Some(icon) = &place.icon {
      row.insert(&Node::create_avatar(Hook::Still.into(), icon, 24)?, None);
   }
   let color = if drawn.automod { MUTED } else { "text-default" };
   let text = place_label(place, drawn.link.channel);
   row.insert(&markup(&text, 12, Some(500), color)?, None);
   Ok(row)
}

fn file(name: &str, url: &str, bytes: Option<u64>) -> Result<Node, UiError> {
   let card = put(&BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      width: Some(400),
      padding: (16, 16),
      background: Some("background-surface-high".to_owned()),
      border: Some("border-subtle".to_owned()),
      border_width: 1,
      radius: 8,
      ..PLAIN
   })?;
   let icon = Node::create(
      Hook::Still.into(),
      &Component::Icon(Icon::Svg(FILE.to_owned())),
   )?;
   card.insert(&icon, None);
   let words = put(&PLAIN)?;
   words.insert(&label(name, 16, 400, "text-link")?, None);
   if let Some(bytes) = bytes {
      words.insert(&label(&size(bytes), 12, 400, MUTED)?, None);
   }
   card.insert(&words, None);
   pressable(&card, Target::Page(url.to_owned()))
}

#[expect(clippy::cast_precision_loss, reason = "shown with two digits")]
fn size(bytes: u64) -> String {
   const UNITS: [&str; 4] = ["bytes", "KB", "MB", "GB"];
   let mut left = bytes as f64;
   let mut unit = 0;
   while left >= 1024.0 && unit + 1 < UNITS.len() {
      left /= 1024.0;
      unit += 1;
   }
   if unit == 0 {
      format!("{bytes} bytes")
   } else {
      format!("{left:.2} {}", UNITS[unit])
   }
}

/// A box as Discord's embeds are, with a line of `edge` down its left.
fn embed(edge: &str, fill: &str, gap: u32) -> Result<(Node, Node), UiError> {
   let frame = put(&BoxStyle {
      row: true,
      align: Align::Stretch,
      max_width: Some(EMBED),
      background: Some(fill.to_owned()),
      radius: 4,
      margin: (4, 0),
      ..PLAIN
   })?;
   let bar = put(&BoxStyle {
      width: Some(4),
      background: Some(edge.to_owned()),
      radius: 4,
      ..PLAIN
   })?;
   let within = put(&BoxStyle {
      padding: (12, 12),
      ..column(gap)
   })?;
   frame.insert(&bar, None);
   frame.insert(&within, None);
   Ok((frame, within))
}

/// One of the linked message's own embeds.
fn own_embed(embed_json: &Value) -> Result<Option<Node>, UiError> {
   let picture = ["image", "thumbnail"].into_iter().find_map(|key| {
      let held = embed_json.get(key)?;
      let url = field(&held, &["proxy_url"]).or_else(|| field(&held, &["url"]))?;
      let side = |name: &str| {
         held
            .get(name)
            .and_then(|side| side.unsigned())
            .and_then(|side| u32::try_from(side).ok())
      };
      Some((key, url, (side("width")?, side("height")?)))
   });
   let text = card(embed_json);
   if text.is_none() && picture.is_none() {
      return Ok(None);
   }
   let edge = embed_json
      .get("color")
      .and_then(|color| color.unsigned())
      .map_or_else(
         || "border-normal".to_owned(),
         |color| format!("#{:06x}", color & 0xFF_FFFF),
      );
   let (frame, within) = embed(&edge, "background-surface-high", 8)?;
   if let Some(text) = text {
      within.insert(&markup(&text, 14, None, "text-default")?, None);
   }
   if let Some((key, url, sides)) = picture {
      let most = if key == "image" { SMALL } else { (80.0, 80.0) };
      let shown = image(&url, fitted(sides, most))?;
      within.insert(&pressable(&shown, Target::Picture(url))?, None);
   }
   Ok(Some(frame))
}

/// What the linked message holds under its author's name.
fn content(drawn: &Drawn, into: &Node) -> Result<(), UiError> {
   let preview = &drawn.preview;
   if drawn.automod {
      let text = if !preview.content.is_empty() || preview.files.len() <= preview.images.len() {
         preview.content.clone()
      } else {
         escape_markup(&no_content(preview.files.len(), preview.embeds))
      };
      if !text.is_empty() {
         into.insert(
            &Node::create_message_text(Hook::Still.into(), &text, None, None)?,
            None,
         );
      }
      for picture in &preview.images {
         let sides = picture.sides.unwrap_or((400, 300));
         into.insert(&image(&picture.url, limited(sides, SMALL))?, None);
      }
      return Ok(());
   }
   if !preview.content.is_empty() {
      into.insert(
         &Node::create_message_text(Hook::Still.into(), &preview.content, None, None)?,
         None,
      );
   }
   for held in &preview.files {
      let node = match held.sides.filter(|_| held.image) {
         Some(sides) => {
            pressable(
               &image(&held.url, fitted(sides, LARGE))?,
               Target::Picture(held.url.clone()),
            )?
         },
         None => file(&held.title, &held.url, held.bytes)?,
      };
      into.insert(&node, None);
   }
   for value in &preview.own_embeds {
      if let Some(value) = Value::parse(value)
         && let Some(node) = own_embed(&value)?
      {
         into.insert(&node, None);
      }
   }
   for sticker in &preview.stickers {
      let node = match &sticker.url {
         Some(url) => image(url, (STICKER, STICKER))?,
         None => label(&sticker.name, 16, 400, "text-default")?,
      };
      into.insert(&node, None);
   }
   Ok(())
}

/// The linked message, as one in the chat is.
fn message(drawn: &Drawn) -> Result<Node, UiError> {
   const EPOCH: u64 = 1_420_070_400_000;
   let preview = &drawn.preview;
   let row = put(&BoxStyle {
      row: true,
      gap: 16,
      fill: true,
      ..PLAIN
   })?;
   let avatar = preview
      .avatar
      .clone()
      .unwrap_or_else(|| avatar_url(preview.author.unwrap_or(0), None));
   row.insert(&Node::create_avatar(Hook::Still.into(), &avatar, 40)?, None);
   let words = put(&column(4))?;
   let head = put(&BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      ..PLAIN
   })?;
   head.insert(&label(&preview.name, 16, 500, "text-strong")?, None);
   let sent = time((drawn.link.message >> 22) + EPOCH);
   head.insert(&label(&sent, 12, 500, MUTED)?, None);
   words.insert(&head, None);
   content(drawn, &words)?;
   for nested in &drawn.nested {
      words.insert(&preview_node(nested, false)?, None);
   }
   row.insert(&words, None);
   Ok(row)
}

fn preview_node(drawn: &Drawn, dark: bool) -> Result<Node, UiError> {
   let (frame, within) = embed("background-base-lower", "background-surface-high", 8)?;
   let shown = message(drawn)?;
   if drawn.automod {
      within.insert(&shown, None);
      within.insert(&origin(drawn)?, None);
      return Ok(frame);
   }
   within.insert(&origin(drawn)?, None);
   if dark {
      let held = put(&BoxStyle {
         padding: (8, 8),
         background: Some("background-base-lower".to_owned()),
         border: Some("border-subtle".to_owned()),
         border_width: 1,
         radius: 8,
         ..column(0)
      })?;
      held.insert(&shown, None);
      within.insert(&held, None);
   } else {
      within.insert(&shown, None);
   }
   Ok(frame)
}

/// Draws `previews` under `message` in place of what was there. An error when
/// the client has no room for them. `gone` hears of messages whose previews
/// made room.
pub fn show(
   message: u64,
   previews: &[Drawn],
   dark: bool,
   gone: impl FnOnce(u64),
) -> Result<(), UiError> {
   if previews.is_empty() {
      hide(message);
      return Ok(());
   }
   let body = put(&column(0))?;
   for drawn in previews {
      body.insert(&preview_node(drawn, dark)?, None);
   }
   let left = HELD.with_borrow_mut(|held| {
      let Some(held) = held.iter_mut().find(|held| held.message == message) else {
         return Some(body);
      };
      held.root.insert(&body, None);
      held.root.remove(&std::mem::replace(&mut held.body, body));
      None
   });
   let Some(body) = left else {
      return Ok(());
   };
   let on = format!("message-content-{message}");
   let root = put(&column(0))?;
   root.insert(&body, None);
   // In the text's own box: the one around it does not lay out what comes
   // after.
   let place = BoxPlace {
      on: &on,
      side: BoxSide::End,
      ..BoxPlace::default()
   };
   let mounted = mount_in_box(&place.json(), &root)?;
   let oldest = HELD.with_borrow_mut(|held| {
      held.push_back(Held {
         message,
         root,
         body,
         _mounted: mounted,
      });
      (held.len() > MOST).then(|| held.pop_front()).flatten()
   });
   if let Some(oldest) = oldest {
      gone(oldest.message);
   }
   Ok(())
}

pub fn hide(message: u64) {
   HELD.with_borrow_mut(|held| held.retain(|held| held.message != message));
}
