//! Discord markup under messages: `message-content-markup` decorations and
//! accessories returning `markup: true`. The text is parsed and its names read
//! from Phoenix's cache once, off the UI thread where it can be, and
//! [`crate::gpui::wrap_with_accessories`] draws it on every frame.

use std::{
   collections::{
      HashMap,
      HashSet,
   },
   hash::{
      BuildHasher,
      BuildHasherDefault,
      DefaultHasher,
   },
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::markup::{
   self,
   Block,
   Clock,
   Item,
   Line,
   Markup,
   Names,
   Server,
   Span,
};

use crate::mana_theme::{
   color_to_hsla,
   read_token,
   sunbird_palette,
};

/// A message's markup and the names it shows.
#[derive(Debug, PartialEq, Eq)]
pub struct Prepared {
   pub markup:  Markup,
   pub names:   Names,
   /// How the plugin's pieces the text came in are drawn, when one asks for
   /// more than text.
   pub dress:   Option<Dress>,
   source_hash: u64,
}

/// What each piece of a drawing adds to its text, and the box around all.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Dress {
   pub pieces: Vec<PieceDress>,
   /// The piece behind each span, by block. A code block has one entry.
   owners:     Vec<Vec<usize>>,
   /// Theme colors or `#rrggbb` behind the text and along its left edge.
   pub fill:   Option<String>,
   pub edge:   Option<String>,
   pub chip:   Option<phoenix_runtime::Chip>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PieceDress {
   /// Drawn in front of the text.
   pub icons:  Vec<crate::gpui::Icon>,
   pub italic: bool,
   /// A theme color, before `argb`.
   pub color:  Option<String>,
   pub argb:   Option<u32>,
   pub tip:    Option<crate::gpui::Tip>,
   /// The name a press on it reports, see [`crate::double_click::listen_piece`].
   pub press:  Option<String>,
   /// Its color also washes over its emojis.
   pub wash:   bool,
}

impl PieceDress {
   pub fn color(&self) -> Option<u32> {
      self
         .color
         .as_deref()
         .and_then(crate::names::color)
         .or(self.argb)
   }
}

impl Dress {
   /// The piece span `span` of block `block` came in.
   pub fn piece(&self, block: usize, span: usize) -> Option<&PieceDress> {
      self.pieces.get(*self.owners.get(block)?.get(span)?)
   }
}

const SPOILER_HASH: BuildHasherDefault<DefaultHasher> = BuildHasherDefault::new();

impl Prepared {
   /// Dialogs share message zero, and one message can have several accessories.
   /// Hash the text once at preparation so redraws only hash four numbers.
   pub fn spoiler_key(&self, message: u64, line: usize, span: usize) -> u64 {
      SPOILER_HASH
         .hash_one((message, self.source_hash, line, span))
         .max(1)
   }
}

/// `text` parsed as markup under message `message_id`, with the names its
/// mentions show in the message's server. `None` for empty text.
pub fn prepare(text: &str, message_id: u64) -> Option<Arc<Prepared>> {
   prepare_as(text, message_id, markup::parse)
}

/// [`prepare`] for text inside a line, such as a table's cell.
pub fn prepare_inline(text: &str, message_id: u64) -> Option<Arc<Prepared>> {
   prepare_as(text, message_id, markup::parse_inline)
}

fn prepare_as(
   text: &str,
   message_id: u64,
   parse: impl FnOnce(&str) -> Markup,
) -> Option<Arc<Prepared>> {
   if text.trim().is_empty() {
      return None;
   }
   Some(finish(parse(text), None, text, message_id))
}

/// `pieces` as one text, each parsed on its own so markup never runs from one
/// into the next, under message `message_id`.
pub fn prepare_pieces(
   pieces: Vec<(&str, PieceDress)>,
   fill: Option<String>,
   edge: Option<String>,
   chip: Option<phoenix_runtime::Chip>,
   message_id: u64,
) -> Option<Arc<Prepared>> {
   if pieces
      .iter()
      .all(|(text, dress)| text.trim().is_empty() && dress.icons.is_empty())
   {
      return None;
   }
   let whole = pieces.iter().map(|&(text, _)| text).collect::<String>();
   let icons = pieces
      .iter()
      .map(|(text, dress)| (*text, !dress.icons.is_empty()))
      .collect::<Vec<_>>();
   let (markup, owners) = join(&icons);
   let dress = Dress {
      pieces: pieces.into_iter().map(|(_, dress)| dress).collect(),
      owners,
      fill,
      edge,
      chip,
   };
   Some(finish(markup, Some(dress), &whole, message_id))
}

/// Parses each of `pieces` and joins their lines, with the piece behind every
/// span. A piece with an icon opens with an empty span that carries it.
fn join(pieces: &[(&str, bool)]) -> (Markup, Vec<Vec<usize>>) {
   let mut blocks = Vec::<Block>::new();
   let mut owners = Vec::<Vec<usize>>::new();
   // Whether the next piece goes on in the last line.
   let mut open = false;
   for (at, &(text, icon)) in pieces.iter().enumerate() {
      if icon {
         let mark = Span {
            item:  Item::Text(String::new()),
            style: markup::Style::NONE,
         };
         match blocks.last_mut() {
            Some(Block::Line(line)) if open => line.spans.push(mark),
            _ => {
               blocks.push(Block::Line(Line {
                  spans: vec![mark],
                  ..Line::default()
               }));
               owners.push(Vec::new());
            },
         }
         if let Some(spans) = owners.last_mut() {
            spans.push(at);
         }
         open = true;
      }
      if text.is_empty() {
         continue;
      }
      let (ends, text) = text
         .strip_suffix('\n')
         .map_or((false, text), |text| (true, text));
      // What spans lines is parsed whole, under the icon.
      let whole = text.contains("```") || text.starts_with(">>> ");
      let rest = if open
         && !whole
         && let Some(Block::Line(line)) = blocks.last_mut() {
         let (head, rest) = text
            .split_once('\n')
            .map_or((text, None), |(head, rest)| (head, Some(rest)));
         // An icon opening a line leaves the line's own marks to its text.
         let head = if icon && line.spans.len() == 1 {
            markup::parse(head)
         } else {
            markup::parse_inline(head)
         };
         if let Some(Block::Line(more)) = head.blocks.into_iter().next() {
            if icon && line.spans.len() == 1 {
               line.kind = more.kind;
               line.quote = more.quote;
               line.bullet = more.bullet;
            }
            if let Some(spans) = owners.last_mut() {
               spans.extend(std::iter::repeat_n(at, more.spans.len()));
            }
            line.spans.extend(more.spans);
         }
         rest
      } else {
         Some(text)
      };
      for block in rest.map(markup::parse).into_iter().flat_map(|rest| rest.blocks) {
         owners.push(match &block {
            Block::Line(line) => vec![at; line.spans.len()],
            Block::Code { .. } => vec![at],
         });
         blocks.push(block);
      }
      open = !ends;
   }
   (
      Markup {
         blocks,
         jumbo: false,
      },
      owners,
   )
}

fn finish(
   markup: Markup,
   dress: Option<Dress>,
   text: &str,
   message_id: u64,
) -> Arc<Prepared> {
   let names = markup::names_for(&markup, message_id, live_guild(message_id));
   Arc::new(Prepared {
      markup,
      names,
      dress,
      source_hash: SPOILER_HASH.hash_one(text),
   })
}

/// `runs` as one version of message `message_id`.
pub fn prepare_runs(runs: &[phoenix_runtime::Run], message_id: u64) -> Option<Arc<Prepared>> {
   // One plain run is a whole text, whose markdown goes across it.
   if let [run] = runs
      && run.color.is_none()
   {
      return prepare(&run.text, message_id);
   }
   let pieces = runs
      .iter()
      .map(|run| {
         (run.text.as_str(), PieceDress {
            color: run.color.clone(),
            wash: run.color.is_some(),
            ..PieceDress::default()
         })
      })
      .collect();
   prepare_pieces(pieces, None, None, None, message_id)
}

/// [`prepare_runs`] for a dialog, kept as [`prepare_dialog`] keeps its texts.
pub fn prepare_dialog_runs(runs: &[phoenix_runtime::Run]) -> Option<Arc<Prepared>> {
   type Kept = HashMap<Vec<phoenix_runtime::Run>, Arc<Prepared>>;
   static PREPARED: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);
   let mut held = PREPARED.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(prepared) = held.get(runs) {
      return Some(Arc::clone(prepared));
   }
   let prepared = prepare_runs(runs, 0)?;
   if held.len() >= 256 {
      held.clear();
   }
   held.insert(runs.to_vec(), Arc::clone(&prepared));
   drop(held);
   Some(prepared)
}

