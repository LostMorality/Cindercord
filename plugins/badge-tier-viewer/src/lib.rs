//! In Discord's badge window, a click on any tier shows it in the big view,
//! with an eye button for the locked ones. A client whose window can't be
//! hooked gets a window of the plugin's own instead, from the menu on people.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   host::{
      current_user,
      local_offset,
      now,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Value as SettingValue,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Align,
      BoxHover,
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
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_menu_action,
      mount_in_box,
      open_dialog,
      toast,
   },
};
use sunbird_sdk::{
   BoxPlace,
   BoxSide,
   DecorationsKind,
   Pin,
   PinLayer,
   PinPlace,
   ProfileKind,
   ProfileOp,
   Surface,
   pin_ids,
};

const TAG_MENU: u32 = 0;
const TAG_DIALOG: u32 = 1;
const TAG_INERT: u32 = 2;
const TAG_EYE: u32 = 3;
const TAG_SHOWN: u32 = 4;
const TAG_TILE: u32 = 5;
const TAG_WINDOW_EYE: u32 = 6;
const TAG_MARK: u32 = 7;
/// Discord's boxes of one tier, and of everything in the view of a badge.
const TILE_BOX: &str = "badge-tier";
const VIEW_BOX: &str = "badge-detail-scroller";
/// Its box around the tiers.
const TIERS_BOX: &str = "badge-tier-timeline";
/// From the top and the left of the big view to its art, and how large it is.
/// Neither ever changes.
const ART: [f32; 3] = [57.0, 148.0, 120.0];
/// How long the badges read last are good for.
const FRESH_MS: u64 = 5 * 60_000;
/// Each badge has `TIER_SPAN` tags from here on, one per tier.
const TAG_TIERS: u32 = 1000;
const TIER_SPAN: u32 = 64;
const DAY_MS: f64 = 86_400_000.0;
/// Discord's ids for the two badges that only keep counting while you pay for them.
const SUBSCRIPTION_BADGES: [u64; 2] = [1, 12];
const ICON: u32 = 72;
const TIER_ICON: u32 = 40;
const LOCK: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"18\" height=\"18\" \
                    viewBox=\"0 0 24 24\"><path d=\"M7 10V7a5 5 0 0 1 10 0v3h1a2 2 0 0 1 2 2v8a2 \
                    2 0 0 1-2 2H6a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2h1Zm2 0h6V7a3 3 0 0 0-6 \
                    0v3Z\"/></svg>";

const EYE: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" \
                   stroke=\"#fff\" stroke-width=\"2\" stroke-linecap=\"round\" \
                   stroke-linejoin=\"round\"><path d=\"M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 \
                   12Z\"/><circle cx=\"12\" cy=\"12\" r=\"3\"/></svg>";
const EYE_CLOSED: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" \
                          fill=\"none\" stroke=\"#fff\" stroke-width=\"2\" \
                          stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"M2 \
                          12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12Z\"/><circle cx=\"12\" \
                          cy=\"12\" r=\"3\"/><path d=\"M3 3l18 18\"/></svg>";

/// The eye as Discord's window has it, in the pin's own color.
const DISC: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="12"/></svg>"#;
const WINDOW_EYE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/></svg>"#;
const WINDOW_EYE_CLOSED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/><path d="M3 3l18 18"/></svg>"#;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "revealLocked",
      title = "Reveal Locked",
      description = "Show locked badge tiers the way they look once unlocked (same as the eye \
                     button in Your Badges).",
      default = false
   )]
   reveal_locked: bool,
}

/// The badge Discord's window shows.
struct Open {
   tiers:  Vec<(String, bool)>,
   /// The box of each tier, once they are laid out.
   tiles:  Vec<u64>,
   /// The tier Discord shows by itself.
   shows:  Option<String>,
   owned:  bool,
   own:    bool,
   /// The tier clicked.
   picked: Option<String>,
   /// Whether the tier it opened on is shown unlocked.
   opened: bool,
}

/// The tier of the badge in Discord's window that is shown, as the badges read
/// from Discord have it.
struct Showing {
   key:   String,
   owned: bool,
   /// The line under the name.
   text:  String,
}

