use std::{
   cell::{
      Cell as Counter,
      RefCell,
   },
   collections::HashMap,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   ui::{
      Decorator,
      Frames,
      Glyph,
      GlyphArt,
      Piece,
      Rendered,
      current_place,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   Event,
};

const TYPING_MS: u64 = 10_000;
/// How often the open channel is looked at while its dots are to stay hidden.
const PLACE_MS: u64 = 500;
const COLOR: u32 = 0xffdbdee1;
const FRAMES: usize = 24;
const FRAME_MS: u32 = 60;
const BLOCKED: u64 = 2;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "includeCurrentChannel",
      title = "Include Current Channel",
      description = "Whether to show the typing indicator for the currently selected channel",
      default = true
   )]
   include_current_channel: bool,
   #[setting(
      key = "includeMutedChannels",
      title = "Include Muted Channels",
      description = "Whether to show the typing indicator for muted channels.",
      default = false
   )]
   include_muted_channels:  bool,
   #[setting(
      key = "includeIgnoredUsers",
      title = "Include Ignored Users",
      description = "Whether to show the typing indicator for ignored users.",
      default = false
   )]
   include_ignored_users:   bool,
   #[setting(
      key = "includeBlockedUsers",
      title = "Include Blocked Users",
      description = "Whether to show the typing indicator for blocked users.",
      default = false
   )]
   include_blocked_users:   bool,
}

fn dots() -> Vec<String> {
   (0..FRAMES)
      .map(|frame| {
         let circles = [4, 12, 20]
            .iter()
            .enumerate()
            .map(|(i, cx)| {
               let at = (frame as i64 * i64::from(FRAME_MS) - i as i64 * 160).rem_euclid(1440);
               let pulse = if at < 576 {
                  (at as f64 / 576.0 * std::f64::consts::PI).sin()
               } else {
                  0.0
               };
               format!(
                  r#"<circle cx="{cx}" cy="12" r="{:.2}" opacity="{:.2}"/>"#,
                  2.6 + pulse,
                  0.4 + 0.6 * pulse
               )
            })
            .collect::<String>();
         format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{circles}</svg>"#)
      })
      .collect()
}

/// Someone typing.
#[derive(Clone, Copy)]
struct Typist {
   until:    u64,
   relation: Relation,
}

/// What the account has set for someone. Nobody shows before it is known.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Relation {
   Unknown,
   Neither,
   Blocked,
   Ignored,
}

#[derive(Default)]
struct Room {
   typists: HashMap<u64, Typist>,
   muted:   bool,
}

impl Room {
   fn shows(&self, channel: u64, options: &Options) -> bool {
      let now = now();
      (options.include_muted_channels || !self.muted)
         && (options.include_current_channel || current_place().channel != Some(channel))
         && self.typists.values().any(|typist| {
            typist.until > now
               && match typist.relation {
                  Relation::Unknown => false,
                  Relation::Neither => true,
                  Relation::Blocked => options.include_blocked_users,
                  Relation::Ignored => options.include_ignored_users,
               }
         })
   }
}

thread_local! {
   static TYPING: RefCell<HashMap<u64, Room>> = RefCell::new(HashMap::new());
   /// Counts account switches, so what was read for the last one is dropped.
   static ACCOUNT: Counter<u32> = const { Counter::new(0) };
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
}

fn redraw(channel: Option<u64>) {
   DECORATOR.with_borrow(|decorator| {
      if let Some(decorator) = decorator {
         decorator.invalidate(channel);
      }
   });
}

fn prune(channel_id: u64, user_id: Option<u64>) {
   let changed = TYPING.with_borrow_mut(|typing| {
      let Some(room) = typing.get_mut(&channel_id) else {
         return false;
      };
      let now = now();
      let before = room.typists.len();
      room
         .typists
         .retain(|user, typist| Some(*user) != user_id && typist.until > now);
      let changed = room.typists.len() != before;
      if room.typists.is_empty() {
         typing.remove(&channel_id);
      }
      changed
   });
   if changed {
      redraw(Some(channel_id));
   }
}

async fn row(query: &str, key: String) -> Option<Value> {
   let rows = sql(query.to_owned(), vec![key])
      .await
      .inspect_err(|err| write(Level::Warn, &format!("reading the cache: {err}")))
      .ok()?;
   match rows.rows.into_iter().next()?.into_iter().next()? {
      Cell::Text(text) => Value::parse(&text),
      _ => None,
   }
}

fn on(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|found| found.boolean()) == Some(true)
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

async fn relation(user: u64) -> Relation {
   let known = row(
      "SELECT CAST(v AS TEXT) FROM relationships WHERE k = ? LIMIT 1",
      format!("{user:020}"),
   )
   .await;
   match known {
      Some(known) if unsigned(&known, "type") == Some(BLOCKED) => Relation::Blocked,
      Some(known) if on(&known, "user_ignored") => Relation::Ignored,
      _ => Relation::Neither,
   }
}

