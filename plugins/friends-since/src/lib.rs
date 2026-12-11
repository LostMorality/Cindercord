use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      local_offset,
      sleep,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   ui::{
      Action,
      Choice,
      Decorator,
      MenuAction,
      MenuTarget,
      Piece,
      Rendered,
      add_menu_action,
      add_profile_section,
   },
};
use sunbird_sdk::{
   Event,
   ProfileKind,
   ProfileOp,
   Surface,
};

/// Discord's relationship type for a friend.
const FRIEND: i64 = 1;
const MONTHS: [&str; 12] = [
   "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const LOAD_TRIES: u32 = 20;
const LOAD_RETRY_MS: u32 = 3_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Menu,
   Profile,
   Ready,
   Add,
   Update,
   Remove,
   Load,
}

#[derive(Default)]
struct State {
   /// Each friend's id and when the friendship started, in ms since the Unix epoch.
   since:   HashMap<u64, u64>,
   hooks:   Vec<Subscription>,
   menu:    Option<Action>,
   profile: Option<Decorator>,
   /// The `profile` surface's sections hook, where the host draws one.
   section: Option<Listener>,
}

impl State {
   /// Takes one relationship object, from the REST list, READY or a relationship event.
   fn read(&mut self, json: &Value) {
      let Some(user) = json
         .get("id")
         .or_else(|| json.get("user_id"))
         .and_then(|id| id.unsigned())
         .or_else(|| json.get("user")?.get("id")?.unsigned())
      else {
         return;
      };
      let friend = json.get("type").and_then(|kind| kind.integer()) == Some(FRIEND);
      let since = json
         .get("since")
         .and_then(|since| since.text())
         .and_then(|text| parse_iso(&text));
      match (friend, since) {
         (true, Some(since)) => {
            self.since.insert(user, since);
         },
         // A relationship that is no friendship any more, like a block.
         (false, _) => {
            self.since.remove(&user);
         },
         (true, None) => {},
      }
      self.redraw(Some(user));
   }

   fn read_list(&mut self, list: &Value) {
      if list.kind() != Kind::Array {
         return;
      }
      self.since.clear();
      for item in list.items() {
         self.read(&item);
      }
      self.redraw(None);
   }

   fn redraw(&self, user: Option<u64>) {
      if let Some(profile) = &self.profile {
         profile.invalidate(user);
      }
      if self.section.is_some() {
         let args = user.map_or_else(|| "null".to_owned(), |user| format!("{{\"user\":\"{user}\"}}"));
         let _ = call(Surface::Profile.name(), ProfileOp::Refresh.name(), &args);
      }
   }

