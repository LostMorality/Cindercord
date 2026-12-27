//! Port of Equicord's UnreadCountBadge by Joona.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/unreadBadgeCount

mod badge;

use std::{
   cell::{
      Cell as Flag,
      RefCell,
   },
   collections::HashMap,
};

use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Route,
      observe,
   },
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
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
      Glyph,
      GlyphArt,
      Piece,
      Rendered,
      current_place,
      decorate,
      window_focused,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   Surface,
};

/// Discord's `brand-500`.
const BRAND: u32 = 0xFF58_65F2;
const MESSAGE_ACK: &str = "MESSAGE_ACK";
const GUILD_SETTINGS: &str = "USER_GUILD_SETTINGS_UPDATE";
/// The account's own settings of a thread it joined.
const THREAD_CHANGED: &str = "THREAD_MEMBER_UPDATE";
const THREADS_LISTED: &str = "THREAD_LIST_SYNC";
/// Who joined and left a thread.
const THREAD_MEMBERS: &str = "THREAD_MEMBERS_UPDATE";
/// The request that marks many channels as read at once.
const ACK_BULK: &str = "/read-states/ack-bulk";
/// The request that marks one channel as read, with the message in between.
const ACK: (&str, &str) = ("/channels/", "/ack");
/// Discord writes what was read to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;
/// Messages kept per channel. Discord's badge says `9k+` from 9000 on.
const KEPT: usize = 9_000;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showOnMutedChannels",
      title = "Show On Muted Channels",
      description = "Show unread count on muted channels",
      default = false
   )]
   show_on_muted_channels:   bool,
   #[setting(
      key = "notificationCountLimit",
      title = "Notification Count Limit",
      description = "Show +99 instead of true amount",
      default = false
   )]
   notification_count_limit: bool,
}

/// The messages that came to a channel, oldest first, and the newest one read.
#[derive(Default)]
struct Room {
   messages: Vec<u64>,
   read:     u64,
}

impl Room {
   fn unread(&self) -> usize {
      self.messages.len() - self.messages.partition_point(|id| *id <= self.read)
   }

   /// Every signed-in account hears of a message, so it can come twice.
   fn add(&mut self, message: u64) {
      if let Err(at) = self.messages.binary_search(&message) {
         self.messages.insert(at, message);
         if self.messages.len() > KEPT {
            self.messages.remove(0);
         }
      }
   }
}

/// A muted channel: its server, and when the mute ends.
struct Mute {
   guild: u64,
   until: u64,
}

thread_local! {
   static ROOMS: RefCell<HashMap<u64, Room>> = RefCell::new(HashMap::new());
   static MUTES: RefCell<HashMap<u64, Mute>> = RefCell::new(HashMap::new());
   /// When the mute of each muted thread the account joined ends.
   static THREADS: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
   /// Whether the host draws number badges of its own.
   static NATIVE: Flag<bool> = const { Flag::new(false) };
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static ACKS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
}

fn redraw(channel: Option<u64>) {
   DECORATOR.with_borrow(|decorator| {
      if let Some(decorator) = decorator {
         decorator.invalidate(channel);
      }
   });
}

/// Changes what is known of `channel`, and draws its badge again when its
/// number changed.
fn change(channel: u64, act: impl FnOnce(&mut Room)) {
   let changed = ROOMS.with_borrow_mut(|rooms| {
      let room = rooms.entry(channel).or_default();
      let before = room.unread();
      act(room);
      before != room.unread()
   });
   if changed {
      redraw(Some(channel));
   }
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn on(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|found| found.boolean()) == Some(true)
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

/// When the mute `set` tells of ends, none where it is not muted.
fn mute_end(set: &Value) -> Option<u64> {
   on(set, "muted").then(|| {
      set.get("mute_config")
         .and_then(|config| config.get("end_time")?.text())
         .and_then(|end| time(&end))
         .unwrap_or(u64::MAX)
   })
}

fn items(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|list| list.items()).unwrap_or_default()
}