struct Shown {
   _mounted: Mounted,
   column:   Node,
   blocks:   Vec<Node>,
   badges:   Vec<Badge>,
}

#[derive(Default)]
struct State {
   menu:   Option<Action>,
   dialog: Option<Shown>,
   /// The events of Discord's window, and the press on its tiers.
   hooks:  Vec<Listener>,
   /// The line over the tiers.
   hint:   Option<Mounted>,
   /// The eye, the lock and the mark on the tier clicked.
   over:   Vec<Listener>,
   open:   Option<Open>,
   /// The tile of the tier clicked.
   tile:   Option<u64>,
   /// Your badges, when they were read and whether they say how far off a
   /// tier is.
   mine:   Option<(u64, bool, Vec<Badge>)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

#[derive(Clone)]
struct Tier {
   key:   String,
   name:  String,
   owned: bool,
   need:  Option<String>,
   icon:  Option<String>,
   date:  Option<String>,
}

#[derive(Clone)]
struct Badge {
   title:  String,
   tiers:  Vec<Tier>,
   icon:   Option<String>,
   owned:  bool,
   /// The tier it opens on.
   opens:  usize,
   /// The tier clicked, until the window closes.
   picked: Option<usize>,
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

/// `n` with a comma between thousands.
fn grouped(n: f64) -> String {
   let plain = format!("{n}");
   let (whole, rest) = plain
      .split_once('.')
      .map_or((plain.as_str(), None), |(whole, rest)| (whole, Some(rest)));
   let mut out = String::new();
   for (i, digit) in whole.chars().enumerate() {
      if i > 0 && (whole.len() - i) % 3 == 0 && !out.ends_with('-') {
         out.push(',');
      }
      out.push(digit);
   }
   if let Some(rest) = rest {
      out.push('.');
      out.push_str(rest);
   }
   out
}

/// `n` `unit`, singular for one and in years for whole years of months.
fn amount(n: f64, unit: &str) -> String {
   if unit == "months" && n >= 12.0 && n % 12.0 == 0.0 {
      return amount(n / 12.0, "years");
   }
   let unit = if n == 1.0 { unit.strip_suffix('s').unwrap_or(unit) } else { unit };
   format!("{} {unit}", grouped(n))
}

/// Days since 1970 of a date, and the date of a day.
const fn day_of(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let of_era = year.rem_euclid(400);
   let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
   era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

const fn date_of(day: i64) -> (i64, i64, i64) {
   let day = day + 719_468;
   let era = day.div_euclid(146_097);
   let of_era = day.rem_euclid(146_097);
   let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   let shifted = (5 * of_year + 2) / 153;
   let month = if shifted < 10 {
      shifted + 3
   } else {
      shifted - 9
   };
   let year = year + era * 400 + if month <= 2 { 1 } else { 0 };
   (year, month, of_year - (153 * shifted + 2) / 5 + 1)
}

fn shown_date(day: i64) -> String {
   const MONTHS: [&str; 12] = [
      "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
   ];
   let (year, month, day) = date_of(day);
   let name = usize::try_from(month - 1)
      .ok()
      .and_then(|at| MONTHS.get(at))
      .copied()
      .unwrap_or_default();
   format!("{name} {day}, {year}")
}

/// The day a tier of `months` unlocks, counted from the days Discord reports,
/// so time a lapsed subscription didn't count is left out. None once past.
fn unlock_day(days: f64, months: f64) -> Option<i64> {
   let at = now();
   let local = at as f64 + f64::from(local_offset(at).unwrap_or(0)) * 1000.0;
   let start = local - days * DAY_MS;
   let day = (start / DAY_MS).floor();
   let (year, month, of_month) = date_of(day as i64);
   let month = month - 1 + months as i64;
   let unlocks = day_of(year + month.div_euclid(12), month.rem_euclid(12) + 1, 1) + of_month - 1;
   (unlocks as f64 * DAY_MS + (start - day * DAY_MS) > local).then_some(unlocks)
}

/// What a locked tier takes, and on your own badges how far off it is. Only
/// uses numbers Discord sent for this badge.
fn need_text(badge: &Value, tier: &Value, own: bool) -> Option<String> {
   let requirement = tier.get("requirements").and_then(|list| list.items().into_iter().next());
   let threshold = requirement.as_ref().and_then(|req| number(req, "threshold"));
   let unit = requirement.as_ref().and_then(|req| field(req, "unit"));
   let (Some(threshold), Some(unit)) = (threshold, unit) else {
      return field(tier, "milestone_text").map(|text| format!("Needs {text}"));
   };
   let progress = badge
      .get("progress")
      .filter(|_| own)
      .and_then(|list| list.items().into_iter().next());
   let current = progress.as_ref().and_then(|progress| number(progress, "current"));
   let counted = progress
      .as_ref()
      .and_then(|progress| field(progress, "unit"));
   if let (Some(current), Some(counted)) = (current, counted) {
      // Time tiers are set in months or years but counted in days, so give a
      // date instead of a mixed-unit gap.
      if matches!(unit.as_str(), "months" | "years") && counted == "days" && flag(badge, "owned") {
         let months = threshold * if unit == "years" { 12.0 } else { 1.0 };
         if let Some(day) = unlock_day(current, months) {
            let id = badge
               .get("badge_id")
               .and_then(|id| id.unsigned())
               .unwrap_or(0);
            let paid = if SUBSCRIPTION_BADGES.contains(&id) {
               " if you stay subscribed"
            } else {
               ""
            };
            return Some(format!("Unlocks around {}{paid}", shown_date(day)));
         }
      } else if counted == unit && threshold > current {
         return Some(format!(
            "Needs {} ({} to go)",
            amount(threshold, &unit),
            grouped(threshold - current)
         ));
      }
   }
   Some(format!("Needs {}", amount(threshold, &unit)))
}

/// `2026-12-24T...` as a date people read.
fn obtained(date: &str) -> Option<String> {
   let mut parts = date.get(..10)?.split('-').map(str::parse::<i64>);
   let (year, month, day) = (
      parts.next()?.ok()?,
      parts.next()?.ok()?,
      parts.next()?.ok()?,
   );
   Some(shown_date(day_of(year, month, day)))
}

fn read_badge(badge: &Value, own: bool) -> Option<Badge> {
   let id = badge.get("badge_id")?.unsigned()?;
   let owned = flag(badge, "owned");
   let opens = if owned {
      field(badge, "current_tier")
   } else {
      field(badge, "next_tier")
   };
   let dates = badge.get("tier_obtained_at");
   let mut keys = Vec::new();
   let tiers = badge
      .get("tiers")
      .map(|tiers| tiers.items())
      .unwrap_or_default()
      .iter()
      .take(TIER_SPAN as usize)
      .filter_map(|tier| {
         let key = field(tier, "key")?;
         let has = flag(tier, "owned");
         let date = dates
            .as_ref()
            .and_then(|dates| field(dates, &key))
            .or_else(|| field(badge, "obtained_at").filter(|_| owned && opens.as_ref() == Some(&key)));
         let read = Tier {
            key:   key.clone(),
            name:  field(tier, "name").unwrap_or_else(|| key.clone()),
            owned: has,
            need:  if has { None } else { need_text(badge, tier, own) },
            icon:  icon(tier),
            date:  date.as_deref().and_then(obtained),
         };
         keys.push(key);
         Some(read)
      })
      .collect::<Vec<_>>();
   Some(Badge {
      title: field(badge, "name").unwrap_or_else(|| format!("Badge {id}")),
      tiers,
      icon: icon(badge),
      owned,
      opens: opens.and_then(|opens| keys.iter().position(|key| *key == opens)).unwrap_or(0),
      picked: None,
   })
}

/// The badges of `user`, whose locked tiers say how far off they are with
/// `own`.
async fn badges(user: u64, own: bool) -> Result<Vec<Badge>, String> {
   let response = get(format!("/users/{user}/badges")).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   let body = Value::parse(&response.body).ok_or("bad reply")?;
   let list = if body.kind() == Kind::Array { body.items() } else { body.get("badges").map(|list| list.items()).unwrap_or_default() };
   Ok(list
      .iter()
      .filter_map(|badge| read_badge(badge, own))
      .collect())
}

fn plain_box() -> BoxStyle {
   BoxStyle {
      row:          false,
      gap:          4,
      align:        Align::Center,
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

/// A badge's art, dimmed while its tier is locked.
fn art(url: String, size: u32, opacity: f32) -> Result<Node, UiError> {
   let frame = Node::create_box(TAG_INERT, &BoxStyle {
      opacity,
      ..plain_box()
   })?;
   frame.insert(
      &Node::create(
         TAG_INERT,
         &Component::Image(Image {
            url,
            width: size,
            height: size,
         }),
      )?,
      None,
   );
   Ok(frame)
}

/// The big preview: the shown tier's art with a lock and the eye button, its
/// name and what it takes.
fn hero(badge: &Badge, reveal: bool) -> Result<Node, UiError> {
   let row = Node::create(TAG_INERT, &Component::Row(stack(Space::Md, Align::Center)))?;
   let tier = badge.tiers.get(badge.picked.unwrap_or(badge.opens));
   let owned = tier.map_or(badge.owned, |tier| tier.owned);
   let locked = !owned && !reveal;
   if let Some(url) = tier
      .and_then(|tier| tier.icon.clone())
      .or_else(|| badge.icon.clone())
   {
      row.insert(&art(url, ICON, if locked { 0.35 } else { 1.0 })?, None);
   }
   if locked {
      row.insert(
         &Node::create(TAG_INERT, &Component::Icon(Icon::Svg(LOCK.to_owned())))?,
         None,
      );
   }
   let about = Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Xs, Align::Start)),
   )?;
   let title = tier.map_or(&badge.title, |tier| &tier.name);
   about.insert(
      &Node::create(TAG_INERT, &text(title.clone(), TextStyle::Label))?,
      None,
   );
   let status = match tier {
      Some(tier) if tier.owned => tier.date.clone(),
      Some(tier) if reveal => {
         Some(format!(
            "Preview \u{2022} {}",
            tier.need.as_deref().unwrap_or("Not unlocked yet")
         ))
      },
      Some(tier) => tier.need.clone(),
      None => None,
   };
   if let Some(status) = status {
      about.insert(
         &Node::create(TAG_INERT, &text(status, TextStyle::Muted))?,
         None,
      );
   }
   row.insert(&about, None);
   if badge.tiers.iter().any(|tier| !tier.owned) {
      let tip = if owned {
         "Only changes locked tiers"
      } else if reveal {
         "Show as locked"
      } else {
         "Show unlocked look"
      };
      let eye = Node::create(
         TAG_EYE,
         &Component::Button(Button {
            label:    tip.to_owned(),
            icon:     Some(Icon::Svg(
               if reveal { EYE } else { EYE_CLOSED }.to_owned(),
            )),
            style:    ButtonStyle::Icon,
            active:   reveal,
            disabled: false,
         }),
      )?;
      // Faint while the shown tier is one it changes nothing on.
      let frame = Node::create_box(TAG_INERT, &BoxStyle {
         opacity: if owned { 0.45 } else { 1.0 },
         hover: owned.then_some(BoxHover {
            background: None,
            border:     None,
            opacity:    0.8,
         }),
         ..plain_box()
      })?;
      frame.insert(&eye, None);
      row.insert(&frame, None);
   }
   Ok(row)
}

fn tier_button(tag: u32, tier: &Tier, selected: bool) -> Result<Node, UiError> {
   let button = Node::create_box(tag, &BoxStyle {
      width: Some(104),
      padding: (6, 8),
      background: selected.then(|| "background-mod-normal".to_owned()),
      border: Some(if selected { "text-brand" } else { "#00000000" }.to_owned()),
      border_width: 2,
      radius: 8,
      hover: (!selected).then(|| {
         BoxHover {
            background: Some("background-mod-subtle".to_owned()),
            border:     None,
            opacity:    1.0,
         }
      }),
      pressable: true,
      ..plain_box()
   })?;
   if let Some(url) = tier.icon.clone() {
      button.insert(
         &art(url, TIER_ICON, if tier.owned { 1.0 } else { 0.4 })?,
         None,
      );
   }
   let style = if tier.owned {
      TextStyle::Body
   } else {
      TextStyle::Muted
   };
   button.insert(
      &Node::create(TAG_INERT, &text(tier.name.clone(), style))?,
      None,
   );
   Ok(button)
}

fn badge_block(index: usize, badge: &Badge, reveal: bool) -> Result<Node, UiError> {
   let block = Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Sm, Align::Stretch)),
   )?;
   block.insert(&hero(badge, reveal)?, None);
   if badge.tiers.len() < 2 {
      return Ok(block);
   }
   block.insert(
      &Node::create_label(TAG_INERT, &Label {
         text:    "Click a tier to see it above.".to_owned(),
         size:    12,
         weight:  400,
         color:   Some("text-muted".to_owned()),
         opacity: 1.0,
         clip:    false,
      })?,
      None,
   );
   let grid = Node::create(
      TAG_INERT,
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Start,
         wrap:  true,
      }),
   )?;
   let base = u32::try_from(index).unwrap_or(0) * TIER_SPAN + TAG_TIERS;
   for (tag, (at, tier)) in (base..).zip(badge.tiers.iter().enumerate()) {
      grid.insert(
         &tier_button(tag, tier, at == badge.picked.unwrap_or(badge.opens))?,
         None,
      );
   }
   block.insert(&grid, None);
   Ok(block)
}

