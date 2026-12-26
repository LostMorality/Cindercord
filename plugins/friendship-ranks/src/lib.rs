//! Port of Equicord's FriendshipRanks.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/friendshipRanks

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      RequestError,
      Response,
      Route,
      get,
   },
   discord_write::intercept_responses,
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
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
   surfaces::{
      Listener,
      call,
      listen,
   },
   ui::{
      Align,
      BoxStyle,
      Component,
      Decorator,
      Dialog,
      DialogSize,
      Glyph,
      GlyphArt,
      Image,
      Justify,
      Label,
      Mounted,
      Node,
      Piece,
      Rendered,
      UiError,
      decorate,
      open_narrow_dialog,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   ProfileKind,
   Surface,
};

/// Discord's relationship type for a friend.
const FRIEND: u64 = 1;
const DAY_MS: i64 = 86_400_000;
/// How often the friend list is read again when it changes meanwhile.
const LOAD_TRIES: u32 = 3;

/// How the host spots a badge whose picture is not Discord's: the picture's
/// address in hex after this.
const MOD_ICON: &str = "phx_u_";
const MOD_ICON_URL: &str = "https://cdn.discordapp.com/badge-icons/phx_u_";
/// The badge window takes numeric ids. Clear of the ones global-badges and
/// platform-indicators make up.
const BADGE_ID_BASE: u64 = 2_100_000_000;
/// The size of the ranks' pictures.
const ICON_SIZE: u32 = 22;
/// A space of the description's 14 px text.
const WORD_GAP: u32 = 4;
/// Discord's common rarity, which the badge window shows no label for.
const COMMON: u32 = 1;

/// The original's 16 px icon in the 22 px box the host gives one in a message
/// header.
const FRIEND_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-4.5 -4.5 33 33"><path d="M13 10a4 4 0 1 0 0-8 4 4 0 0 0 0 8Z"/><path d="M3 5v-.75C3 3.56 3.56 3 4.25 3s1.24.56 1.33 1.25C6.12 8.65 9.46 12 13 12h1a8 8 0 0 1 8 8 2 2 0 0 1-2 2 .21.21 0 0 1-.2-.15 7.65 7.65 0 0 0-1.32-2.3c-.15-.2-.42-.06-.39.17l.25 2c.02.15-.1.28-.25.28H9a2 2 0 0 1-2-2v-2.22c0-1.57-.67-3.05-1.53-4.37A15.85 15.85 0 0 1 3 5Z"/></svg>"#;

struct Rank {
   title:       &'static str,
   description: &'static str,
   /// In days.
   requirement: f64,
   icon:        &'static str,
}

const RANKS: [Rank; 7] = [
   Rank {
      title:       "Sprout",
      description: "Your friendship is just starting",
      requirement: 0.0,
      icon:        "https://equicord.org/assets/plugins/friendshipRanks/sprout.png",
   },
   Rank {
      title:       "Blooming",
      description: "Your friendship is getting there! (1 Month)",
      requirement: 30.0,
      icon:        "https://equicord.org/assets/plugins/friendshipRanks/blooming.png",
   },
   Rank {
      title:       "Burning",
      description: "Your friendship has reached terminal velocity (3 Months)",
      requirement: 90.0,
      icon:        "https://equicord.org/assets/plugins/friendshipRanks/burning.png",
   },
   Rank {
      title:       "Fighter",
      description: "Your friendship is strong (6 Months)",
      requirement: 182.5,
      icon:        "https://equicord.org/assets/plugins/friendshipRanks/fighter.png",
   },
   Rank {
      title:       "Star",
      description: "Your friendship has been going on for a WHILE (1 Year)",
      requirement: 365.0,
      icon:        "https://equicord.org/assets/plugins/friendshipRanks/star.png",
   },
   Rank {
      title:       "Royal",
      description: "Your friendship has gone through thick and thin- a whole 2 years!",
      requirement: 730.0,
      icon:        "https://equicord.org/assets/plugins/friendshipRanks/royal.png",
   },
   Rank {
      title:       "Besties",
      description: "How do you even manage this??? (5 Years)",
      requirement: 1826.25,
      icon:        "https://equicord.org/assets/plugins/friendshipRanks/besties.png",
   },
];

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showFriendsInChat",
      title = "Show Friends In Chat",
      description = "Show a friend icon on messages from friends.",
      default = false
   )]
   show_friends_in_chat: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Ready,
   RelationshipAdd,
   RelationshipUpdate,
   RelationshipRemove,
   Profile,
   Badges,
   InChat,
   Pressed,
   Window,
}