/// `text` prepared for a plugin's dialog, which has no message or server.
/// Dialogs redraw every frame, so each text is parsed and its names read once.
pub fn prepare_dialog(text: &str) -> Option<Arc<Prepared>> {
   static PREPARED: LazyLock<Mutex<HashMap<String, Arc<Prepared>>>> = LazyLock::new(Mutex::default);
   let mut held = PREPARED.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(prepared) = held.get(text) {
      return Some(Arc::clone(prepared));
   }
   let prepared = prepare(text, 0)?;
   // Emptied whole when full, well past what one dialog shows at once.
   if held.len() >= 2048 {
      held.clear();
   }
   held.insert(text.to_owned(), Arc::clone(&prepared));
   drop(held);
   Some(prepared)
}

/// The server of message `id` from the row that drew it last.
fn live_guild(id: u64) -> Server {
   live_server(id, |channel| {
      let state = phoenix_runtime::state()?;
      let database = phoenix_runtime::store::database(&state.files_dir()).ok()?;
      Some(markup::channel_guild(&database, channel).map_or(Server::Direct, Server::In))
   })
   .unwrap_or(Server::Unknown)
}

pub fn live_server(id: u64, resolve: impl FnOnce(u64) -> Option<Server>) -> Option<Server> {
   #[derive(serde::Deserialize)]
   struct Placed {
      channel_id: Option<String>,
      guild_id:   Option<String>,
   }
   let json = crate::rows::json(id)?;
   let placed = serde_json::from_str::<Placed>(&json).ok()?;
   if let Some(guild) = placed.guild_id.and_then(|guild| guild.parse().ok()) {
      return Some(Server::In(guild));
   }
   resolve(placed.channel_id?.parse().ok()?)
}