/// Redraws badge `only` of the open window, or all of them.
fn redraw(only: Option<usize>, reveal: bool) {
   STATE.with_borrow_mut(|state| {
      let Some(shown) = state.dialog.as_mut() else {
         return;
      };
      for (index, (badge, block)) in shown.badges.iter().zip(&mut shown.blocks).enumerate() {
         if only.is_some_and(|only| only != index) {
            continue;
         }
         match badge_block(index, badge, reveal) {
            Ok(fresh) => {
               shown.column.insert(&fresh, Some(block));
               shown.column.remove(block);
               *block = fresh;
            },
            Err(err) => {
               toast(&format!("Couldn't redraw the badges: {}", err.name()));
               return;
            },
         }
      }
   });
}

/// Shows tier `tag` stands for in the big preview of its badge.
fn pick(tag: u32) {
   let at = tag - TAG_TIERS;
   let (index, tier) = ((at / TIER_SPAN) as usize, (at % TIER_SPAN) as usize);
   let picked = STATE.with_borrow_mut(|state| {
      let badge = state
         .dialog
         .as_mut()
         .and_then(|shown| shown.badges.get_mut(index))?;
      (tier < badge.tiers.len()).then(|| badge.picked = Some(tier))
   });
   if picked.is_some() {
      redraw(Some(index), Options::load().reveal_locked);
   }
}