#[derive(Default)]
struct State {
   /// Each friend, with when they became one in milliseconds since the epoch
   /// where Discord says.
   friends:       HashMap<u64, Option<i64>>,
   loaded:        bool,
   /// Counts what changed `friends`, so a read that crossed a change is not
   /// kept.
   changes:       u64,
   /// Whether more than one account was seen signed in.
   several:       bool,
   decorator:     Option<Decorator>,
   subscriptions: Vec<Subscription>,
   interceptors:  Vec<Interceptor>,
   listener:      Option<Listener>,
   /// The window of the rank last pressed.
   window:        Option<Mounted>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

#[derive(sunbird_sdk::ToJson)]
struct ProfileBadge {
   id:              String,
   description:     String,
   icon:            String,
   simple_icon_url: String,
}

#[derive(sunbird_sdk::ToJson)]
struct DirectoryBadge {
   badge_id:                u64,
   name:                    String,
   description:             String,
   info_label:              String,
   rarity:                  u32,
   simple_icon_url:         String,
   simple_icon_raster_url:  String,
   complex_icon_static_url: String,
   is_earnable:             bool,
   owned:                   bool,
   hidden:                  bool,
}

/// Days from the epoch to a civil date, after Howard Hinnant's
/// `days_from_civil`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let year_of_era = year - era * 400;
   let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
   era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

/// Milliseconds since the epoch of a time like
/// `2026-12-11T10:00:00.000000+00:00`.
fn parse_iso(text: &str) -> Option<i64> {
   let number = |range: std::ops::Range<usize>| -> Option<i64> {
      let part = text.get(range)?;
      part
         .bytes()
         .all(|byte| byte.is_ascii_digit())
         .then(|| part.parse().ok())?
   };
   let days = days_from_civil(number(0..4)?, number(5..7)?, number(8..10)?);
   let seconds = number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?;
   let mut rest = text.get(19..)?;
   let mut millis = 0;
   if let Some(fraction) = rest.strip_prefix('.') {
      let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
      millis = format!("{:0<3}", &fraction[..digits])
         .get(..3)?
         .parse()
         .ok()?;
      rest = &fraction[digits..];
   }
   let offset = match rest.as_bytes().first() {
      None | Some(b'Z') => 0,
      Some(sign @ (b'+' | b'-')) => {
         let hours = rest.get(1..3)?.parse::<i64>().ok()?;
         let minutes = rest.get(4..6)?.parse::<i64>().ok()?;
         let offset = (hours * 60 + minutes) * 60;
         if *sign == b'-' { -offset } else { offset }
      },
      Some(_) => return None,
   };
   Some(days * DAY_MS + (seconds - offset) * 1000 + millis)
}

/// The rank of `user`, if they are a friend. As in the original, a friendship
/// exactly as many days old as a rank asks for has none that day.
fn rank_of(user: u64) -> Option<(usize, &'static Rank)> {
   let since = STATE.with_borrow(|state| state.friends.get(&user).copied())??;
   let age = i64::try_from(now()).ok()? - since;
   let days = age.div_euclid(DAY_MS) as f64;
   RANKS.iter().enumerate().find(|(index, rank)| {
      days > rank.requirement
         && RANKS
            .get(index + 1)
            .is_none_or(|next| days < next.requirement)
   })
}

fn relationship_user(entry: &Value) -> Option<u64> {
   entry
      .get("id")
      .or_else(|| entry.get("user_id"))
      .or_else(|| entry.get("user")?.get("id"))?
      .unsigned()
}

fn since(entry: &Value) -> Option<i64> {
   parse_iso(&entry.get("since")?.text()?)
}

fn redraw(user: Option<u64>) {
   STATE.with_borrow(|state| {
      if let Some(decorator) = &state.decorator {
         decorator.invalidate(user);
      }
   });
}

fn replace_friends(list: &Value) {
   let friends = list
      .items()
      .iter()
      .filter(|entry| entry.get("type").and_then(|kind| kind.unsigned()) == Some(FRIEND))
      .filter_map(|entry| Some((relationship_user(entry)?, since(entry))))
      .collect();
   STATE.with_borrow_mut(|state| {
      state.changes += 1;
      state.friends = friends;
      state.loaded = true;
   });
   redraw(None);
}

/// Applies a relationship event, which can leave out what did not change.
fn apply(entry: &Value) {
   let Some(user) = relationship_user(entry) else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      state.changes += 1;
      let before = state.friends.remove(&user);
      let friend = match entry.get("type").and_then(|kind| kind.unsigned()) {
         Some(kind) => kind == FRIEND,
         None => before.is_some(),
      };
      if friend {
         state
            .friends
            .insert(user, since(entry).or(before.flatten()));
      }
   });
   redraw(Some(user));
}