/// The local clock, in the language and hour cycle of the account once Discord
/// wrote a date itself, else in English with the system's hour cycle.
pub fn clock() -> Clock {
   static HOUR12: OnceLock<bool> = OnceLock::new();
   let clock = Clock::local(*HOUR12.get_or_init(markup::hour12));
   #[cfg(x86_desktop)]
   let clock = Clock {
      own: Some(crate::dates::format),
      ..clock
   };
   clock
}

/// Seconds since the epoch, for relative timestamps.
pub fn now() -> i64 {
   std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
}

/// Spoilers pressed open, by [`Prepared::spoiler_key`].
static REVEALED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// Spoilers kept open before all close again, so the set stays bounded.
const REVEALED_LIMIT: usize = 4096;

pub fn revealed(key: u64) -> bool {
   REVEALED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|open| open.contains(&key))
}

pub fn reveal(key: u64) {
   let mut guard = REVEALED.lock().unwrap_or_else(PoisonError::into_inner);
   let open = guard.get_or_insert_with(HashSet::new);
   if open.len() >= REVEALED_LIMIT {
      open.clear();
   }
   open.insert(key);
   drop(guard);
}

/// The colors markup draws with, as GPUI `[h, s, l, a]`.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
   pub text:             [f32; 4],
   pub muted:            [f32; 4],
   pub link:             [f32; 4],
   pub mention_fg:       [f32; 4],
   pub mention_bg:       [f32; 4],
   pub code_bg:          [f32; 4],
   pub border:           [f32; 4],
   pub quote:            [f32; 4],
   pub spoiler_hidden:   [f32; 4],
   pub spoiler_revealed: [f32; 4],
}

/// Discord's palette for markup, read again at most once a second since a
/// token read copies the theme's table.
pub fn palette() -> Palette {
   static CACHED: Mutex<Option<(Instant, Palette)>> = Mutex::new(None);
   let mut cached = CACHED.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some((at, palette)) = *cached
      && at.elapsed() < Duration::from_secs(1)
   {
      return palette;
   }
   let base = sunbird_palette();
   let pick = |names: &[&str], fallback: [f32; 4]| {
      names
         .iter()
         .find_map(|name| read_token(name))
         .map_or(fallback, |color| color_to_hsla(color, None))
   };
   let text = color_to_hsla(base.text, None);
   let muted = color_to_hsla(base.text_muted, None);
   let accent = color_to_hsla(base.accent, None);
   let palette = Palette {
      text,
      muted,
      link: pick(&["text-link"], accent),
      mention_fg: pick(&["mention-foreground"], text),
      mention_bg: pick(&["mention-background"], [accent[0], accent[1], accent[2], 0.3]),
      code_bg: pick(&["background-code"], color_to_hsla(base.bg_code, None)),
      border: color_to_hsla(base.border, None),
      quote: pick(&["border-strong", "border-normal"], [muted[0], muted[1], muted[2], 0.5]),
      spoiler_hidden: pick(&["spoiler-hidden-background"], color_to_hsla(base.bg_code, None)),
      spoiler_revealed: pick(
         &["spoiler-revealed-background"],
         color_to_hsla(base.bg_code, Some(0.6)),
      ),
   };
   *cached = Some((Instant::now(), palette));
   palette
}