/// Whether `channel` itself is muted, and its mute has not run out.
async fn muted(guild: Option<u64>, channel: u64) -> bool {
   let settings = row(
      "SELECT CAST(v AS TEXT) FROM user_guild_settings WHERE coalesce(json_extract(CAST(v AS \
       TEXT), '$.guild_id'), '') || '' = ? LIMIT 1",
      guild.map(|guild| guild.to_string()).unwrap_or_default(),
   )
   .await;
   settings
      .and_then(|settings| settings.get("channel_overrides"))
      .map(|overrides| overrides.items())
      .unwrap_or_default()
      .iter()
      .find(|set| unsigned(set, "channel_id") == Some(channel))
      .is_some_and(|set| {
         let end = set
            .get("mute_config")
            .and_then(|config| config.get("end_time")?.text())
            .and_then(|end| time(&end));
         on(set, "muted") && end.is_none_or(|end| end > now())
      })
}

/// The UTC time `text` names, like `2026-01-01T00:00:00.000000+00:00`, in
/// milliseconds since 1970.
fn time(text: &str) -> Option<u64> {
   let part = |from: usize, to: usize| text.get(from..to)?.parse::<u64>().ok();
   let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
   let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
   if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
      return None;
   }
   // Counted from March, so a leap day ends its year.
   let (year, month) = if month > 2 {
      (year, month - 3)
   } else {
      (year - 1, month + 9)
   };
   let days =
      year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1 - 719_468;
   Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

/// Takes in that `user` types in `channel`, until they stop.
async fn follow(guild: Option<u64>, channel: u64, user: u64) {
   let until = now() + TYPING_MS;
   TYPING.with_borrow_mut(|typing| {
      typing
         .entry(channel)
         .or_default()
         .typists
         .entry(user)
         .or_insert(Typist {
            until,
            relation: Relation::Unknown,
         })
         .until = until;
   });
   let account = ACCOUNT.get();
   let relation = relation(user).await;
   let muted = muted(guild, channel).await;
   if ACCOUNT.get() != account {
      return;
   }
   TYPING.with_borrow_mut(|typing| {
      // They may have sent their message meanwhile.
      if let Some(room) = typing.get_mut(&channel) {
         room.muted = muted;
         if let Some(typist) = room.typists.get_mut(&user) {
            typist.relation = relation;
         }
      }
   });
   redraw(Some(channel));

   let mut open = current_place().channel;
   loop {
      let left = until.saturating_sub(now());
      if left == 0 {
         break;
      }
      if Options::load().include_current_channel {
         sleep(u32::try_from(left).unwrap_or(u32::MAX)).await;
         continue;
      }
      // The dots go as their channel opens and come back as it closes.
      sleep(u32::try_from(left.min(PLACE_MS)).unwrap_or(u32::MAX)).await;
      let place = current_place().channel;
      if place != open {
         if place == Some(channel) || open == Some(channel) {
            redraw(Some(channel));
         }
         open = place;
      }
   }
   prune(channel, None);
}

struct TypingIndicator;

#[sunbird_sdk::plugin(
   platform: "windows",
   grants: [gateway],
   settings: Options,
   description: "Adds an indicator if someone is typing on a channel.",
   version: "1.0.1",
   author: "mantikafasi",
)]
impl Plugin for TypingIndicator {
   async fn init() -> Result<(), String> {
      let decorator = decorate(0, Decoration::ChannelEnd.name(), 0)?;
      DECORATOR.set(Some(decorator));

      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let typing_start = subscribe(0, Event::TypingStart.name(), all)?;
      let message_create = subscribe(0, Event::MessageCreate.name(), all)?;
      HOOKS.set(vec![typing_start, message_create]);
      Ok(())
   }

   fn render(_tag: u32, id: u64) -> Option<Rendered> {
      let options = Options::load();
      let shown =
         TYPING.with_borrow(|typing| typing.get(&id).is_some_and(|room| room.shows(id, &options)));
      if !shown {
         return None;
      }
      Some(Rendered {
         pieces: vec![Piece {
            text:  "...".to_owned(),
            color: None,
            icons: vec![Glyph {
               art:   GlyphArt::Frames(Frames {
                  svgs:     dots(),
                  frame_ms: FRAME_MS,
               }),
               color: Some(COLOR),
               uri:   None,
            }],
         }],
         tint:   None,
      })
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let event = payload.event();
      if event == Event::TypingStart.name() {
         let Some(channel_id) = payload.channel() else {
            return;
         };
         let json = payload.json();
         let Some(user_id) = unsigned(&json, "user_id") else {
            return;
         };
         // The account in front may have changed since the plugin started.
         if current_user() == Some(user_id) {
            return;
         }
         let guild = payload.guild().or_else(|| unsigned(&json, "guild_id"));
         follow(guild, channel_id, user_id).await;
         return;
      }
      if event == Event::MessageCreate.name()
         && let Some(message) = payload.message()
         && let Some(author) = message.author()
         && let Some(author_id) = author.id()
         && let Some(channel_id) = message.channel()
      {
         prune(channel_id, Some(author_id));
      }
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw(None);
   }

   async fn account_switched(_user: u64) {
      ACCOUNT.set(ACCOUNT.get().wrapping_add(1));
      TYPING.take();
      redraw(None);
   }
}