/// Reads the friend list from Discord. Whether it did.
async fn load_friends() -> bool {
   for _ in 0..LOAD_TRIES {
      let account = current_user();
      let changes = STATE.with_borrow(|state| state.changes);
      let response = match get("/users/@me/relationships".to_owned()).await {
         Ok(response) => response,
         // READY brings them once the session is up.
         Err(RequestError::NoSessionYet) => return false,
         Err(err) => {
            write(
               Level::Warn,
               &format!("could not list friends: {}", err.name()),
            );
            return false;
         },
      };
      // Another account came to the front or the list changed meanwhile, so
      // the answer can be out of date.
      if current_user() != account || STATE.with_borrow(|state| state.changes) != changes {
         continue;
      }
      return match Value::parse(&response.body) {
         Some(list) if response.status == 200 && list.kind() == Kind::Array => {
            replace_friends(&list);
            true
         },
         _ => {
            write(
               Level::Warn,
               &format!("could not list friends: HTTP {}", response.status),
            );
            false
         },
      };
   }
   false
}

/// Follows a relationship event. With several accounts signed in, the event
/// doesn't say whose it is, so the front account's list is read again.
async fn relationship_changed(tag: Hook, entry: &Value) {
   if STATE.with_borrow(|state| state.several) {
      STATE.with_borrow_mut(|state| state.changes += 1);
      if load_friends().await {
         return;
      }
   }
   if tag == Hook::RelationshipRemove {
      if let Some(user) = relationship_user(entry) {
         STATE.with_borrow_mut(|state| {
            state.changes += 1;
            state.friends.remove(&user);
         });
         redraw(Some(user));
      }
   } else {
      apply(entry);
   }
}

fn show_in_chat(on: bool) {
   let decorator = on
      .then(|| decorate(Hook::InChat.into(), Decoration::AuthorName.name(), 0))
      .and_then(|decorator| {
         decorator
            .inspect_err(|err| {
               write(
                  Level::Warn,
                  &format!("no friend icons in chat here: {}", err.name()),
               );
            })
            .ok()
      });
   STATE.with_borrow_mut(|state| state.decorator = decorator);
}

