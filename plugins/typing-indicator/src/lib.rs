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
   surfaces::call,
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
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   Surface,
};

const TYPING_MS: u64 = 10_000;
/// How often the open channel is looked at while its dots are to stay hidden.
const PLACE_MS: u64 = 500;
const COLOR: u32 = 0xffdbdee1;
const FRAMES: usize = 24;
const FRAME_MS: u32 = 60;
const BLOCKED: u64 = 2;
/// How many people's pictures show at once.
const AVATARS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Mode {
   #[choice(value = "both", label = "Avatars and animated dots")]
   Both,
   #[choice(value = "dots", label = "Animated dots")]
   Dots,
   #[choice(value = "avatars", label = "Avatars")]
   Avatars,
}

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
   #[setting(
      key = "indicatorMode",
      title = "Indicator Mode",
      description = "How should the indicator be displayed?",
      default = Mode::Both
   )]
   indicator_mode:          Mode,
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
struct Typist {
   until:    u64,
   relation: Relation,
   /// Since when, which orders the tooltip.
   since:    u64,
   name:     Option<String>,
   /// Where their picture is.
   avatar:   Option<String>,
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
   /// Who shows as typing in `channel`, the first to start first.
   fn shows(&self, channel: u64, options: &Options) -> Vec<&Typist> {
      if (self.muted && !options.include_muted_channels)
         || (!options.include_current_channel && current_place().channel == Some(channel))
      {
         return Vec::new();
      }
      let now = now();
      let mut typists = self
         .typists
         .iter()
         .filter(|(_, typist)| {
            typist.until > now
               && match typist.relation {
                  Relation::Unknown => false,
                  Relation::Neither => true,
                  Relation::Blocked => options.include_blocked_users,
                  Relation::Ignored => options.include_ignored_users,
               }
         })
         .collect::<Vec<_>>();
      typists.sort_by_key(|(user, typist)| (typist.since, **user));
      typists.into_iter().map(|(_, typist)| typist).collect()
   }
}

/// Discord's own words for who types, `None` while a name is not known.
fn tooltip(names: &[Option<&str>]) -> Option<String> {
   Some(match names {
      [a] => format!("{} is typing...", (*a)?),
      [a, b] => format!("{} and {} are typing...", (*a)?, (*b)?),
      [a, b, c] => format!("{}, {}, and {} are typing...", (*a)?, (*b)?, (*c)?),
      _ => "Several people are typing...".to_owned(),
   })
}

