//! Equicord's Notification Log: the notifications shown lately, each with a
//! cross that forgets it.

use std::cell::RefCell;

use sunbird_sdk::PluginStoreOp;

use super::{
   TAG_INERT,
   json_string,
   store,
   sunbird::plugin::{
      host::{
         local_offset,
         now,
      },
      types::Icon,
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Choice,
         Component,
         Dialog,
         DialogSize,
         Image,
         Justify,
         Label,
         Mounted,
         Node,
         Scroll,
         Space,
         Stack,
         TextStyle,
         UiError,
         choose,
         open_dialog,
         toast,
      },
   },
   text,
};

pub const TAG_LOG: u32 = 900;
pub const TAG_CLEAR: u32 = 901;
/// The cross of row `i` is `TAG_FORGET + i`.
pub const TAG_FORGET: u32 = 1000;
/// More than are kept.
pub const FORGET_SPAN: u32 = 200;
const CROSS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M18.4 4L12 10.4L5.6 4L4 5.6L10.4 12L4 18.4L5.6 20L12 13.6L18.4 20L20 18.4L13.6 12L20 5.6L18.4 4Z"/></svg>"#;

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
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

struct Kept {
   id:    String,
   at:    u64,
   title: String,
   body:  String,
   icon:  Option<String>,
}

struct Open {
   root:     Node,
   list:     Node,
   clear:    Node,
   shown:    Vec<String>,
   _mounted: Mounted,
}

thread_local! {
   static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

fn read() -> Vec<Kept> {
   let Ok(log) = store(PluginStoreOp::NoticeLog, "{}") else {
      return Vec::new();
   };
   log.items()
      .into_iter()
      .filter_map(|kept| {
         let field = |key: &str| kept.get(key).and_then(|value| value.text());
         Some(Kept {
            id:    field("id")?,
            at:    field("at")?.parse().ok()?,
            title: field("title")?,
            body:  field("body").unwrap_or_default(),
            icon:  field("icon"),
         })
      })
      .take(FORGET_SPAN as usize)
      .collect()
}

/// `ms` as Discord writes a time: `12:41 AM` today, `Yesterday at 8:25 PM`,
/// and `12/21/2026 10:41 PM` before that.
fn time(ms: u64) -> String {
   let local = |ms: u64| {
      i64::try_from(ms / 1000).unwrap_or(i64::MAX / 2) + i64::from(local_offset(ms).unwrap_or(0))
   };
   let secs = local(ms);
   let (day, of_day) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
   let (hour, minute) = (of_day / 3600, of_day / 60 % 60);
   let half = if hour < 12 { "AM" } else { "PM" };
   let clock = format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1);
   match local(now()).div_euclid(86_400) - day {
      0 => clock,
      1 => format!("Yesterday at {clock}"),
      _ => {
         let z = day + 719_468;
         let era = z.div_euclid(146_097);
         let doe = z - era * 146_097;
         let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
         let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
         let mp = (5 * doy + 2) / 153;
         let month = if mp < 10 { mp + 3 } else { mp - 9 };
         let year = yoe + era * 400 + i64::from(month <= 2);
         format!("{month}/{}/{year} {clock}", doy - (153 * mp + 2) / 5 + 1)
      },
   }
}

fn boxed(style: BoxStyle) -> Result<Node, UiError> {
   Node::create_box(TAG_INERT, &style)
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_INERT, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: true,
   })
}

