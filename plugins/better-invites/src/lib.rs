//! Port of Vencord's BetterInvites by i am me and thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/betterInvites

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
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
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::{
      Body,
      Message,
   },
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
      drawn_message,
      sql,
   },
   surfaces::call,
   ui::{
      Decorator,
      Glyph,
      GlyphArt,
      Mounted,
      Piece,
      Rendered,
      add_message_click,
      decorate,
      open_url,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   ProfileOp,
   Surface,
};

/// Invites remembered, and links looked at in one message.
const MOST: usize = 500;
const MOST_LINKS: usize = 10;
/// Discord hears of the server a moment after it let the account look, and it
/// is asked for this often and as many times.
const LAG_MS: u32 = 250;
const LAGS: u32 = 20;
const LINKS: [&str; 3] = [
   "discord.gg/",
   "discord.com/invite/",
   "discordapp.com/invite/",
];
const SUBTLE: &str = "text-subtle";
const MUTED: &str = "text-muted";
const INFO: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" clip-rule="evenodd" d="M23 12a11 11 0 1 1-22 0 11 11 0 0 1 22 0Zm-9.5-4.75a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 0 1 2.5 0Zm-.77 3.96a1 1 0 1 0-1.96-.42l-1.04 4.86a2.77 2.77 0 0 0 4.31 2.83l.24-.17a1 1 0 1 0-1.16-1.62l-.24.17a.77.77 0 0 1-1.2-.79l1.05-4.86Z"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Invites,
   Ready,
   Server,
   Line,
   Click,
   Look,
}

struct Inviter {
   id:     u64,
   name:   String,
   avatar: Option<String>,
}

struct Invite {
   guild:        u64,
   /// The channel it leads to.
   channel:      Option<u64>,
   guild_name:   String,
   discoverable: bool,
   inviter:      Option<Inviter>,
   expires:      Option<i64>,
}

#[derive(Default)]
struct State {
   invites:  HashMap<String, Invite>,
   order:    VecDeque<String>,
   /// The messages with a link to an invite.
   linked:   HashMap<String, HashSet<u64>>,
   /// The gateway session of each account, which Discord asks for to let one
   /// look at a server. Never kept or written down.
   sessions: HashMap<u64, String>,
   /// Servers let in to look at that Discord has not told of yet.
   awaited:  HashSet<u64>,
}