thread_local! {
   static TYPING: RefCell<HashMap<u64, Room>> = RefCell::new(HashMap::new());
   /// Counts account switches, so what was read for the last one is dropped.
   static ACCOUNT: Counter<u32> = const { Counter::new(0) };
   /// Whether the client draws pictures in channel rows.
   static PICTURES: Counter<bool> = const { Counter::new(false) };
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

fn words(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

/// What `user` is called in `guild`: their nickname there, else their own name.
async fn name_of(guild: Option<u64>, user: u64) -> Option<String> {
   if let Some(guild) = guild {
      let member = row(
         "SELECT CAST(v AS TEXT) FROM members WHERE k = ? LIMIT 1",
         format!("{guild:020}:{user:020}"),
      )
      .await;
      if let Some(nick) = member.and_then(|member| words(&member, "nick")) {
         return Some(nick);
      }
   }
   let known = row(
      "SELECT CAST(v AS TEXT) FROM users WHERE k = ? LIMIT 1",
      format!("{user:020}"),
   )
   .await?;
   words(&known, "global_name").or_else(|| words(&known, "username"))
}

/// The name in the member a typing event brings.
fn sent_name(member: &Value) -> Option<String> {
   words(member, "nick").or_else(|| {
      let user = member.get("user")?;
      words(&user, "global_name").or_else(|| words(&user, "username"))
   })
}

/// The address of a member's picture in `guild`, or of their own.
fn sent_picture(guild: Option<u64>, user: u64, member: &Value) -> Option<String> {
   if let (Some(guild), Some(hash)) = (guild, words(member, "avatar")) {
      return Some(format!(
         "https://cdn.discordapp.com/guilds/{guild}/users/{user}/avatars/{hash}.webp?size=32"
      ));
   }
   let hash = words(&member.get("user")?, "avatar")?;
   Some(format!(
      "https://cdn.discordapp.com/avatars/{user}/{hash}.webp?size=32"
   ))
}

/// Where `user`'s picture is: as `sent`, as cached, or Discord's default one.
async fn avatar_of(guild: Option<u64>, user: u64, sent: Option<String>) -> String {
   if let Some(sent) = sent {
      return sent;
   }
   let known = row(
      "SELECT CAST(v AS TEXT) FROM users WHERE k = ? LIMIT 1",
      format!("{user:020}"),
   )
   .await;
   match known.and_then(|known| words(&known, "avatar")) {
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{user}/{hash}.webp?size=32"),
      None => {
         let pick = (user >> 22) % 6;
         format!("https://cdn.discordapp.com/embed/avatars/{pick}.png")
      },
   }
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
async fn follow(
   guild: Option<u64>,
   channel: u64,
   user: u64,
   sent: Option<String>,
   picture: Option<String>,
) {
   let since = now();
   let until = since + TYPING_MS;
   TYPING.with_borrow_mut(|typing| {
      typing
         .entry(channel)
         .or_default()
         .typists
         .entry(user)
         .or_insert(Typist {
            until,
            relation: Relation::Unknown,
            since,
            name: None,
            avatar: None,
         })
         .until = until;
   });
   let account = ACCOUNT.get();
   let relation = relation(user).await;
   let muted = muted(guild, channel).await;
   let avatar = avatar_of(guild, user, picture).await;
   let name = match sent {
      Some(name) => Some(name),
      None => name_of(guild, user).await,
   };
   if ACCOUNT.get() != account {
      return;
   }
   TYPING.with_borrow_mut(|typing| {
      // They may have sent their message meanwhile.
      if let Some(room) = typing.get_mut(&channel) {
         room.muted = muted;
         if let Some(typist) = room.typists.get_mut(&user) {
            typist.relation = relation;
            typist.name = name;
            typist.avatar = Some(avatar);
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
   grants: [gateway, surfaces],
   settings: Options,
   description: "Adds an indicator if someone is typing on a channel.",
   version: "1.1.0",
   min_sunbird: "2026.12.24.0100",
   author: "mantikafasi",
)]
impl Plugin for TypingIndicator {
   async fn init() -> Result<(), String> {
      let decorator = decorate(0, Decoration::ChannelEnd.name(), 0)?;
      DECORATOR.set(Some(decorator));
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      PICTURES.set(parts.has(DecorationPart::Images));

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
      let (tooltip, avatars) = TYPING.with_borrow(|typing| {
         let typists = typing.get(&id)?.shows(id, &options);
         let avatars = typists
            .iter()
            .filter_map(|typist| typist.avatar.clone())
            .take(AVATARS)
            .collect::<Vec<_>>();
         let names = typists
            .iter()
            .map(|typist| typist.name.as_deref())
            .collect::<Vec<_>>();
         (!names.is_empty()).then(|| (tooltip(&names), avatars))
      })?;
      let pictured = PICTURES.get() && options.indicator_mode != Mode::Dots && !avatars.is_empty();
      let dotted = !pictured || options.indicator_mode != Mode::Avatars;
      let avatars = avatars.iter().map(String::as_str).collect::<Vec<_>>();
      if tooltip.is_some() || pictured {
         let plain = PieceDetail {
            tooltip: tooltip.as_deref(),
            ..PieceDetail::default()
         };
         let mut pieces = Vec::new();
         if pictured {
            pieces.push(PieceDetail {
               images: &avatars,
               ..plain
            });
         }
         if dotted {
            pieces.push(plain);
         }
         let detail = Detail {
            pieces: &pieces,
            ..Detail::default()
         };
         // Older hosts draw the dots without it.
         let _ = call(
            Surface::Decorations.name(),
            DecorationsOp::Detail.name(),
            &detail.json(),
         );
      }
      let mut pieces = Vec::new();
      if pictured {
         pieces.push(Piece {
            text:  String::new(),
            color: None,
            icons: Vec::new(),
         });
      }
      if dotted {
         pieces.push(Piece {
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
         });
      }
      Some(Rendered { pieces, tint: None })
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
         let name = json.get("member").and_then(|member| sent_name(&member));
         let picture = json
            .get("member")
            .and_then(|member| sent_picture(guild, user_id, &member));
         follow(guild, channel_id, user_id, name, picture).await;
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