fn hex(text: &str) -> String {
   text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

fn from_a_mod(badge: &Value) -> bool {
   let has = |key: &str, mark: &str| {
      badge
         .get(key)
         .and_then(|value| value.text())
         .is_some_and(|text| text.contains(mark))
   };
   has("icon", MOD_ICON) || has("simple_icon_url", MOD_ICON_URL)
}

/// `data` with `badge` after the badges of other mods and ahead of Discord's,
/// where the original puts it.
fn with_badge(data: &Value, badge: &str) -> Option<String> {
   let mut badges = data
      .get("badges")
      .map(|badges| badges.items())
      .unwrap_or_default();
   let at = badges.iter().take_while(|badge| from_a_mod(badge)).count();
   badges.insert(at, Value::parse(badge)?);
   let badges = badges
      .iter()
      .map(|badge| badge.to_text())
      .collect::<Vec<_>>();
   data
      .set("badges", &format!("[{}]", badges.join(",")))
      .then(|| data.to_text())
}

/// A row or column as wide as the window, its content in the middle.
fn centered(row: bool, gap: u32, padding: u32) -> BoxStyle {
   BoxStyle {
      row,
      gap,
      align: Align::Center,
      justify: Justify::Center,
      wrap: false,
      fill: true,
      width: None,
      min_width: None,
      max_width: None,
      height: None,
      padding: (padding, padding),
      margin: (0, 0),
      background: None,
      border: None,
      border_width: 0,
      radius: 0,
      opacity: 1.0,
      hover: None,
      pressable: false,
   }
}

fn label(text: &str, size: u32, weight: u32) -> Result<Node, UiError> {
   Node::create_label(Hook::Window.into(), &Label {
      text: text.to_owned(),
      size,
      weight,
      color: None,
      opacity: 1.0,
      clip: false,
   })
}

/// Opens the window a press on the badge of `rank` shows.
fn open_rank(rank: &Rank) -> Result<Mounted, UiError> {
   let tag = Hook::Window.into();
   let root = Node::create_box(tag, &centered(false, 0, 0))?;
   let title = Node::create_box(tag, &centered(true, 4, 0))?;
   let icon = Component::Image(Image {
      url:    rank.icon.to_owned(),
      width:  ICON_SIZE,
      height: ICON_SIZE,
   });
   title.insert(&Node::create(tag, &icon)?, None);
   title.insert(&label(rank.title, 20, 700)?, None);
   root.insert(&title, None);
   // A label starts each of its lines on the left, so every word is one and the
   // row puts its lines in the middle, as the original's text is.
   let text = Node::create_box(tag, &BoxStyle {
      wrap: true,
      ..centered(true, WORD_GAP, 16)
   })?;
   for word in rank.description.split_whitespace() {
      text.insert(&label(word, 14, 400)?, None);
   }
   root.insert(&text, None);
   let dialog = Dialog {
      // The title is the root's first child, for its picture.
      title:    String::new(),
      subtitle: None,
      size:     DialogSize::Small,
   };
   open_narrow_dialog(&dialog, &root, None)
}

/// Takes the presses of the ranks' badges, where the host reports them.
/// Elsewhere Discord opens its own badge window, which has the rank's text.
fn watch_presses() -> Option<Listener> {
   let ids = (BADGE_ID_BASE..)
      .take(RANKS.len())
      .map(|id| format!("\"{id}\""))
      .collect::<Vec<_>>();
   listen(
      Hook::Pressed.into(),
      Surface::Profile.name(),
      ProfileKind::Pressed.name(),
      &format!("{{\"badges\":[{}]}}", ids.join(",")),
   )
   .map_err(|err| {
      write(
         Level::Warn,
         &format!("no window for a pressed rank: {}", err.name()),
      );
   })
   .ok()
}

/// The rank whose badge a press was on.
fn pressed_rank(payload: &str) -> Option<&'static Rank> {
   let json = Value::parse(payload)?;
   if json.get("what")?.text()? != "badge" {
      return None;
   }
   let id = json.get("id")?.unsigned()?.checked_sub(BADGE_ID_BASE)?;
   RANKS.get(usize::try_from(id).ok()?)
}