fn show(list: Vec<Badge>, own: bool) -> Result<(), UiError> {
   let root = Node::create(TAG_DIALOG, &Component::Scroll(Scroll {
      max_height: Some(600),
      columns:    1,
   }))?;
   let column = Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Xl, Align::Stretch)),
   )?;
   let reveal = Options::load().reveal_locked;
   let mut blocks = Vec::with_capacity(list.len());
   for (index, badge) in list.iter().enumerate() {
      let block = badge_block(index, badge, reveal)?;
      column.insert(&block, None);
      blocks.push(block);
   }
   root.insert(&column, None);
   let owned = list
      .iter()
      .filter(|badge| badge.owned || badge.tiers.iter().any(|tier| tier.owned))
      .count();
   let mounted = open_dialog(
      &Dialog {
         title:    if own { "Your Badges" } else { "Badges" }.to_owned(),
         subtitle: Some(format!("{owned} of {} badges unlocked", list.len())),
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )?;
   STATE.with_borrow_mut(|state| {
      state.dialog = Some(Shown {
         _mounted: mounted,
         column,
         blocks,
         badges: list,
      });
   });
   Ok(())
}

fn show_tier(args: &str) -> Option<Value> {
   match call(Surface::Profile.name(), ProfileOp::ShowBadgeTier.name(), args) {
      Ok(answer) => Value::parse(&answer),
      Err(err) => {
         write(Level::Info, &format!("the tier isn't shown: {}", err.name()));
         None
      },
   }
}