#[test]
fn spoiler_reveals_follow_the_same_text_and_position_across_redraws() {
   let key = |text: &str, message, line, span| {
      prepare(text, message)
         .unwrap()
         .spoiler_key(message, line, span)
   };
   let first = key("||one||", 0, 0, 0);
   assert_ne!(first, 0);
   assert_eq!(first, key("||one||", 0, 0, 0));
   assert_ne!(first, key("||two||", 0, 0, 0));
   assert_ne!(first, key("||one||", 42, 0, 0));
   assert_ne!(key("||one||", 42, 0, 0), key("||two||", 42, 0, 0));
   // A line increment used to alias an ID increment of 2^15.
   let lines = "||one||\n||two||";
   assert_ne!(key(lines, 42, 1, 0), key(lines, 42 + (1 << 15), 0, 0));
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn runs_keep_their_colors_and_wash_their_emojis() {
      let run = |text: &str, color: Option<&str>| {
         phoenix_runtime::Run {
            text:  text.to_owned(),
            color: color.map(str::to_owned),
         }
      };
      let drawn = prepare_runs(
         &[
            run("see you ", None),
            run("soon", Some("#f47068")),
            run("<:wave:1583000000000000001>", Some("#85e89d")),
         ],
         0,
      )
      .expect("draws");
      let dress = drawn.dress.as_ref().expect("dressed");
      let color = |span| dress.piece(0, span).and_then(PieceDress::color);
      assert_eq!([color(0), color(1), color(2)], [
         None,
         Some(0xFFF4_7068),
         Some(0xFF85_E89D)
      ]);
      assert!(dress.piece(0, 2).is_some_and(|piece| piece.wash));
      // A whole text keeps the markdown that goes across it.
      assert!(prepare_runs(&[run("**bold**", None)], 0).is_some_and(|text| text.dress.is_none()));
   }

   fn text(markup: &Markup) -> Vec<String> {
      markup
         .blocks
         .iter()
         .map(|block| match block {
            Block::Line(line) => {
               line
                  .spans
                  .iter()
                  .map(|span| match &span.item {
                     Item::Text(text) => text.as_str(),
                     _ => "?",
                  })
                  .collect()
            },
            Block::Code { text, .. } => format!("[{text}]"),
         })
         .collect()
   }

   #[test]
   fn pieces_go_on_in_one_line_and_keep_their_spans() {
      let (markup, owners) = join(&[
         ("", true),
         ("hey **you**", false),
         ("\n(from English - ", false),
         ("Dismiss", false),
         (")", false),
      ]);
      assert_eq!(text(&markup), ["hey you", "(from English - Dismiss)"]);
      assert_eq!(owners, [vec![0, 1, 1], vec![2, 3, 4]]);
      for (block, owners) in markup.blocks.iter().zip(&owners) {
         let Block::Line(line) = block else {
            panic!("a line");
         };
         assert_eq!(line.spans.len(), owners.len());
      }
   }

   #[test]
   fn an_icon_leaves_a_line_its_heading() {
      let (markup, owners) = join(&[("# big", true)]);
      let Block::Line(line) = &markup.blocks[0] else {
         panic!("a line");
      };
      assert_eq!(line.kind, markup::LineKind::Heading(1));
      assert_eq!(owners, [vec![0, 0]]);
   }

   #[test]
   fn code_after_an_icon_stays_code() {
      let (markup, owners) = join(&[("```\nlet a;\n```", true), ("end", false)]);
      assert_eq!(text(&markup).first().map(String::as_str), Some(""));
      assert!(matches!(markup.blocks[1], Block::Code { .. }));
      assert_eq!(owners, [vec![0], vec![0], vec![1]]);
   }
}
