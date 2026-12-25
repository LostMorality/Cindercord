use std::{
   cell::RefCell,
   collections::BTreeMap,
};

use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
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
   tweaks::{
      Held,
      take,
   },
   ui::{
      Decorator,
      Piece,
      Rendered,
      decorate,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   Event,
   Tweak,
};

/// Messages remembered at once, the oldest dropped first.
const CACHE: usize = 4000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Line,
   Message,
   Vote,
   History,
   Lookup,
}

struct Answer {
   id:    u64,
   label: String,
   count: u64,
}

struct Poll {
   answers:   Vec<Answer>,
   /// Milliseconds since the epoch when voting closes.
   expiry:    Option<u64>,
   finalized: bool,
   voted:     bool,
}

#[derive(Default)]
struct State {
   /// The client's own vote counts, held while enabled. The drawn line is
   /// only the fallback for builds without them.
   _held:     Option<Held>,
   decorator: Option<Decorator>,
   _hooks:    Vec<Subscription>,
   _history:  Vec<Interceptor>,
   /// None marks a message known to carry no poll.
   polls:     BTreeMap<u64, Option<Poll>>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let yoe = year - era * 400;
   let mp = (month + 9) % 12;
   let doy = (153 * mp + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

/// Milliseconds since the epoch of an ISO 8601 time like
/// `2026-12-11T10:00:00.000000+00:00`.
fn parse_iso(text: &str) -> Option<u64> {
   let num = |range: std::ops::Range<usize>| -> Option<i64> {
      let part = text.get(range)?;
      part.bytes().all(|byte| byte.is_ascii_digit()).then(|| part.parse().ok())?
   };
   let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
   let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
   let mut rest = &text[19..];
   if let Some(fraction) = rest.strip_prefix('.') {
      let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
      rest = &fraction[digits..];
   }
   let offset = match rest.as_bytes().first() {
      None | Some(b'Z' | b'z') => 0,
      Some(sign @ (b'+' | b'-')) => {
         let hours: i64 = rest.get(1..3)?.parse().ok()?;
         let minutes: i64 = rest.get(4..6).or_else(|| rest.get(3..5))?.parse().ok()?;
         let total = (hours * 60 + minutes) * 60;
         if *sign == b'-' { -total } else { total }
      },
      _ => return None,
   };
   let seconds =
      days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
   u64::try_from(seconds).ok()?.checked_mul(1000)
}

/// The poll a message's JSON carries, or None for a message without one.
fn read_poll(message: &Value) -> Option<Poll> {
   let poll = message.get("poll")?;
   if poll.kind() == sunbird::plugin::json::Kind::Null {
      return None;
   }
   let results = poll.get("results");
   let counts: Vec<(u64, u64, bool)> = results
      .as_ref()
      .and_then(|results| results.get("answer_counts"))
      .map(|counts| {
         counts
            .items()
            .iter()
            .filter_map(|entry| {
               Some((
                  entry.get("id")?.unsigned()?,
                  entry.get("count").and_then(|count| count.unsigned()).unwrap_or(0),
                  entry.get("me_voted").and_then(|me| me.boolean()).unwrap_or(false),
               ))
            })
            .collect()
      })
      .unwrap_or_default();
   let answers = poll
      .get("answers")?
      .items()
      .iter()
      .filter_map(|answer| {
         let id = answer.get("answer_id")?.unsigned()?;
         let media = answer.get("poll_media");
         let text = media
            .as_ref()
            .and_then(|media| media.get("text"))
            .and_then(|text| text.text())
            .filter(|text| !text.trim().is_empty());
         let emoji = media
            .as_ref()
            .and_then(|media| media.get("emoji"))
            .and_then(|emoji| emoji.get("name"))
            .and_then(|name| name.text());
         let label = match (emoji, text) {
            (Some(emoji), Some(text)) => format!("{emoji} {}", text.trim()),
            (None, Some(text)) => text.trim().to_owned(),
            (Some(emoji), None) => emoji,
            (None, None) => format!("Answer {id}"),
         };
         let count = counts
            .iter()
            .find(|entry| entry.0 == id)
            .map_or(0, |entry| entry.1);
         Some(Answer { id, label, count })
      })
      .collect::<Vec<_>>();
   Some(Poll {
      answers,
      expiry: poll
         .get("expiry")
         .and_then(|expiry| expiry.text())
         .and_then(|expiry| parse_iso(&expiry)),
      finalized: results
         .as_ref()
         .and_then(|results| results.get("is_finalized"))
         .and_then(|done| done.boolean())
         .unwrap_or(false),
      voted: counts.iter().any(|entry| entry.2),
   })
}

/// Remembers what message `json` carries and redraws it.
fn remember(json: &Value) {
   let Some(id) = json.get("id").and_then(|id| id.unsigned()) else {
      return;
   };
   let poll = read_poll(json);
   STATE.with_borrow_mut(|state| {
      state.polls.insert(id, poll);
      while state.polls.len() > CACHE {
         state.polls.pop_first();
      }
      if let Some(decorator) = &state.decorator {
         decorator.invalidate(Some(id));
      }
   });
}

/// Counts a vote added or taken back.
fn vote(payload: &Payload, added: bool) {
   let json = payload.json();
   let field = |key: &str| json.get(key).and_then(|value| value.unsigned());
   let (Some(message), Some(answer)) = (field("message_id"), field("answer_id")) else {
      return;
   };
   let mine = field("user_id").is_some_and(|user| Some(user) == current_user());
   STATE.with_borrow_mut(|state| {
      let Some(Some(poll)) = state.polls.get_mut(&message) else {
         return;
      };
      if let Some(entry) = poll.answers.iter_mut().find(|entry| entry.id == answer) {
         entry.count = if added { entry.count + 1 } else { entry.count.saturating_sub(1) };
      }
      if mine {
         poll.voted = added;
      }
      if let Some(decorator) = &state.decorator {
         decorator.invalidate(Some(message));
      }
   });
}

fn line(poll: &Poll) -> Option<String> {
   if poll.finalized || poll.voted || poll.answers.is_empty() {
      return None;
   }
   if poll.expiry.is_some_and(|expiry| expiry <= now()) {
      return None;
   }
   let total: u64 = poll.answers.iter().map(|answer| answer.count).sum();
   let parts = poll
      .answers
      .iter()
      .map(|answer| {
         let percent = if total == 0 { 0 } else { (answer.count * 100 + total / 2) / total };
         format!("{} {} ({percent}%)", answer.label, answer.count)
      })
      .collect::<Vec<_>>();
   let votes = if total == 1 { "vote" } else { "votes" };
   Some(format!("{total} {votes} · {}", parts.join(" · ")))
}

struct BetterPollDetails;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_read],
   description: "Shows poll percentages and vote counts before voting or expiration without disabling the ability to vote",
   version: "1.0.2",
   author: "lethied",
   tags: Hook,
)]
impl Plugin for BetterPollDetails {
   async fn init() -> Result<(), String> {
      match take(Tweak::ShowPollVoteCounts.name()) {
         Ok(held) => {
            STATE.with_borrow_mut(|state| state._held = Some(held));
            return Ok(());
         },
         Err(err) => write(Level::Info, &format!("drawing the counts itself: {}", err.name())),
      }
      let decorator = decorate(Hook::Line.into(), Decoration::MessageContent.name(), 0)?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = [Event::MessageCreate.name(), Event::MessageUpdate.name()]
         .into_iter()
         .filter_map(|event| subscribe(Hook::Message.into(), event, all).ok())
         .collect::<Vec<_>>();
      // Builds without the vote events still show the counts a message arrives with.
      hooks.extend(
         ["MESSAGE_POLL_VOTE_ADD", "MESSAGE_POLL_VOTE_REMOVE"]
            .into_iter()
            .filter_map(|event| subscribe(Hook::Vote.into(), event, all).ok()),
      );
      let history = [Api::Messages, Api::Message]
         .into_iter()
         .map(|api| {
            observe(Hook::History.into(), &Route {
               method:   Some(Method::Get),
               endpoint: Endpoint::Named(api.name().to_owned()),
            })
         })
         .collect();
      STATE.with_borrow_mut(|state| {
         state.decorator = Some(decorator);
         state._hooks = hooks;
         state._history = history;
      });
      Ok(())
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::Message => {
            if let Some(message) = payload.message() {
               let json = message.json();
               // Edits that leave the poll out keep what was known.
               if payload.event() == Event::MessageUpdate.name() && json.get("poll").is_none() {
                  return;
               }
               remember(&json);
            }
         },
         Hook::Vote => {
            let added = payload.event() == "MESSAGE_POLL_VOTE_ADD";
            vote(payload, added);
         },
         _ => {},
      }
   }

   async fn discord_response(_tag: Hook, _request: Request, status: u16, body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      for message in body.messages() {
         remember(&message.json());
      }
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let text = STATE.with_borrow(|state| match state.polls.get(&id) {
         Some(Some(poll)) => Ok(line(poll)),
         Some(None) => Ok(None),
         None => Err(()),
      });
      let text = match text {
         Ok(text) => text?,
         Err(()) => {
            defer(Hook::Lookup.into(), id);
            return None;
         },
      };
      Some(Rendered {
         pieces: vec![Piece {
            text,
            color: None,
            icons: Vec::new(),
         }],
         tint:   None,
      })
   }

   async fn deferred(_tag: Hook, id: u64) {
      if STATE.with_borrow(|state| state.polls.contains_key(&id)) {
         return;
      }
      let found = sql(
         "SELECT CAST(v AS TEXT) FROM messages WHERE k LIKE ? LIMIT 1".to_owned(),
         vec![format!("%:{id:020}")],
      )
      .await
      .ok()
      .and_then(|rows| rows.rows.into_iter().next())
      .and_then(|row| row.into_iter().next())
      .and_then(|cell| match cell {
         Cell::Text(text) => Some(text),
         Cell::Blob(bytes) => String::from_utf8(bytes).ok(),
         _ => None,
      })
      .and_then(|text| Value::parse(&text));
      match found {
         Some(json) if json.get("id").is_some() => remember(&json),
         _ => {
            STATE.with_borrow_mut(|state| {
               state.polls.entry(id).or_insert(None);
               while state.polls.len() > CACHE {
                  state.polls.pop_first();
               }
            });
         },
      }
   }
}