/// Reads your badges unless they are at hand. What a tier takes is the same
/// for everyone, but only yours say how far off it is.
async fn read_mine(own: bool) {
   let fresh = STATE.with_borrow(|state| {
      state
         .mine
         .as_ref()
         .is_some_and(|(at, mine, _)| *mine == own && now().saturating_sub(*at) < FRESH_MS)
   });
   let Some(me) = current_user().filter(|_| !fresh) else {
      return;
   };
   match badges(me, own).await {
      Ok(list) => {
         STATE.with_borrow_mut(|state| {
            // The window can be on a badge of someone else by now.
            if state.open.as_ref().is_some_and(|open| open.own == own) {
               state.mine = Some((now(), own, list));
            }
         });
      },
      Err(err) => write(Level::Warn, &format!("couldn't read the badges: {err}")),
   }
}

/// What Discord's window should show in place of its own choice.
fn showing(open: &Open, mine: &[Badge], reveal: bool) -> Option<Showing> {
   let first = &open.tiers.first()?.0;
   let badge = mine
      .iter()
      .find(|badge| badge.tiers.first().is_some_and(|tier| tier.key == *first));
   let key = open.picked.as_ref().or(open.shows.as_ref())?.clone();
   let owned = open.tiers.iter().find(|(known, _)| *known == key)?.1;
   // Until a tier is picked, Discord's own view stays, but for the eye.
   if open.picked.is_none() && (owned || !reveal) {
      return None;
   }
   let tier = badge.and_then(|badge| badge.tiers.iter().find(|tier| tier.key == key));
   let need = || {
      tier
         .and_then(|tier| tier.need.clone())
         .unwrap_or_else(|| "Not unlocked yet".to_owned())
   };
   let text = if !owned {
      if reveal {
         format!("Preview \u{2022} {}", need())
      } else {
         need()
      }
   } else {
      tier
         .filter(|_| open.own)
         .and_then(|tier| tier.date.as_ref())
         .map_or_else(|| "Unlocked".to_owned(), |date| format!("Unlocked {date}"))
   };
   Some(Showing { key, owned, text })
}