/// Takes in whether the account's `member` object of a thread mutes it.
fn learn_thread(thread: Option<u64>, member: &Value) {
   let Some(thread) = thread else {
      return;
   };
   // Every signed-in account hears of its own.
   if unsigned(member, "user_id").is_some_and(|user| current_user().is_some_and(|me| me != user)) {
      return;
   }
   THREADS.with_borrow_mut(|threads| {
      match mute_end(member) {
         Some(until) => threads.insert(thread, until),
         None => threads.remove(&thread),
      }
   });
}

/// Threads that each came with the account's `member` object in them.
fn learn_threads(threads: &[Value]) {
   for thread in threads {
      if let Some(member) = thread.get("member") {
         learn_thread(unsigned(thread, "id"), &member);
      }
   }
}

/// Takes in which channels a server's notification settings mute.
fn learn_mutes(settings: &Value) {
   let guild = unsigned(settings, "guild_id").unwrap_or(0);
   let overrides = items(settings, "channel_overrides");
   MUTES.with_borrow_mut(|mutes| {
      mutes.retain(|_, mute| mute.guild != guild);
      for set in &overrides {
         if let (Some(until), Some(channel)) = (mute_end(set), unsigned(set, "channel_id")) {
            mutes.insert(channel, Mute { guild, until });
         }
      }
   });
}

fn muted(channel: u64) -> bool {
   MUTES.with_borrow(|mutes| mutes.get(&channel).is_some_and(|mute| mute.until > now()))
      || THREADS.with_borrow(|threads| threads.get(&channel).is_some_and(|until| *until > now()))
}

async fn rows(query: String, args: Vec<String>) -> Vec<Vec<Cell>> {
   match sql(query, args).await {
      Ok(found) => found.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading the cache: {err}"));
         Vec::new()
      },
   }
}

async fn load_mutes() {
   let found = rows(
      "SELECT CAST(v AS TEXT) FROM user_guild_settings".to_owned(),
      Vec::new(),
   )
   .await;
   for row in &found {
      if let Some(Cell::Text(text)) = row.first()
         && let Some(settings) = Value::parse(text)
      {
         learn_mutes(&settings);
      }
   }
   redraw(None);
}

/// Reads up to where the account has read the channels that have a badge.
async fn read_acks() {
   let keys = ROOMS.with_borrow(|rooms| {
      rooms
         .iter()
         .filter(|(_, room)| room.unread() > 0)
         .map(|(channel, _)| format!("{channel:020}"))
         .collect::<Vec<_>>()
   });
   for keys in keys.chunks(500) {
      let slots = vec!["?"; keys.len()].join(",");
      let query = format!("SELECT CAST(v AS TEXT), k FROM read_states WHERE k IN ({slots})");
      for row in rows(query, keys.to_vec()).await {
         if let [Cell::Text(state), Cell::Text(key)] = row.as_slice()
            && let Ok(channel) = key.parse()
            && let Some(read) =
               Value::parse(state).and_then(|state| unsigned(&state, "ack_message_id"))
         {
            change(channel, |room| room.read = room.read.max(read));
         }
      }
   }
}

fn message_came(payload: &Payload) {
   // Badges are for the channels of servers.
   let (Some(channel), Some(message), Some(_)) = (payload.channel(), payload.id(), payload.guild())
   else {
      return;
   };
   let mine = payload.author().is_some() && payload.author() == current_user();
   let seen = current_place().channel == Some(channel) && window_focused() != Some(false);
   change(channel, |room| {
      room.add(message);
      if mine || seen {
         room.read = room.read.max(message);
      }
   });
}

/// The channel and message of an [`ACK`] request.
fn acked(path: &str) -> Option<(u64, u64)> {
   let ids = path.strip_prefix(ACK.0)?.strip_suffix(ACK.1)?;
   let (channel, message) = ids.split_once("/messages/")?;
   Some((channel.parse().ok()?, message.parse().ok()?))
}

fn read(json: &Value) {
   if let (Some(channel), Some(message)) =
      (unsigned(json, "channel_id"), unsigned(json, "message_id"))
   {
      let by_hand = on(json, "manual");
      change(channel, |room| {
         room.read = if by_hand {
            message
         } else {
            room.read.max(message)
         };
      });
   }
}

