//! The report that says how the plugin is set up and where the two badges
//! stand, copied to paste to whoever is helping.

use std::cell::RefCell;

use super::{
   Options,
   Rotation,
   entries,
   notify,
   rotate_minutes,
   sunbird::plugin::{
      discord::get,
      host::{
         current_user,
         now,
      },
      json::Value,
      log::{
         Level,
         write,
      },
      ui::{
         Align,
         BoxStyle,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Justify,
         Label,
         Mounted,
         Node,
         UiError,
         copy,
         open_dialog,
      },
   },
};
use sunbird_sdk::ToastKind;

const TAG_INERT: u32 = 0;
const TAG_DIALOG: u32 = 40;
const TAG_CLOSE: u32 = 41;
const TAG_AGAIN: u32 = 42;
/// Discord's ids of the Game Time and Game Variety badges.
const TIME: u64 = 20;
const VARIETY: u64 = 21;

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          2,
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

struct Open {
   _mounted: Mounted,
   text:     String,
}

thread_local! {
   static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// `ms` since 1970 as `2026-12-28 05:10 UTC`.
fn utc(ms: u64) -> String {
   let minutes = ms / 60_000;
   let days = i64::try_from(minutes / 1440).unwrap_or(0) + 719_468;
   let era = days.div_euclid(146_097);
   let of_era = days.rem_euclid(146_097);
   let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   let shifted = (5 * of_year + 2) / 153;
   let day = of_year - (153 * shifted + 2) / 5 + 1;
   let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
   let year = year + era * 400 + i64::from(month <= 2);
   format!(
      "{year}-{month:02}-{day:02} {:02}:{:02} UTC",
      minutes / 60 % 24,
      minutes % 60
   )
}

/// Whether the account lets Discord use its data for `purpose`.
fn consent(consents: Option<&Value>, purpose: &str) -> &'static str {
   match consents
      .and_then(|all| all.get(purpose)?.get("consented")?.boolean())
   {
      Some(true) => "on",
      Some(false) => "off",
      None => "unknown",
   }
}

fn badge_line(badges: &[Value], id: u64, name: &str, unit: &str) -> String {
   let read = || {
      let badge = badges
         .iter()
         .find(|badge| badge.get("badge_id").and_then(|one| one.unsigned()) == Some(id))?;
      let current = badge.get("progress")?.items().first()?.get("current")?.number()?;
      let tiers = badge
         .get("tiers")?
         .items()
         .iter()
         .filter_map(|tier| {
            let threshold = tier.get("requirements")?.items().first()?.get("threshold")?.number()?;
            Some((tier.get("name")?.text()?, threshold))
         })
         .collect::<Vec<_>>();
      let reached = tiers.iter().rposition(|(_, threshold)| current >= *threshold);
      let rank = reached.map_or("no rank yet", |at| tiers[at].0.as_str());
      let next = tiers.get(reached.map_or(0, |at| at + 1)).map_or_else(
         || "top rank".to_owned(),
         |(name, threshold)| format!("next {name} at {threshold}"),
      );
      Some(format!("- {name}: {current} {unit} ({rank}, {next})"))
   };
   read().unwrap_or_else(|| format!("- {name}: not on this account or couldn't read"))
}

async fn read(path: String) -> Option<Value> {
   match get(path).await {
      Ok(response) if response.status == 200 => Value::parse(&response.body),
      Ok(response) => {
         write(Level::Info, &format!("the report: HTTP {}", response.status));
         None
      },
      Err(err) => {
         write(Level::Info, &format!("the report: {err:?}"));
         None
      },
   }
}

async fn text() -> String {
   let options = Options::load();
   let consents = read("/users/@me/consent".to_owned()).await;
   let badges = match current_user() {
      Some(me) => read(format!("/users/{me}/badges")).await,
      None => None,
   };
   let rotation = match options.rotation {
      Rotation::Off => "off",
      Rotation::Favorites => "favorites",
      Rotation::Random => "random",
   };
   let mut lines = vec![
      format!("GameIdler report, {}", utc(now())),
      String::new(),
      "Settings".to_owned(),
      format!(
         "- Idling {} game(s), rotation {rotation} every {} min",
         entries(&options.games).count(),
         rotate_minutes(&options)
      ),
      "- Idling games reported by: nothing, they only show on the profile".to_owned(),
      format!(
         "- Discord \"Use data to personalize\": {} \u{00B7} \"Use data to improve Discord\": {}",
         consent(consents.as_ref(), "personalization"),
         consent(consents.as_ref(), "usage_statistics")
      ),
      String::new(),
      "Badges".to_owned(),
   ];
   match badges.and_then(|body| body.get("badges")) {
      Some(badges) => {
         let badges = badges.items();
         lines.push(badge_line(&badges, TIME, "Game Time", "h"));
         lines.push(badge_line(&badges, VARIETY, "Game Variety", "games"));
      },
      None => lines.push("- Couldn't read badges".to_owned()),
   }
   lines.join("\n")
}

fn show(text: &str) -> Result<Mounted, UiError> {
   let root = Node::create_box(TAG_DIALOG, &BoxStyle { gap: 16, ..COLUMN })?;
   let page = Node::create_box(TAG_INERT, &BoxStyle {
      padding: (12, 12),
      background: Some("background-mod-subtle".to_owned()),
      radius: 8,
      ..COLUMN
   })?;
   for line in text.lines() {
      let line = Label {
         text:    if line.is_empty() { " " } else { line }.to_owned(),
         size:    14,
         weight:  400,
         color:   Some("text-default".to_owned()),
         opacity: 1.0,
         clip:    false,
      };
      page.insert(&Node::create_label(TAG_INERT, &line)?, None);
   }
   root.insert(&page, None);
   let row = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap: 8,
      justify: Justify::End,
      ..COLUMN
   })?;
   for (tag, label, style) in [
      (TAG_CLOSE, "Close", ButtonStyle::Secondary),
      (TAG_AGAIN, "Copy Again", ButtonStyle::Primary),
   ] {
      let button = Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      });
      row.insert(&Node::create(tag, &button)?, None);
   }
   root.insert(&row, None);
   open_dialog(
      &Dialog {
         title:    "GameIdler Report".to_owned(),
         subtitle: Some("No token, user ID or username is included.".to_owned()),
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )
}

fn put_in_clipboard(text: &str) {
   copy(&format!("```\n{text}\n```"));
}

pub async fn open() {
   dismissed();
   let text = text().await;
   put_in_clipboard(&text);
   notify(
      "Report copied. Paste it to whoever is helping you.",
      ToastKind::Success,
   );
   match show(&text) {
      Ok(mounted) => {
         OPEN.set(Some(Open {
            _mounted: mounted,
            text,
         }));
      },
      Err(err) => write(Level::Warn, &format!("no window for the report: {}", err.name())),
   }
}

pub const fn is_root(tag: u32) -> bool {
   tag == TAG_DIALOG
}

pub fn dismissed() {
   let old = OPEN.take();
   drop(old);
}

/// Takes a press in the report's window, `false` for any other.
pub fn pressed(tag: u32) -> bool {
   match tag {
      TAG_CLOSE => dismissed(),
      TAG_AGAIN => {
         let text = OPEN.with_borrow(|open| open.as_ref().map(|open| open.text.clone()));
         if let Some(text) = text {
            put_in_clipboard(&text);
            notify("Report copied.", ToastKind::Success);
         }
      },
      _ => return false,
   }
   true
}
