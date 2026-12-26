use std::{
   cell::RefCell,
   collections::{
      HashMap,
      VecDeque,
   },
};

use sunbird::plugin::{
   entities::Message,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      running_on,
   },
   log::{
      Level,
      write,
   },
   settings::{
      Kind,
      Spec,
      Value as Setting,
      define,
      get,
      set,
   },
   storage,
   surfaces::call,
   types::Platform,
   ui::{
      ClickSpot,
      Decorator,
      Glyph,
      GlyphArt,
      Mounted,
      Piece,
      Rendered,
      add_message_click,
      clicked_on,
      decorate,
      toast,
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

const LATENCY: &str = "latency";
/// Where older versions kept the threshold.
const OLD_THRESHOLD: &str = "threshold";
const DEFAULT_LATENCY: f64 = 2.0;
const MOVED: &str = "moved-threshold";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "latency",
      title = "Latency",
      description = "Threshold in seconds for latency indicator",
      default = DEFAULT_LATENCY
   )]
   latency:               f64,
   #[setting(
      key = "detectDiscordKotlin",
      title = "Detect Discord Kotlin",
      description = "Detect old Discord Android clients",
      default = true
   )]
   detect_discord_kotlin: bool,
   #[setting(
      key = "showMillis",
      title = "Show Millis",
      description = "Show milliseconds",
      default = false
   )]
   show_millis:           bool,
   #[setting(
      key = "ignoreSelf",
      title = "Ignore Self",
      description = "Don't add indicator to your own messages",
      default = false
   )]
   ignore_self:           bool,
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Created,
   Mark,
   Click,
}

const DISCORD_EPOCH: i64 = 1_420_070_400_000;
/// How far old Discord Android clients are off, around 17 days.
const DISCORD_KT_DELAY: i64 = 1_471_228_928;
const DAY: i64 = 86_400_000;
/// Two minutes, past which a delay isn't taken seriously.
const TROLL_LIMIT: i64 = 120_000;
/// Messages whose delay is kept, the oldest dropped first.
const KEPT: usize = 4096;
/// Discord's `status-danger`, `status-warning`, `status-positive` and
/// `text-muted`.
const RED: u32 = 0xFFF2_3F43;
const YELLOW: u32 = 0xFFF0_B232;
const GREEN: u32 = 0xFF23_A55A;
const MUTED: u32 = 0xFF94_9BA4;

/// The original's three bars.
const BARS: [&str; 3] = [
   "M4.8001 12C4.8001 11.5576 4.51344 11.2 4.16023 11.2H2.23997C1.88676 11.2 1.6001 11.5576 \
    1.6001 12V13.6C1.6001 14.0424 1.88676 14.4 2.23997 14.4H4.15959C4.5128 14.4 4.79946 14.0424 \
    4.79946 13.6L4.8001 12Z",
   "M9.6001 7.12724C9.6001 6.72504 9.31337 6.39998 8.9601 6.39998H7.0401C6.68684 6.39998 6.40011 \
    6.72504 6.40011 7.12724V13.6727C6.40011 14.0749 6.68684 14.4 7.0401 14.4H8.9601C9.31337 14.4 \
    9.6001 14.0749 9.6001 13.6727V7.12724Z",
   "M14.4001 2.31109C14.4001 1.91784 14.1134 1.59998 13.7601 1.59998H11.8401C11.4868 1.59998 \
    11.2001 1.91784 11.2001 2.31109V13.6888C11.2001 14.0821 11.4868 14.4 11.8401 \
    14.4H13.7601C14.1134 14.4 14.4001 14.0821 14.4001 13.6888V2.31109Z",
];
/// How strong a muted bar is beside a colored one where an icon draws in one
/// color, in place of the `text-muted` the original has there.
const FAINT: &str = "0.35";

/// What came with a message.
#[derive(Clone, Copy)]
struct Sent {
   author: Option<u64>,
   /// The message's own time less its nonce's, in milliseconds.
   delta:  i64,
}

/// What a message's mark shows.
struct Latency {
   /// `None` when only the old client shows.
   delta:  Option<String>,
   ahead:  bool,
   kotlin: bool,
   color:  u32,
   /// How many of the bars take `color`.
   lit:    usize,
}