/// Brings Discord's window up to date with the pick and the eye.
fn update_window() {
   let reveal = Options::load().reveal_locked;
   let (shown, before) = STATE.with_borrow_mut(|state| {
      let Some(open) = &mut state.open else {
         return (None, false);
      };
      let mine = state
         .mine
         .as_ref()
         .filter(|(_, own, _)| *own == open.own)
         .map(|(.., mine)| mine.as_slice())
         .unwrap_or_default();
      let shown = showing(open, mine, reveal);
      let before = std::mem::replace(&mut open.opened, shown.is_some());
      (shown, before)
   });
   if let Some(shown) = &shown {
      let args = format!(
         r#"{{"key":{},"text":{}}}"#,
         shown.key.to_json(),
         shown.text.to_json()
      );
      show_tier(&args);
   } else if before {
      show_tier("{}");
   }
   draw_over(shown.as_ref(), reveal);
}

/// The eye beside the art of the big view, the lock on it, and the line
/// around the tier clicked.
fn draw_over(shown: Option<&Showing>, reveal: bool) {
   let (locked, badge_owned, tile) = STATE.with_borrow(|state| {
      let Some(open) = &state.open else {
         return (false, false, None);
      };
      let key = open.picked.as_ref().or(open.shows.as_ref());
      let tile = open
         .tiers
         .iter()
         .position(|(known, _)| Some(known) == key)
         .and_then(|at| open.tiles.get(at).copied());
      (
         open.tiers.iter().any(|(_, owned)| !owned),
         open.owned,
         tile.or(state.tile),
      )
   });
   let owned = shown.map_or(badge_owned, |shown| shown.owned);
   let at = |top: f32, left: f32| {
      Pin {
         on: VIEW_BOX,
         place: PinPlace::Over,
         inset: [Some(top), None, None, Some(left)],
         ..Pin::default()
      }
   };
   let [top, left, side] = ART;
   // It changes nothing on a tier that is owned.
   let idle = owned;
   let eye = Pin {
      size: Some(16.0),
      padding: [5.0, 5.0],
      radius: 13.0,
      icon: &[PinLayer {
         svg:   if reveal { WINDOW_EYE } else { WINDOW_EYE_CLOSED },
         color: None,
      }],
      color: Some(match (reveal, idle) {
         (true, true) => "text-brand/45",
         (true, false) => "text-brand",
         (false, true) => "interactive-icon-default/45",
         (false, false) => "interactive-icon-default",
      }),
      background: Some(if idle { "background-mod-normal" } else { "background-mod-strong" }),
      alpha: Some(if idle { 0.45 } else { 0.8 }),
      hover: Some(if idle { 0.8 } else { 1.0 }),
      tooltip: Some(if idle {
         "Only changes locked tiers"
      } else if reveal {
         "Show as locked"
      } else {
         "Show unlocked look"
      }),
      press: true,
      ..at(top, left + side + 8.0)
   };
   // Nothing fades the art itself, so what is behind it shows over it.
   let veil = Pin {
      size: Some(side),
      icon: &[PinLayer {
         svg:   DISC,
         color: None,
      }],
      color: Some("background-surface-high/60"),
      ..at(top, left)
   };
   let lock = Pin {
      size: Some(18.0),
      padding: [9.0, 9.0],
      radius: 18.0,
      icon: &[PinLayer {
         svg:   LOCK,
         color: None,
      }],
      color: Some("#ffffff"),
      background: Some("#000000"),
      alpha: Some(0.6),
      ..at(top + side / 2.0 - 18.0, left + side / 2.0 - 18.0)
   };
   let away = shown.is_some_and(|shown| !shown.owned) && !reveal;
   let marked = tile.into_iter().collect::<Vec<_>>();
   let mark = Pin {
      on: TILE_BOX,
      ids: &marked,
      place: PinPlace::Over,
      inset: [Some(0.0); 4],
      fill: true,
      background: Some("background-mod-normal"),
      radius: 8.0,
      border: Some(("text-brand", 1.0)),
      line: Some(2.0),
      ..Pin::default()
   };
   let mut over = Vec::new();
   for (wanted, tag, pin) in [
      (locked, TAG_WINDOW_EYE, eye),
      (away, TAG_MARK, veil),
      (away, TAG_MARK, lock),
      (!marked.is_empty(), TAG_MARK, mark),
   ] {
      if wanted {
         over.extend(pinned(tag, &pin));
      }
   }
   STATE.with_borrow_mut(|state| state.over = over);
}