struct FriendshipRanks;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [gateway, discord_write, http, surfaces],
   description: "Adds badges showcasing how long you have been friends with a user for",
   version: "1.1.0",
   min_sunbird: "2026.12.24.1700",
   author: "Samwich, luca.beyer",
   platform: "desktop",
)]
impl Plugin for FriendshipRanks {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let subscriptions = [
         (Hook::Ready, Event::Ready),
         (Hook::RelationshipAdd, Event::RelationshipAdd),
         (Hook::RelationshipUpdate, Event::RelationshipUpdate),
         (Hook::RelationshipRemove, Event::RelationshipRemove),
      ]
      .into_iter()
      .map(|(hook, event)| subscribe(hook.into(), event.name(), all))
      .collect::<Result<Vec<_>, _>>()?;
      let interceptors = [(Hook::Profile, Api::Profile), (Hook::Badges, Api::Badges)]
         .into_iter()
         .map(|(hook, api)| {
            intercept_responses(hook.into(), &Route {
               method:   Some(Method::Get),
               endpoint: api.into(),
            })
         })
         .collect();
      STATE.with_borrow_mut(|state| {
         state.subscriptions = subscriptions;
         state.interceptors = interceptors;
         state.listener = watch_presses();
      });
      show_in_chat(Options::load().show_friends_in_chat);
      load_friends().await;
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      show_in_chat(options.show_friends_in_chat);
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| {
         state.changes += 1;
         state.several = true;
         state.friends.clear();
         state.loaded = false;
      });
      redraw(None);
      load_friends().await;
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      match tag {
         Hook::Ready => {
            // Desktop keeps every signed-in account connected, each with a
            // READY of its own.
            let account = json
               .get("user")
               .and_then(|user| user.get("id"))
               .and_then(|id| id.unsigned());
            if account.is_some() && current_user().is_some() && account != current_user() {
               STATE.with_borrow_mut(|state| state.several = true);
               return;
            }
            match json.get("relationships") {
               Some(list) => replace_friends(&list),
               None => {
                  load_friends().await;
               },
            }
         },
         Hook::RelationshipAdd | Hook::RelationshipUpdate | Hook::RelationshipRemove => {
            relationship_changed(tag, &json).await;
         },
         Hook::Profile | Hook::Badges | Hook::InChat | Hook::Pressed | Hook::Window => {},
      }
   }

   async fn discord_rewrite_response(
      tag: Hook,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      let user = request.user?;
      // Discord answers 404 for someone with no badges of its own.
      let none = tag == Hook::Badges && status == 404;
      if !none && !(200..300).contains(&status) {
         return None;
      }
      if !STATE.with_borrow(|state| state.loaded) {
         load_friends().await;
      }
      let (index, rank) = rank_of(user)?;
      let id = BADGE_ID_BASE + index as u64;
      let icon = format!("{MOD_ICON}{}", hex(rank.icon));
      let badge = if tag == Hook::Profile {
         ProfileBadge {
            id: id.to_string(),
            description: rank.title.to_owned(),
            icon,
            simple_icon_url: rank.icon.to_owned(),
         }
         .to_json()
      } else {
         let url = format!("{MOD_ICON_URL}{}.png", hex(rank.icon));
         DirectoryBadge {
            badge_id:                id,
            name:                    rank.title.to_owned(),
            description:             rank.description.to_owned(),
            info_label:              "Equicord".to_owned(),
            rarity:                  COMMON,
            simple_icon_url:         url.clone(),
            simple_icon_raster_url:  url.clone(),
            complex_icon_static_url: url,
            is_earnable:             true,
            owned:                   true,
            hidden:                  false,
         }
         .to_json()
      };
      let data = if none {
         Value::parse("{}")?
      } else {
         Value::parse(&body.text()?)?
      };
      if data.kind() != Kind::Object {
         return None;
      }
      Some(Response {
         status: if none { 200 } else { status },
         body:   with_badge(&data, &badge)?,
      })
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(rank) = pressed_rank(&payload) else {
         return;
      };
      match open_rank(rank) {
         Ok(window) => STATE.with_borrow_mut(|state| state.window = Some(window)),
         Err(err) => {
            write(
               Level::Error,
               &format!("could not open {}: {}", rank.title, err.name()),
            );
         },
      }
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      STATE
         .with_borrow(|state| state.friends.contains_key(&id))
         .then(|| {
            // Older hosts draw it without the tooltip.
            let _ = call(
               Surface::Decorations.name(),
               DecorationsOp::Detail.name(),
               &Detail {
                  pieces: &[PieceDetail {
                     tooltip: Some("Friend"),
                     ..PieceDetail::default()
                  }],
                  ..Detail::default()
               }
               .json(),
            );
            Rendered {
               pieces: vec![Piece {
                  text:  "Friend".to_owned(),
                  color: None,
                  icons: vec![Glyph {
                     art:   GlyphArt::Svg(FRIEND_ICON.to_owned()),
                     color: None,
                     uri:   None,
                  }],
               }],
               tint:   None,
            }
         })
   }
}