impl Latency {
   /// The original's tooltip.
   fn text(&self) -> String {
      const KOTLIN: &str = "User is suspected to be on an old Discord Android client";
      let Some(delta) = &self.delta else {
         return KOTLIN.to_owned();
      };
      let mut text = if self.ahead {
         format!("This user's clock is {delta} ahead.")
      } else {
         format!("This message was sent with a delay of {delta}.")
      };
      if self.kotlin {
         text.push_str(&format!(" {KOTLIN}."));
      }
      text
   }
}

#[derive(Default)]
struct State {
   sent:    HashMap<u64, Sent>,
   order:   VecDeque<u64>,
   created: Option<Subscription>,
   mark:    Option<Decorator>,
   clicks:  Option<Mounted>,
   parts:   DecorationParts,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Carries the threshold over from its old key, once.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   // Only settings on the page can be read.
   define(&[Spec {
      key:         OLD_THRESHOLD.to_owned(),
      title:       "Latency".to_owned(),
      description: None,
      kind:        Kind::Number(DEFAULT_LATENCY),
   }]);
   let old = get(OLD_THRESHOLD);
   Options::define();
   if let Setting::Number(seconds) = old
      && seconds != DEFAULT_LATENCY
   {
      set(LATENCY, &Setting::Number(seconds));
   }
   if let Err(err) = storage::set(MOVED, "true") {
      write(Level::Warn, &format!("old settings: {}", err.name()));
   }
}

fn sent_at(snowflake: u64) -> i64 {
   (snowflake >> 22).cast_signed() + DISCORD_EPOCH
}

/// The id and delay of a message the gateway brought. Bots basically never send
/// a nonce, and one that does rarely sends a snowflake.
fn read(message: &Message) -> Option<(u64, Sent)> {
   let author = message.author();
   if author.as_ref().is_some_and(|author| author.bot()) {
      return None;
   }
   let id = message.id()?;
   let nonce = message.nonce()?.parse().ok()?;
   Some((id, Sent {
      author: author.and_then(|author| author.id()),
      delta:  sent_at(id) - sent_at(nonce),
   }))
}

/// `delta` milliseconds in words, like `1 minute and 5 seconds`.
fn words(delta: i64, millis: bool) -> String {
   let units = [
      (delta / DAY, "day"),
      (delta / 3_600_000 % 24, "hour"),
      (delta / 60_000 % 60, "minute"),
      (delta / 1000 % 60, "second"),
      (delta % 1000, "millisecond"),
   ];
   let last = if millis { "millisecond" } else { "second" };
   let mut text = String::new();
   for (count, unit) in units {
      if count <= 0 {
         continue;
      }
      if !text.is_empty() {
         text.push_str(if unit == last { " and " } else { " " });
      }
      let plural = if count > 1 { "s" } else { "" };
      text.push_str(&format!("{count} {unit}{plural}"));
   }
   if text.is_empty() {
      "0 seconds".to_owned()
   } else {
      text
   }
}

fn latency(sent: Sent, options: &Options) -> Option<Latency> {
   if options.ignore_self && sent.author.is_some() && sent.author == current_user() {
      return None;
   }
   let mut delta = sent.delta;
   if !options.show_millis {
      delta = (delta + 500).div_euclid(1000) * 1000;
   }
   let mut kotlin = false;
   // A day of padding for good measure.
   if -delta >= DISCORD_KT_DELAY - DAY {
      kotlin = options.detect_discord_kotlin;
      delta += DISCORD_KT_DELAY;
   }
   let ahead = delta < 0;
   #[expect(
      clippy::cast_possible_truncation,
      reason = "a threshold in seconds, held to a year"
   )]
   let threshold = (options.latency.clamp(0.0, 31_536_000.0) * 1000.0) as i64;
   let over = delta.abs() >= threshold;
   if !over && !kotlin {
      return None;
   }
   let (color, lit) = if kotlin {
      (GREEN, 2)
   } else if delta >= TROLL_LIMIT || ahead {
      (MUTED, 3)
   } else if delta >= threshold * 2 {
      (RED, 1)
   } else {
      (YELLOW, 2)
   };
   Some(Latency {
      delta: over.then(|| words(delta.abs(), options.show_millis)),
      ahead,
      kotlin,
      color,
      lit,
   })
}

fn latency_of(id: u64) -> Option<Latency> {
   let sent = STATE.with_borrow(|state| state.sent.get(&id).copied())?;
   latency(sent, &Options::load())
}