fn pinned(tag: u32, pin: &Pin<'_>) -> Option<Listener> {
   listen(
      tag,
      Surface::Decorations.name(),
      DecorationsKind::Pin.name(),
      &pin.json(),
   )
   .inspect_err(|err| write(Level::Info, &format!("nothing on {}: {}", pin.on, err.name())))
   .ok()
}

/// Says over the tiers what a click on one does.
fn hint() -> Result<Mounted, UiError> {
   let line = Node::create_label(TAG_MARK, &Label {
      text:    "Click a tier to see it above.".to_owned(),
      size:    12,
      weight:  400,
      color:   Some("text-muted".to_owned()),
      opacity: 1.0,
      clip:    false,
   })?;
   let place = BoxPlace {
      on: TIERS_BOX,
      side: BoxSide::Start,
      wrap: true,
      ..BoxPlace::default()
   };
   mount_in_box(&place.json(), &line)
}

/// Follows Discord's own badge window, `false` in a client where it can't be
/// told what to show.
fn follow_window() -> bool {
   let Ok(shown) = listen(
      TAG_SHOWN,
      Surface::Profile.name(),
      ProfileKind::BadgeShown.name(),
      "null",
   ) else {
      return false;
   };
   let Some(press) = pinned(TAG_TILE, &Pin {
      on: TILE_BOX,
      place: PinPlace::Over,
      inset: [Some(0.0); 4],
      fill: true,
      // Seen under the pointer only.
      background: Some("background-mod-subtle"),
      alpha: Some(0.0),
      hover: Some(1.0),
      radius: 8.0,
      press: true,
      ..Pin::default()
   }) else {
      return false;
   };
   let hint = hint()
      .inspect_err(|err| write(Level::Info, &format!("no line over the tiers: {err:?}")))
      .ok();
   STATE.with_borrow_mut(|state| {
      state.hooks = vec![shown, press];
      state.hint = hint;
   });
   true
}