struct Held {
   line:     Decorator,
   _click:   Mounted,
   _invites: Interceptor,
   _ready:   Subscription,
   _server:  Subscription,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// The codes of the invites `text` links, each once.
fn codes(text: &str) -> Vec<String> {
   let mut found = Vec::<(usize, &str)>::new();
   for link in LINKS {
      for (at, _) in text.match_indices(link) {
         let whole = text[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric() && !matches!(before, '-' | '_'));
         let rest = &text[at + link.len()..];
         let end = rest
            .find(|letter: char| !letter.is_ascii_alphanumeric() && letter != '-')
            .unwrap_or(rest.len());
         // An event's link has a card of its own.
         if whole && end > 0 && !rest[end..].starts_with("?event=") {
            found.push((at, &rest[..end]));
         }
      }
   }
   found.sort_unstable();
   let mut codes = Vec::<String>::new();
   for (_, code) in found {
      if !codes.iter().any(|known| known == code) {
         codes.push(code.to_owned());
      }
   }
   codes.truncate(MOST_LINKS);
   codes
}

/// The seconds since 1970 of an ISO 8601 time in UTC.
fn seconds(time: &str) -> Option<i64> {
   let part = |from: usize, to: usize| time.get(from..to)?.parse::<i64>().ok();
   let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
   let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let of_era = year.rem_euclid(400);
   let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
   let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
   Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// How far `time` is from `now`, both in seconds, as Discord's own relative
/// timestamps read.
fn relative(time: i64, now: i64) -> String {
   let gap = time.abs_diff(now);
   let rounded = |unit: u64| (gap + unit / 2) / unit;
   let (minutes, hours, days) = (rounded(60), rounded(3600), rounded(86_400));
   let words = if gap < 45 {
      "a few seconds".to_owned()
   } else if gap < 90 {
      "a minute".to_owned()
   } else if minutes < 45 {
      format!("{minutes} minutes")
   } else if minutes < 90 {
      "an hour".to_owned()
   } else if hours < 22 {
      format!("{hours} hours")
   } else if hours < 36 {
      "a day".to_owned()
   } else if days < 26 {
      format!("{days} days")
   } else if days < 46 {
      "a month".to_owned()
   } else if days < 320 {
      format!("{} months", (days * 10 + 152) / 304)
   } else if days < 548 {
      "a year".to_owned()
   } else {
      format!("{} years", (days + 182) / 365)
   };
   if time >= now {
      format!("in {words}")
   } else {
      format!("{words} ago")
   }
}

fn words(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn number(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

/// What `answer` says of an invite, `None` for one to no server.
fn invite_of(answer: &Value) -> Option<Invite> {
   let guild = answer.get("guild")?;
   let inviter = answer.get("inviter").and_then(|inviter| {
      Some(Inviter {
         id:     number(&inviter, "id")?,
         name:   words(&inviter, "global_name").or_else(|| words(&inviter, "username"))?,
         avatar: words(&inviter, "avatar"),
      })
   });
   Some(Invite {
      guild: number(&guild, "id")?,
      channel: answer
         .get("channel")
         .and_then(|channel| number(&channel, "id")),
      guild_name: words(&guild, "name")?,
      discoverable: guild.get("features").is_some_and(|features| {
         features
            .items()
            .iter()
            .any(|feature| feature.text().is_some_and(|name| name == "DISCOVERABLE"))
      }),
      inviter,
      expires: words(answer, "expires_at").and_then(|time| seconds(&time)),
   })
}

/// `text` with nothing in it read as markdown.
fn plain(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for letter in text.chars() {
      match letter {
         '\n' | '\r' => out.push(' '),
         letter if letter.is_ascii_punctuation() && !matches!(letter, '\'' | '"') => {
            out.extend(['\\', letter]);
         },
         letter => out.push(letter),
      }
   }
   out
}

/// One piece of a line, with what goes with it.
#[derive(Default)]
struct Part {
   text:    String,
   icon:    bool,
   picture: Option<String>,
   color:   &'static str,
   tooltip: Option<String>,
   press:   Option<String>,
}

/// The line of one invite, nothing where the original adds nothing either.
fn line(invite: &Invite, me: Option<u64>, now: i64) -> Vec<Part> {
   let mut parts = Vec::new();
   if invite.inviter.is_none() && invite.expires.is_none() && !invite.discoverable {
      return parts;
   }
   if let Some(inviter) = &invite.inviter {
      let id = inviter.id;
      parts.push(Part {
         picture: Some(inviter.avatar.as_ref().map_or_else(
            || "https://cdn.discordapp.com/embed/avatars/0.png".to_owned(),
            |avatar| format!("https://cdn.discordapp.com/avatars/{id}/{avatar}.webp?size=80"),
         )),
         color: SUBTLE,
         press: Some(format!("user {id}")),
         ..Part::default()
      });
      parts.push(Part {
         text: if me == Some(id) {
            "You sent an invite to join ".to_owned()
         } else {
            format!("{} invited you to ", plain(&inviter.name))
         },
         color: SUBTLE,
         ..Part::default()
      });
   }
   parts.push(Part {
      text: plain(&invite.guild_name),
      color: SUBTLE,
      press: invite
         .discoverable
         .then(|| format!("server {}", invite.guild)),
      ..Part::default()
   });
   if let Some(expires) = invite.expires {
      parts.push(Part {
         text: " ".to_owned(),
         color: SUBTLE,
         ..Part::default()
      });
      parts.push(Part {
         icon: true,
         color: MUTED,
         tooltip: Some(format!(
            "This invite will expire {}",
            relative(expires, now)
         )),
         ..Part::default()
      });
   }
   if let Some(last) = parts.last_mut() {
      last.text.push('\n');
   }
   parts
}

fn drawing(parts: Vec<Part>) -> Option<Rendered> {
   let pictures = parts
      .iter()
      .map(|part| part.picture.as_deref().into_iter().collect::<Vec<_>>())
      .collect::<Vec<_>>();
   let details = parts
      .iter()
      .zip(&pictures)
      .map(|(part, images)| {
         PieceDetail {
            tooltip: part.tooltip.as_deref(),
            color: Some(part.color),
            press: part.press.as_deref(),
            images,
            ..PieceDetail::default()
         }
      })
      .collect::<Vec<_>>();
   let detail = Detail {
      pieces: &details,
      ..Detail::default()
   };
   call(
      Surface::Decorations.name(),
      DecorationsOp::Detail.name(),
      &detail.json(),
   )
   .ok()?;
   let pieces = parts
      .into_iter()
      .map(|part| {
         Piece {
            text:  part.text,
            color: None,
            icons: part
               .icon
               .then(|| {
                  Glyph {
                     art:   GlyphArt::Svg(INFO.to_owned()),
                     color: None,
                     uri:   None,
                  }
               })
               .into_iter()
               .collect(),
         }
      })
      .collect();
   Some(Rendered { pieces, tint: None })
}

fn seconds_now() -> i64 {
   i64::try_from(now() / 1000).unwrap_or(i64::MAX)
}

/// The name of the piece `message_clicked` is asked about.
fn pressed() -> Option<String> {
   let pressed = call(
      Surface::Decorations.name(),
      DecorationsOp::Pressed.name(),
      "null",
   )
   .ok()?;
   Some(pressed.strip_prefix('"')?.strip_suffix('"')?.to_owned())
}

async fn is_member(guild: u64) -> bool {
   sql("SELECT 1 FROM guilds WHERE k = ? LIMIT 1".to_owned(), vec![
      format!("{guild:020}"),
   ])
   .await
   .is_ok_and(|found| !found.rows.is_empty())
}

/// Asks to look at server `guild` without joining it, and waits until Discord
/// knows it.
async fn lurk(guild: u64) -> bool {
   let Some(session) = STATE.with_borrow(|state| state.sessions.get(&current_user()?).cloned())
   else {
      return false;
   };
   STATE.with_borrow_mut(|state| state.awaited.insert(guild));
   let answer = send(Write {
      method: WriteMethod::Put,
      path:   format!("/guilds/{guild}/members/@me?lurker=true&session_id={session}"),
      body:   Some("{}".to_owned()),
   })
   .await;
   let let_in = answer.is_ok_and(|answer| (200..300).contains(&answer.status));
   if let_in {
      for _ in 0..LAGS {
         if !STATE.with_borrow(|state| state.awaited.contains(&guild)) {
            break;
         }
         sleep(LAG_MS).await;
      }
   }
   STATE.with_borrow_mut(|state| state.awaited.remove(&guild));
   let_in
}

/// Opens server `guild`, to look at without joining where the account isn't in
/// it. Discord's links name a channel, so it opens at the one of the invite.
async fn look(guild: u64) {
   let Some(channel) = STATE.with_borrow(|state| {
      state
         .invites
         .values()
         .filter(|invite| invite.guild == guild)
         .find_map(|invite| invite.channel)
   }) else {
      return;
   };
   if !is_member(guild).await && !lurk(guild).await {
      write(Level::Warn, "Guild is not lurkable");
      return;
   }
   if let Err(err) = open_url(&format!("discord://-/channels/{guild}/{channel}")) {
      write(Level::Warn, &format!("opening a server: {}", err.name()));
   }
}

struct BetterInvites;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_read, discord_write, surfaces],
   description: "See invites expiration date, view inviter profile and preview servers before joining by clicking the name",
   version: "1.0.0",
   author: "i am me, thororen",
   min_sunbird: "2026.12.26.0600",
   tags: Hook,
)]
impl Plugin for BetterInvites {
   async fn init() -> Result<(), String> {
      let invites = observe(Hook::Invites.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/invites/".to_owned(),
            suffix: None,
         }),
      });
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let ready = subscribe(Hook::Ready.into(), Event::Ready.name(), all)
         .map_err(|err| format!("READY: {err:?}"))?;
      let server = subscribe(Hook::Server.into(), Event::GuildCreate.name(), all)
         .map_err(|err| format!("GUILD_CREATE: {err:?}"))?;
      let line = decorate(
         Hook::Line.into(),
         Decoration::MessageContentMarkup.name(),
         0,
      )
      .map_err(|err| format!("no line by invites: {}", err.name()))?;
      let click = add_message_click(Hook::Click.into())
         .map_err(|err| format!("no presses by invites: {}", err.name()))?;
      HELD.set(Some(Held {
         line,
         _click: click,
         _invites: invites,
         _ready: ready,
         _server: server,
      }));
      Ok(())
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Server {
         if STATE.with_borrow(|state| !state.awaited.is_empty())
            && let Some(guild) = number(&payload.json(), "id")
         {
            STATE.with_borrow_mut(|state| state.awaited.remove(&guild));
         }
         return;
      }
      let ready = payload.json();
      let me = ready.get("user").and_then(|user| number(&user, "id"));
      if let (Some(me), Some(session)) = (me, words(&ready, "session_id")) {
         STATE.with_borrow_mut(|state| state.sessions.insert(me, session));
      }
   }

   async fn discord_response(_tag: Hook, _request: Request, status: u16, body: &Body) {
      if status != 200 {
         return;
      }
      let Some(answer) = body.json() else {
         return;
      };
      let (Some(code), Some(invite)) = (words(&answer, "code"), invite_of(&answer)) else {
         return;
      };
      let messages = STATE.with_borrow_mut(|state| {
         let messages = state.linked.get(&code).cloned().unwrap_or_default();
         if state.invites.insert(code.clone(), invite).is_none() {
            state.order.push_back(code);
            if state.order.len() > MOST
               && let Some(oldest) = state.order.pop_front()
            {
               state.invites.remove(&oldest);
            }
         }
         messages
      });
      HELD.with_borrow(|held| {
         if let Some(held) = held {
            for message in messages {
               held.line.invalidate(Some(message));
            }
         }
      });
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let codes = codes(&drawn_message(id)?.content()?);
      if codes.is_empty() {
         return None;
      }
      let (me, now) = (current_user(), seconds_now());
      let parts = STATE.with_borrow_mut(|state| {
         if state.linked.len() > MOST {
            state.linked.clear();
         }
         let mut parts = Vec::new();
         for code in codes {
            if let Some(invite) = state.invites.get(&code) {
               parts.extend(line(invite, me, now));
            }
            state.linked.entry(code).or_default().insert(id);
         }
         parts
      });
      if parts.is_empty() {
         return None;
      }
      drawing(parts)
   }

   fn message_clicked(_tag: Hook, _message: &Message) -> bool {
      let Some(pressed) = pressed() else {
         return false;
      };
      let Some((what, id)) = pressed
         .split_once(' ')
         .and_then(|(what, id)| Some((what, id.parse::<u64>().ok()?)))
      else {
         return false;
      };
      match what {
         "user" => {
            if let Err(err) = call(
               Surface::Profile.name(),
               ProfileOp::Open.name(),
               &format!(r#"{{"user":"{id}"}}"#),
            ) {
               write(Level::Warn, &format!("opening a profile: {}", err.name()));
            }
         },
         "server" => defer(Hook::Look.into(), id),
         _ => return false,
      }
      true
   }

   async fn deferred(_tag: Hook, guild: u64) {
      look(guild).await;
   }
}