fn row(kept: &Kept, index: u32) -> Result<Node, UiError> {
   let card = boxed(BoxStyle {
      row: true,
      gap: 20,
      align: Align::Start,
      fill: true,
      height: Some(104),
      padding: (20, 20),
      background: Some("background-base-low".to_owned()),
      radius: 6,
      ..COLUMN
   })?;
   if let Some(url) = &kept.icon {
      let picture = Node::create(
         TAG_INERT,
         &Component::Image(Image {
            url:    url.clone(),
            width:  64,
            height: 64,
         }),
      );
      // A picture from a host the menu may not show leaves its room out.
      if let Ok(picture) = picture {
         card.insert(&picture, None);
      }
   }
   let words = boxed(BoxStyle {
      fill: true,
      ..COLUMN
   })?;
   let head = boxed(BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      fill: true,
      height: Some(24),
      ..COLUMN
   })?;
   let named = boxed(BoxStyle {
      fill: true,
      ..COLUMN
   })?;
   named.insert(
      &label(&kept.title.to_uppercase(), 16, 600, "text-strong")?,
      None,
   );
   head.insert(&named, None);
   let cross = Component::Button(Button {
      label:    "Dismiss Notification".to_owned(),
      icon:     Some(Icon::Svg(CROSS.to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   });
   head.insert(&Node::create(TAG_FORGET + index, &cross)?, None);
   words.insert(&head, None);
   let line = kept.body.lines().next().unwrap_or_default();
   words.insert(&label(line, 16, 400, "text-default")?, None);
   let when = boxed(BoxStyle {
      row: true,
      justify: Justify::End,
      fill: true,
      ..COLUMN
   })?;
   when.insert(&label(&time(kept.at), 12, 400, "text-default")?, None);
   words.insert(&when, None);
   card.insert(&words, None);
   Ok(card)
}

fn list(log: &[Kept]) -> Result<Node, UiError> {
   if log.is_empty() {
      let empty = boxed(BoxStyle {
         align: Align::Center,
         justify: Justify::Center,
         fill: true,
         height: Some(258),
         ..COLUMN
      })?;
      empty.insert(&text("No notifications yet", TextStyle::Body)?, None);
      return Ok(empty);
   }
   let list = boxed(BoxStyle {
      gap: 16,
      fill: true,
      ..COLUMN
   })?;
   for (index, kept) in (0..).zip(log) {
      list.insert(&row(kept, index)?, None);
   }
   Ok(list)
}

fn clear_button(empty: bool) -> Component {
   Component::Button(Button {
      label:    "Clear Notification Log".to_owned(),
      icon:     None,
      style:    ButtonStyle::Danger,
      active:   true,
      disabled: empty,
   })
}

fn try_open() -> Result<(), UiError> {
   close();
   let log = read();
   let root = Node::create(
      TAG_LOG,
      // As tall as the window lets a dialog be.
      &Component::Scroll(Scroll {
         max_height: Some(2000),
         columns:    1,
      }),
   )?;
   let rows = list(&log)?;
   root.insert(&rows, None);
   let footer = Node::create(
      TAG_INERT,
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )?;
   let clear = Node::create(TAG_CLEAR, &clear_button(log.is_empty()))?;
   footer.insert(&clear, None);
   let mounted = open_dialog(
      &Dialog {
         title:    "Notification Log".to_owned(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      Some(&footer),
   )?;
   OPEN.set(Some(Open {
      root,
      list: rows,
      clear,
      shown: log.into_iter().map(|kept| kept.id).collect(),
      _mounted: mounted,
   }));
   Ok(())
}

pub fn open() {
   if let Err(err) = try_open() {
      toast(&format!(
         "Couldn't open the notification log: {}",
         err.name()
      ));
   }
}

pub fn close() {
   drop(OPEN.take());
}

/// Draws `log` in the open dialog.
fn redraw(log: &[Kept]) {
   OPEN.with_borrow_mut(|open| {
      let Some(open) = open else {
         return;
      };
      let Ok(rows) = list(log) else {
         return;
      };
      open.root.remove(&open.list);
      open.root.insert(&rows, None);
      open.list = rows;
      open.shown = log.iter().map(|kept| kept.id.clone()).collect();
      let _ = open.clear.update(&clear_button(log.is_empty()));
   });
}

/// Forgets the one row `index` shows.
pub fn forget(index: u32) {
   let Some(id) = OPEN.with_borrow(|open| open.as_ref()?.shown.get(index as usize).cloned()) else {
      return;
   };
   let args = format!("{{\"id\":{}}}", json_string(&id));
   if let Err(err) = store(PluginStoreOp::ClearNoticeLog, &args) {
      toast(&format!("Couldn't remove it: {err}"));
      return;
   }
   // It is dropped off this thread, so the answer may still have it.
   let left: Vec<Kept> = read().into_iter().filter(|kept| kept.id != id).collect();
   redraw(&left);
}

/// Forgets all of them, once the user is sure.
pub async fn clear() {
   let count = OPEN.with_borrow(|open| open.as_ref().map_or(0, |open| open.shown.len()));
   if count == 0 {
      return;
   }
   let plural = if count == 1 { "" } else { "s" };
   let sure = choose(
      Some("Are you sure?".to_owned()),
      Some(format!(
         "This will permanently remove {count} notification{plural}. This action cannot be undone."
      )),
      vec![
         Choice {
            label:  "Do it!".to_owned(),
            icon:   None,
            danger: true,
         },
         Choice {
            label:  "Cancel".to_owned(),
            icon:   None,
            danger: false,
         },
      ],
   )
   .await;
   if sure != Some(0) {
      return;
   }
   match store(PluginStoreOp::ClearNoticeLog, "{}") {
      Ok(_) => redraw(&[]),
      Err(err) => toast(&format!("Couldn't clear the log: {err}")),
   }
}