fn tiles(payload: &Value) -> Vec<u64> {
   payload
      .get("tiles")
      .map(|tiles| tiles.items().iter().filter_map(|tile| tile.text()?.parse().ok()).collect())
      .unwrap_or_default()
}

fn read_open(payload: &str) -> Option<Open> {
   let payload = Value::parse(payload)?;
   Some(Open {
      tiers:  payload
         .get("tiers")?
         .items()
         .iter()
         .filter_map(|tier| Some((field(tier, "key")?, flag(tier, "owned"))))
         .collect(),
      tiles:  tiles(&payload),
      shows:  field(&payload, "shows"),
      owned:  flag(&payload, "owned"),
      own:    flag(&payload, "own"),
      picked: field(&payload, "picked"),
      opened: false,
   })
}

/// Shows the tier whose tile was clicked.
fn click(payload: &str) {
   let Some(tile) = pin_ids(payload).last().copied() else {
      return;
   };
   let key = show_tier(&format!(r#"{{"tile":"{tile}"}}"#)).and_then(|tier| field(&tier, "key"));
   let Some(key) = key else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      state.tile = Some(tile);
      if let Some(open) = &mut state.open {
         open.picked = Some(key);
      }
   });
   update_window();
}

fn flip() {
   let reveal = !Options::load().reveal_locked;
   if !settings::set("revealLocked", &SettingValue::Switch(reveal)) {
      toast("Couldn't save the switch");
   }
}

struct BadgeTierViewer;

#[sunbird_sdk::plugin(
   grants: [discord_read, surfaces],
   platform: "desktop",
   settings: Options,
   description: "In Your Badges, click any tier to preview it in the big badge view. An eye button next to it shows locked tiers either locked or the way they look once unlocked.",
   version: "0.2.0",
   min_sunbird: "2027.01.02.0130",
   author: "Cindercord",
)]
impl Plugin for BadgeTierViewer {
   async fn init() -> Result<(), String> {
      if follow_window() {
         return Ok(());
      }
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
      match badges(id, current_user() == Some(id)).await {
         Ok(list) if list.is_empty() => toast("No tiered badges to show"),
         Ok(list) => {
            if let Err(err) = show(list, current_user() == Some(id)) {
               toast(&format!("Couldn't open the badges: {}", err.name()));
            }
         },
         Err(err) => toast(&format!("Couldn't load the badges: {err}")),
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      match tag {
         TAG_SHOWN => {
            let Some(open) = read_open(&payload) else {
               return;
            };
            let own = open.own;
            // The same badge again, now that its tiers are laid out.
            let laid = STATE.with_borrow_mut(|state| {
               let known = state.open.as_mut().filter(|known| {
                  !open.tiles.is_empty() && known.own == own && known.tiers == open.tiers
               })?;
               known.tiles.clone_from(&open.tiles);
               Some(())
            });
            if laid.is_some() {
               return update_window();
            }
            STATE.with_borrow_mut(|state| {
               state.tile = None;
               state.open = Some(open);
            });
            read_mine(own).await;
            update_window();
         },
         TAG_TILE => click(&payload),
         TAG_WINDOW_EYE => flip(),
         _ => {},
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_DIALOG, Event::Dismissed) => STATE.with_borrow_mut(|state| state.dialog = None),
         (TAG_EYE, Event::Press) => flip(),
         (tag, Event::Press) if tag >= TAG_TIERS => pick(tag),
         _ => {},
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      redraw(None, options.reveal_locked);
      if STATE.with_borrow(|state| state.open.is_some()) {
         update_window();
      }
   }
}