/// The original's 12 px icon in the 22 px box the host gives one in a message
/// header, each bar with an opacity.
fn icon(bars: impl IntoIterator<Item = (&'static str, &'static str)>) -> GlyphArt {
   let bars = bars
      .into_iter()
      .map(|(bar, opacity)| format!(r#"<path fill-opacity="{opacity}" d="{bar}"/>"#))
      .collect::<String>();
   GlyphArt::Svg(format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-6.67 -6.67 29.33 29.33">{bars}</svg>"#
   ))
}

/// The bars, the muted ones as a layer under the lit ones where layers draw.
fn icons(latency: &Latency, stacked: bool) -> Vec<Glyph> {
   let (lit, muted) = BARS.split_at(latency.lit);
   let glyph = |art, color| {
      Glyph {
         art,
         color: Some(color),
         uri: None,
      }
   };
   let full = |bars: &[&'static str]| icon(bars.iter().map(|&bar| (bar, "1")).collect::<Vec<_>>());
   if muted.is_empty() {
      vec![glyph(full(lit), latency.color)]
   } else if stacked {
      vec![glyph(full(muted), MUTED), glyph(full(lit), latency.color)]
   } else {
      let faint = muted.iter().map(|&bar| (bar, FAINT));
      let bars = lit.iter().map(|&bar| (bar, "1")).chain(faint);
      vec![glyph(icon(bars), latency.color)]
   }
}

/// Puts the icon before the name with the original's tooltip, where the client
/// draws those. Whether it was asked to.
fn detail(latency: &Latency, parts: &DecorationParts) -> bool {
   let text = latency.text();
   let detail = Detail {
      pieces: &[PieceDetail {
         tooltip: Some(&text),
         stacked: true,
         ..PieceDetail::default()
      }],
      before: true,
      ..Detail::default()
   };
   parts.has(DecorationPart::Tooltip)
      && call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      )
      .is_ok()
}

fn redraw(id: Option<u64>) {
   STATE.with_borrow(|state| {
      if let Some(mark) = &state.mark {
         mark.invalidate(id);
      }
   });
}

struct MessageLatency;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, surfaces],
   description: "Displays an indicator for messages that took ≥n seconds to send",
   version: "0.5.0",
   min_sunbird: "2026.12.24.0100",
   author: "amaanq",
   tags: Hook,
)]
impl Plugin for MessageLatency {
   async fn init() -> Result<(), String> {
      move_old();
      let created = subscribe(Hook::Created.into(), Event::MessageCreate.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })?;
      // Older hosts have no marks and draw it as a line under the message.
      let mark = decorate(Hook::Mark.into(), Decoration::MessageMark.name(), 0)
         .or_else(|_| decorate(Hook::Mark.into(), Decoration::MessageHeader.name(), 0))?;
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      // Without tooltips, a click says what the original's does. A phone shows
      // the delay in words.
      let phone = matches!(running_on(), Platform::Android | Platform::Ios);
      let clicks = (!phone && !parts.has(DecorationPart::Tooltip))
         .then(|| add_message_click(Hook::Click.into()))
         .and_then(|clicks| {
            clicks
               .inspect_err(|err| {
                  write(Level::Info, &format!("no clicks on marks: {}", err.name()));
               })
               .ok()
         });
      STATE.with_borrow_mut(|state| {
         state.created = Some(created);
         state.mark = Some(mark);
         state.clicks = clicks;
         state.parts = parts;
      });
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw(None);
   }

   async fn account_switched(_user: u64) {
      redraw(None);
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let Some((id, sent)) = payload.message().as_ref().and_then(read) else {
         return;
      };
      STATE.with_borrow_mut(|state| {
         if state.sent.insert(id, sent).is_none() {
            state.order.push_back(id);
         }
         while state.order.len() > KEPT {
            if let Some(old) = state.order.pop_front() {
               state.sent.remove(&old);
            }
         }
      });
      redraw(Some(id));
   }

   fn message_clicked(_tag: Hook, message: &Message) -> bool {
      if clicked_on() != ClickSpot::Decoration {
         return false;
      }
      let Some(latency) = message.id().and_then(latency_of) else {
         return false;
      };
      toast(&latency.text());
      true
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let latency = latency_of(id)?;
      let stacked = STATE.with_borrow(|state| {
         detail(&latency, &state.parts) && state.parts.has(DecorationPart::Stacked)
      });
      Some(Rendered {
         pieces: vec![Piece {
            icons: icons(&latency, stacked),
            color: Some(latency.color),
            text:  latency
               .delta
               .unwrap_or_else(|| "Old Discord Android client".to_owned()),
         }],
         tint:   None,
      })
   }
}