struct UnreadCountBadge;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_read, surfaces],
   description: "Shows unread message count badges on channels in the channel list",
   version: "1.0.1",
   author: "Joona",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for UnreadCountBadge {
   async fn init() -> Result<(), String> {
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      NATIVE.set(parts.has(DecorationPart::Badge));
      DECORATOR.set(Some(decorate(0, Decoration::ChannelEnd.name(), 0)?));
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      for event in [
         Event::Ready.name(),
         Event::MessageCreate.name(),
         MESSAGE_ACK,
         GUILD_SETTINGS,
         THREAD_CHANGED,
         THREADS_LISTED,
         THREAD_MEMBERS,
      ] {
         match subscribe(0, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      HOOKS.set(hooks);
      let requests = [(ACK_BULK, None), (ACK.0, Some(ACK.1.to_owned()))];
      ACKS.set(
         requests
            .map(|(prefix, suffix)| {
               observe(0, &Route {
                  method:   Some(Method::Post),
                  endpoint: Endpoint::Path(Pattern {
                     prefix: prefix.to_owned(),
                     suffix,
                  }),
               })
            })
            .into(),
      );
      load_mutes().await;
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      sleep(CACHE_LAG_MS).await;
      read_acks().await;
   }

   async fn discord_response(_tag: u32, request: Request, status: u16, _body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      if request.path.starts_with(ACK_BULK) {
         defer(0, 0);
      } else if let Some((channel, message)) = acked(&request.path) {
         change(channel, |room| room.read = room.read.max(message));
      }
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let event = payload.event();
      if event == Event::MessageCreate.name() {
         message_came(payload);
      } else if event == MESSAGE_ACK {
         read(&payload.json());
      } else if event == GUILD_SETTINGS {
         learn_mutes(&payload.json());
         redraw(None);
      } else if event == THREAD_CHANGED {
         let member = payload.json();
         let thread = unsigned(&member, "id");
         learn_thread(thread, &member);
         redraw(thread);
      } else if event == THREADS_LISTED {
         let list = payload.json();
         learn_threads(&items(&list, "threads"));
         for member in items(&list, "members") {
            learn_thread(unsigned(&member, "id"), &member);
         }
         redraw(None);
      } else if event == THREAD_MEMBERS {
         let update = payload.json();
         let left = items(&update, "removed_member_ids")
            .iter()
            .any(|id| id.unsigned().is_some() && id.unsigned() == current_user());
         if let Some(thread) = unsigned(&update, "id").filter(|_| left) {
            THREADS.with_borrow_mut(|threads| threads.remove(&thread));
            redraw(Some(thread));
         }
      } else {
         let ready = payload.json();
         let user = ready.get("user").and_then(|user| unsigned(&user, "id"));
         if user.is_some() && user == current_user() {
            ROOMS.take();
            THREADS.take();
            for guild in items(&ready, "guilds") {
               learn_threads(&items(&guild, "threads"));
            }
            redraw(None);
         }
      }
   }

   async fn account_switched(_user: u64) {
      ROOMS.take();
      MUTES.take();
      THREADS.take();
      load_mutes().await;
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw(None);
   }

   fn render(_tag: u32, id: u64) -> Option<Rendered> {
      let unread = ROOMS
         .with_borrow(|rooms| rooms.get(&id).map(Room::unread))
         .filter(|unread| *unread > 0)?;
      let options = Options::load();
      if !options.show_on_muted_channels && muted(id) {
         return None;
      }
      let badge = Detail {
         badge: true,
         ..Detail::default()
      };
      let native = NATIVE.get()
         && call(
            Surface::Decorations.name(),
            DecorationsOp::Detail.name(),
            &badge.json(),
         )
         .is_ok();
      let (text, icon) = match unread {
         ..100 => (unread.to_string(), true),
         _ if options.notification_count_limit => ("+99".to_owned(), true),
         // The host keeps every icon it is given, so not each count gets one.
         100..1000 => (unread.to_string(), false),
         _ => (format!("{}k+", (unread / 1000).min(9)), false),
      };
      let icons = (icon && !native)
         .then(|| {
            Glyph {
               art:   GlyphArt::Svg(badge::svg(&text)),
               color: Some(BRAND),
               uri:   None,
            }
         })
         .into_iter()
         .collect();
      Some(Rendered {
         pieces: vec![Piece {
            text,
            color: Some(BRAND),
            icons,
         }],
         tint:   None,
      })
   }
}