   fn label(&self, user: u64) -> Option<String> {
      self.since.get(&user).map(|&ms| format_date(ms))
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// One section of the `profile` surface's `sections` answer.
#[derive(sunbird_sdk::ToJson)]
struct Section {
   title: String,
   lines: Vec<String>,
}

/// The `sections` answer for the profile in `payload`, `None` when that
/// user isn't a friend.
fn section_json(payload: &str) -> Option<String> {
   let user = Value::parse(payload)?.get("user")?.text()?.parse::<u64>().ok()?;
   let date = STATE.with_borrow(|state| state.label(user))?;
   Some(
      vec![Section {
         title: "Friends Since".to_owned(),
         lines: vec![date],
      }]
      .to_json(),
   )
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let yoe = year - era * 400;
   let mp = (month + 9) % 12;
   let doy = (153 * mp + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

/// The year, month (1 to 12) and day of a count of days since 1970-01-01.
const fn civil_from_days(days: i64) -> (i64, usize, i64) {
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z - era * 146_097;
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
   #[expect(clippy::cast_sign_loss, clippy::cast_possible_truncation, reason = "1 to 12")]
   let month = month as usize;
   (year, month, day)
}

fn number(text: &str, range: std::ops::Range<usize>) -> Option<i64> {
   let part = text.get(range)?;
   if !part.bytes().all(|byte| byte.is_ascii_digit()) {
      return None;
   }
   part.parse().ok()
}

/// Milliseconds since the Unix epoch for an ISO 8601 time like Discord's
/// `2023-04-01T12:34:56.123000+00:00`.
fn parse_iso(text: &str) -> Option<u64> {
   let year = number(text, 0..4)?;
   let month = number(text, 5..7)?;
   let day = number(text, 8..10)?;
   if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
      return None;
   }
   let (hour, minute, second) = if text.len() >= 19 {
      (number(text, 11..13)?, number(text, 14..16)?, number(text, 17..19)?)
   } else {
      (0, 0, 0)
   };
   let rest = text.get(19..).unwrap_or("");
   let rest = rest.strip_prefix('.').map_or(rest, |fraction| {
      fraction.trim_start_matches(|ch: char| ch.is_ascii_digit())
   });
   let offset = match rest.as_bytes() {
      [sign @ (b'+' | b'-'), ..] if rest.len() >= 6 => {
         let minutes = number(rest, 1..3)? * 60 + number(rest, 4..6)?;
         if *sign == b'-' { -minutes } else { minutes }
      },
      _ => 0,
   };
   let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second
      - offset * 60;
   u64::try_from(seconds).ok()?.checked_mul(1_000)
}

/// A date like `Apr 1, 2023` in the device's time zone.
fn format_date(ms: u64) -> String {
   let offset = i64::from(local_offset(ms).unwrap_or(0));
   let seconds = i64::try_from(ms / 1_000).unwrap_or(0) + offset;
   let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
   format!("{} {day}, {year}", MONTHS[month - 1])
}

async fn load() -> Result<(), String> {
   for attempt in 1..=LOAD_TRIES {
      match get("/users/@me/relationships".to_owned()).await {
         Ok(response) if (200..300).contains(&response.status) => {
            let list = Value::parse(&response.body).ok_or("relationships are not JSON")?;
            STATE.with_borrow_mut(|state| state.read_list(&list));
            return Ok(());
         },
         Ok(response) => return Err(format!("relationships HTTP {}", response.status)),
         Err(RequestError::NoSessionYet) if attempt < LOAD_TRIES => sleep(LOAD_RETRY_MS).await,
         Err(err) => return Err(format!("relationships: {err:?}")),
      }
   }
   Err("no session to read relationships".to_owned())
}

struct FriendsSince;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_read, surfaces],
   description: "Shows the date you became friends with someone",
   version: "0.1.0",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for FriendsSince {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      for (hook, event) in [
         (Hook::Ready, Event::Ready.name()),
         (Hook::Add, Event::RelationshipAdd.name()),
         (Hook::Update, Event::RelationshipUpdate.name()),
         (Hook::Remove, Event::RelationshipRemove.name()),
      ] {
         match subscribe(hook.into(), event, all) {
            Ok(subscription) => hooks.push(subscription),
            Err(err) => write(Level::Warn, &format!("{event} is not tracked: {err:?}")),
         }
      }
      // A "Friends Since" section on profiles, like the original. Where the
      // host has no profile surface: a submenu row on people (desktop) or the
      // older profile section (phones).
      let section = listen(Hook::Profile.into(), Surface::Profile.name(), ProfileKind::Sections.name(), "null")
         .map_err(|err| write(Level::Info, &format!("no profile surface: {}", err.name())))
         .ok();
      let (menu, profile) = if section.is_some() {
         (None, None)
      } else {
         // Desktop: a submenu row on people, whose one entry is the date.
         let menu = add_menu_action(Hook::Menu.into(), MenuTarget::User, &MenuAction {
            row:         Choice {
               label:  "Friends Since".to_owned(),
               icon:   None,
               danger: false,
            },
            priority:    0,
            conditional: true,
            children:    vec![Choice {
               label:  "Unknown".to_owned(),
               icon:   None,
               danger: false,
            }],
         })
         .map_err(|err| write(Level::Info, &format!("no menu row on people: {}", err.name())))
         .ok();
         // Phones: a section on profiles.
         let profile = add_profile_section(Hook::Profile.into(), "Friends Since", 0)
            .map_err(|err| write(Level::Info, &format!("no profile section: {}", err.name())))
            .ok();
         (menu, profile)
      };
      if section.is_none() && menu.is_none() && profile.is_none() {
         return Err("this client has no place to show the date".to_owned());
      }
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.menu = menu;
         state.profile = profile;
         state.section = section;
      });
      defer(Hook::Load.into(), 0);
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      if let Err(err) = load().await {
         write(Level::Warn, &err);
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      STATE.with_borrow_mut(|state| {
         match tag {
            Hook::Ready => {
               if let Some(list) = json.get("relationships") {
                  state.read_list(&list);
               }
            },
            Hook::Add | Hook::Update => state.read(&json),
            Hook::Remove => {
               if let Some(user) = json.get("id").and_then(|id| id.unsigned()) {
                  state.since.remove(&user);
                  state.redraw(Some(user));
               }
            },
            _ => {},
         }
      });
   }

   fn surface_filter(tag: Hook, _area: String, kind: String, payload: String) -> Option<String> {
      (tag == Hook::Profile && kind == ProfileKind::Sections.name()).then(|| section_json(&payload))?
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      if tag != Hook::Profile {
         return None;
      }
      let text = STATE.with_borrow(|state| state.label(id))?;
      Some(Rendered {
         pieces: vec![Piece {
            text,
            color: None,
            icons: Vec::new(),
         }],
         tint:   None,
      })
   }

   fn menu_action_visible(_tag: Hook, target: MenuTarget, id: u64) -> bool {
      target == MenuTarget::User && STATE.with_borrow(|state| state.since.contains_key(&id))
   }

   fn menu_children(_tag: Hook, target: MenuTarget, id: u64) -> Vec<Choice> {
      if target != MenuTarget::User {
         return Vec::new();
      }
      STATE
         .with_borrow(|state| state.label(id))
         .map(|label| {
            vec![Choice {
               label,
               icon: None,
               danger: false,
            }]
         })
         .unwrap_or_default()
   }
}
