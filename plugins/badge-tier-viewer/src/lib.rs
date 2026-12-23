use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   json::{
      Kind,
      Value,
   },
   settings::{
      self,
      Value as SettingValue,
   },
   types::Place,
   ui::{
      Action,
      Align,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Image,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      Toggle,
      UiError,
      add_menu_action,
      open_dialog,
      toast,
   },
};

const TAG_MENU: u32 = 0;
const TAG_DIALOG: u32 = 1;
const TAG_INERT: u32 = 2;
const TAG_REVEAL: u32 = 3;
/// Discord's ids for the two badges that only keep counting while you pay for them.
const SUBSCRIPTION_BADGES: [u64; 2] = [1, 12];
const ICON: u32 = 48;
const TIER_ICON: u32 = 20;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "revealLocked",
      title = "Reveal Locked",
      description = "Show locked badge tiers the way they look once unlocked (same as the Reveal \
                     locked tiers switch in the badge window).",
      default = false
   )]
   reveal_locked: bool,
}

struct Shown {
   _mounted: Mounted,
   root:     Node,
   column:   Node,
   badges:   Vec<Badge>,
}

#[derive(Default)]
struct State {
   menu:   Option<Action>,
   dialog: Option<Shown>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

struct Tier {
   name:    String,
   owned:   bool,
   need:    Option<String>,
   icon:    Option<String>,
   date:    Option<String>,
   current: bool,
}

struct Badge {
   id:    u64,
   title: String,
   tiers: Vec<Tier>,
   icon:  Option<String>,
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack { gap, align, wrap: false }
}

fn text(value: String, style: TextStyle) -> Component {
   Component::Text(Text { value, style, color: None })
}

fn field(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn flag(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|flag| flag.boolean()).unwrap_or(false)
}

fn number(value: &Value, key: &str) -> Option<f64> {
   value.get(key)?.number()
}

fn icon(value: &Value) -> Option<String> {
   field(value, "complex_icon_static_url").or_else(|| field(value, "simple_icon_url"))
}

/// `n` `unit`, singular for one and in years for whole years of months.
fn amount(n: f64, unit: &str) -> String {
   if unit == "months" && n >= 12.0 && n % 12.0 == 0.0 {
      return amount(n / 12.0, "years");
   }
   let unit = if n == 1.0 { unit.strip_suffix('s').unwrap_or(unit) } else { unit };
   format!("{n} {unit}")
}

/// What a locked tier takes, and how far off it is when Discord sent the progress.
fn need_text(badge: &Value, tier: &Value) -> Option<String> {
   let requirement = tier.get("requirements").and_then(|list| list.items().into_iter().next());
   let threshold = requirement.as_ref().and_then(|req| number(req, "threshold"));
   let unit = requirement.as_ref().and_then(|req| field(req, "unit"));
   let (Some(threshold), Some(unit)) = (threshold, unit) else {
      return field(tier, "milestone_text").map(|text| format!("Needs {text}"));
   };
   let progress = badge.get("progress").and_then(|list| list.items().into_iter().next());
   let current = progress.as_ref().and_then(|progress| number(progress, "current"));
   let progress_unit = progress.as_ref().and_then(|progress| field(progress, "unit"));
   if let (Some(current), Some(progress_unit)) = (current, progress_unit)
      && progress_unit == unit
      && threshold > current
   {
      return Some(format!("Needs {} ({} to go)", amount(threshold, &unit), threshold - current));
   }
   let id = badge.get("badge_id").and_then(|id| id.unsigned()).unwrap_or(0);
   let paid = if SUBSCRIPTION_BADGES.contains(&id) { ", while subscribed" } else { "" };
   Some(format!("Needs {}{paid}", amount(threshold, &unit)))
}

fn read_badge(badge: &Value) -> Option<Badge> {
   let id = badge.get("badge_id")?.unsigned()?;
   let owned = flag(badge, "owned");
   let current = if owned { field(badge, "current_tier") } else { field(badge, "next_tier") };
   let dates = badge.get("tier_obtained_at");
   let tiers = badge
      .get("tiers")
      .map(|tiers| tiers.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|tier| {
         let key = field(tier, "key")?;
         let owned = flag(tier, "owned");
         Some(Tier {
            name: field(tier, "name").unwrap_or_else(|| key.clone()),
            owned,
            need: if owned { None } else { need_text(badge, tier) },
            icon: icon(tier),
            date: dates
               .as_ref()
               .and_then(|dates| field(dates, &key))
               .map(|date| date.get(..10).unwrap_or(&date).to_owned()),
            current: current.as_deref() == Some(key.as_str()),
         })
      })
      .collect::<Vec<_>>();
   let title = tiers
      .iter()
      .find(|tier| tier.current)
      .map(|tier| tier.name.clone())
      .or_else(|| field(badge, "name"))
      .unwrap_or_else(|| format!("Badge {id}"));
   Some(Badge {
      id,
      title,
      tiers,
      icon: icon(badge),
   })
}

async fn badges(user: u64) -> Result<Vec<Badge>, String> {
   let response = get(format!("/users/{user}/badges")).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   let body = Value::parse(&response.body).ok_or("bad reply")?;
   let list = if body.kind() == Kind::Array { body.items() } else { body.get("badges").map(|list| list.items()).unwrap_or_default() };
   Ok(list.iter().filter_map(read_badge).collect())
}

fn tier_line(tier: &Tier) -> String {
   let mut line = tier.name.clone();
   if tier.current {
      line.push_str(" (current)");
   }
   match (&tier.need, &tier.date) {
      (_, Some(date)) if tier.owned => line.push_str(&format!(" · got {date}")),
      _ if tier.owned => line.push_str(" · unlocked"),
      (Some(need), _) => line.push_str(&format!(" · {need}")),
      _ => line.push_str(" · locked"),
   }
   line
}

/// One tier's line, led by its art when it is unlocked or `reveal` is on.
fn tier_row(tier: &Tier, reveal: bool) -> Result<Node, UiError> {
   let style = if tier.owned { TextStyle::Body } else { TextStyle::Muted };
   let line = Node::create(TAG_INERT, &text(tier_line(tier), style))?;
   let Some(url) = tier.icon.clone().filter(|_| tier.owned || reveal) else {
      return Ok(line);
   };
   let row = Node::create(TAG_INERT, &Component::Row(stack(Space::Xs, Align::Center)))?;
   row.insert(&Node::create(TAG_INERT, &Component::Image(Image { url, width: TIER_ICON, height: TIER_ICON }))?, None);
   row.insert(&line, None);
   Ok(row)
}

fn badge_list(list: &[Badge], reveal: bool) -> Result<Node, UiError> {
   let column = Node::create(TAG_INERT, &Component::Column(stack(Space::Lg, Align::Stretch)))?;
   column.insert(&Node::create(TAG_REVEAL, &Component::Toggle(Toggle {
      label: "Reveal locked tiers".to_owned(),
      on:    reveal,
   }))?, None);
   for badge in list {
      let block = Node::create(TAG_INERT, &Component::Row(stack(Space::Md, Align::Start)))?;
      if let Some(url) = badge.tiers.iter().find(|tier| tier.current).and_then(|tier| tier.icon.clone()).or_else(|| badge.icon.clone()) {
         block.insert(&Node::create(TAG_INERT, &Component::Image(Image { url, width: ICON, height: ICON }))?, None);
      }
      let about = Node::create(TAG_INERT, &Component::Column(stack(Space::Xs, Align::Start)))?;
      about.insert(&Node::create(TAG_INERT, &text(badge.title.clone(), TextStyle::Label))?, None);
      if badge.tiers.is_empty() {
         about.insert(&Node::create(TAG_INERT, &text(format!("Badge {}, no tiers", badge.id), TextStyle::Muted))?, None);
      }
      for tier in &badge.tiers {
         about.insert(&tier_row(tier, reveal)?, None);
      }
      block.insert(&about, None);
      column.insert(&block, None);
   }
   Ok(column)
}

/// Redraws the open dialog's list after the reveal switch changed.
fn redraw(reveal: bool) {
   STATE.with_borrow_mut(|state| {
      let Some(shown) = state.dialog.as_mut() else {
         return;
      };
      match badge_list(&shown.badges, reveal) {
         Ok(column) => {
            shown.root.remove(&shown.column);
            shown.root.insert(&column, None);
            shown.column = column;
         },
         Err(err) => toast(&format!("Couldn't redraw the badges: {}", err.name())),
      }
   });
}

fn show(list: Vec<Badge>) -> Result<(), UiError> {
   let root = Node::create(TAG_DIALOG, &Component::Scroll(Scroll {
      max_height: Some(600),
      columns:    1,
   }))?;
   let column = badge_list(&list, Options::load().reveal_locked)?;
   root.insert(&column, None);
   let owned = list.iter().filter(|badge| badge.tiers.iter().any(|tier| tier.owned)).count();
   let mounted = open_dialog(
      &Dialog {
         title:    "Badge Tiers".to_owned(),
         subtitle: Some(format!("{owned} of {} badges unlocked", list.len())),
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )?;
   STATE.with_borrow_mut(|state| {
      state.dialog = Some(Shown {
         _mounted: mounted,
         root,
         column,
         badges: list,
      });
   });
   Ok(())
}

struct BadgeTierViewer;

#[sunbird_sdk::plugin(
   grants: [discord_read],
   platform: "desktop",
   settings: Options,
   description: "Adds Badge tiers to the menu on people, showing every tier of their badges, which are unlocked and what the locked ones take",
   version: "0.1.2",
   author: "Cindercord",
)]
impl Plugin for BadgeTierViewer {
   async fn init() -> Result<(), String> {
      let action = add_menu_action(TAG_MENU, MenuTarget::User, &MenuAction {
         row:         Choice {
            label:  "Badge tiers".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    Vec::new(),
      })
      .map_err(|err| format!("no row in the menu on people: {}", err.name()))?;
      STATE.with_borrow_mut(|state| state.menu = Some(action));
      Ok(())
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      if tag != TAG_MENU {
         return;
      }
      match badges(id).await {
         Ok(list) if list.is_empty() => toast("No tiered badges to show"),
         Ok(list) => {
            if let Err(err) = show(list) {
               toast(&format!("Couldn't open the badges: {}", err.name()));
            }
         },
         Err(err) => toast(&format!("Couldn't load the badges: {err}")),
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_DIALOG, Event::Dismissed) => STATE.with_borrow_mut(|state| state.dialog = None),
         (TAG_REVEAL, Event::Toggled(on)) => {
            if !settings::set("revealLocked", &SettingValue::Switch(on)) {
               toast("Couldn't save the switch");
            }
            redraw(on);
         },
         _ => {},
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      redraw(options.reveal_locked);
   }
}
