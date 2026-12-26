//! What shows on Discord's own quest boxes: the tiles' colors, the menu on a tile and the
//! promotions left out.

use std::cell::RefCell;

use sunbird_sdk::{
   DecorationsKind,
   DecorationsOp,
   Pin,
   PinPlace,
   Surface,
   pin_ids,
};

use crate::{
   Rules,
   TAG_PINS,
   alert::json_string,
   page::{
      self,
      Gradient,
   },
   quest::{
      Quest,
      Status,
      text,
   },
   sunbird::plugin::{
      json::Value,
      log::{
         Level,
         write,
      },
      surfaces::{
         Listener,
         call,
         listen,
      },
      ui::copy,
   },
};

/// A tile of the quests page, its picture, and a tile of the claimed quests.
const TILE: &str = "quest-tile";
const ART: &str = "quest-tile-hero-art";
const CLAIMED: &str = "claimed-quest-tile";
/// The banner over the quests, a promotion in the friends list, and the quest above the account
/// panel.
const BANNER: &str = "quest-home-hero-banner";
const FRIENDS: &str = "quest-active-now-tile";
const PANEL: &str = "quest-bar-container";

thread_local! {
   /// The pins on now, by their options.
   static PINS: RefCell<Vec<(String, Listener)>> = const { RefCell::new(Vec::new()) };
}

/// The color of the tiles with a status, and the shade over their pictures.
fn colored(pins: &mut Vec<String>, on: &str, under: Option<&str>, ids: &[u64], status: Status) {
   let Some(color) = page::tile_color(status) else {
      return;
   };
   pins.push(
      Pin {
         on,
         ids,
         paint: Some(&color),
         ..Pin::default()
      }
      .json(),
   );
   let (shade, fade) = match page::gradient() {
      Gradient::Intense => (color.as_str(), [[0.35, 1.0], [1.0, 0.0]]),
      Gradient::Default => (color.as_str(), [[0.2, 0.95], [1.0, 0.0]]),
      Gradient::Black => ("#000000", [[0.1, 0.8], [0.9, 0.0]]),
      Gradient::Hide => return,
   };
   if under.is_some() {
      pins.push(
         Pin {
            on: ART,
            under,
            ids,
            place: PinPlace::Over,
            inset: [Some(0.0); 4],
            fill: true,
            background: Some(shade),
            fade: Some(fade),
            ..Pin::default()
         }
         .json(),
      );
   }
}

fn hidden(on: &str) -> String {
   Pin {
      on,
      hide: true,
      ..Pin::default()
   }
   .json()
}

fn wanted(quests: &[Quest], rules: &Rules) -> Vec<String> {
   let mut pins = Vec::new();
   if page::everything_disabled() {
      return vec![hidden(BANNER), hidden(FRIENDS), hidden(PANEL)];
   }
   for status in Status::ALL {
      let ids = quests
         .iter()
         .filter(|quest| quest.status(&rules.ignored, rules.now) == status)
         .filter_map(|quest| quest.id.parse().ok())
         .collect::<Vec<_>>();
      if !ids.is_empty() {
         colored(&mut pins, TILE, Some(TILE), &ids, status);
      }
   }
   colored(&mut pins, CLAIMED, None, &[], Status::Claimed);
   for on in [TILE, CLAIMED] {
      pins.push(
         Pin {
            on,
            menu: true,
            ..Pin::default()
         }
         .json(),
      );
   }
   if page::feature_disabled(page::BANNER) {
      pins.push(hidden(BANNER));
   }
   if page::feature_disabled(page::FRIENDS_PROMO) {
      pins.push(hidden(FRIENDS));
   }
   // Without a quest of one's own there, it is the promotion.
   if page::feature_disabled(page::PANEL_PROGRESS)
      && quests.iter().any(|quest| quest.in_panel(rules.now))
   {
      pins.push(hidden(PANEL));
   }
   pins
}

/// Puts on what the quests and the settings ask for now, and takes off the rest.
pub fn refresh(quests: &[Quest], rules: &Rules) {
   let wanted = wanted(quests, rules);
   PINS.with_borrow_mut(|pins| {
      pins.retain(|(options, _)| wanted.contains(options));
      for options in wanted {
         if pins.iter().any(|(on, _)| *on == options) {
            continue;
         }
         match listen(
            TAG_PINS,
            Surface::Decorations.name(),
            DecorationsKind::Pin.name(),
            &options,
         ) {
            Ok(pin) => pins.push((options, pin)),
            Err(err) => {
               write(Level::Debug, &format!("quest tiles stay as they are: {}", err.name()));
               return;
            },
         }
      }
   });
}

/// The quest a press on a tile is about: the one of them that is known, or the only id a claimed
/// tile has.
fn quest_of(payload: &str, quests: &[Quest]) -> Option<String> {
   let mut ids = pin_ids(payload)
      .into_iter()
      .map(|id| id.to_string())
      .collect::<Vec<_>>();
   if let Some(at) = ids
      .iter()
      .position(|id| quests.iter().any(|quest| quest.id == *id))
   {
      return Some(ids.swap_remove(at));
   }
   ids.sort_unstable();
   ids.dedup();
   ids.pop().filter(|_| ids.is_empty())
}

/// Whether the press was on a claimed quest's own tile.
fn on_claimed(json: &Value) -> bool {
   json
      .get("names")
      .is_some_and(|names| names.items().iter().any(|name| name.text().as_deref() == Some(CLAIMED)))
}

/// What a menu's row asks for.
pub enum Picked {
   Ignore(String),
   Unignore(String),
}

/// A press on a tile opens its menu, one on a row of that does what it says.
pub fn pressed(payload: &str, quests: &[Quest], ignored: &[String]) -> Option<Picked> {
   let json = Value::parse(payload)?;
   let quest = quest_of(payload, quests)?;
   match text(&json, &["row"]).as_deref() {
      Some("ignore-quest") => return Some(Picked::Ignore(quest)),
      Some("unignore-quest") => return Some(Picked::Unignore(quest)),
      Some("copy-quest-id") => {
         copy(&quest);
         return None;
      },
      _ => {},
   }
   let row = |id: &str, label: &str| {
      format!("{{\"id\":{},\"label\":{}}}", json_string(id), json_string(label))
   };
   let mut rows = Vec::new();
   if !on_claimed(&json) {
      rows.push(if ignored.contains(&quest) {
         row("unignore-quest", "Unmark as Ignored")
      } else {
         row("ignore-quest", "Mark as Ignored")
      });
   }
   rows.push(row("copy-quest-id", "Copy Quest ID"));
   let args = format!("{{\"rows\":[{}]}}", rows.join(","));
   if let Err(err) = call(
      Surface::Decorations.name(),
      DecorationsOp::PinMenu.name(),
      &args,
   ) {
      write(Level::Warn, &format!("no quest tile menu: {}", err.name()));
   }
   None
}
