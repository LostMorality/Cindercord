//! A bar under a stretch of the draft that fades away, as autocorrect leaves
//! under a word it just fixed. The text is laid out a second time unseen over
//! the message box's own, whose words break where Discord's do, so the bar
//! follows the stretch onto each line it takes.

use std::{
   cell::Cell,
   ptr,
   sync::{
      Condvar,
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::{
   gpui::{
      self,
      RawDiv,
      gpui_px,
      push_any,
      push_div,
      raw_div,
      str_to_any,
      style_div,
      v_stack,
      zoomed,
   },
   mana_theme,
   modal,
};

/// How long a bar shows unless told, as the original's animation.
pub const MS: u64 = 2600;
/// The longest a bar shows.
pub const MAX_MS: u64 = 10_000;
/// The share of its time a bar stays whole.
const WHOLE: f32 = 0.6;
/// The time between two steps of the fade.
const STEP: Duration = Duration::from_millis(33);
/// The message box's text and the height of its lines.
const TEXT_PX: f32 = 16.0;
const LINE_PX: f32 = 22.0;
/// What the message box leaves free on its right.
const END_PX: f32 = 10.0;
/// The bar's bottom above its line's, 1px of which is below the letters' own
/// box.
const RISE_PX: f32 = 2.0;
/// The most words laid out. A draft longer than that scrolls.
const MAX_WORDS: usize = 300;

const POSITION_ABSOLUTE: u8 = 1;
const ALIGN_CENTER: u8 = 4;
const WHITE_SPACE_NOWRAP: u8 = 1;

#[derive(Clone, Debug)]
struct Mark {
   plugin:  String,
   channel: u64,
   /// The UTF-16 offset it starts at in the draft.
   start:   usize,
   /// What stands there while it shows.
   text:    String,
   since:   Instant,
   shown:   Duration,
}

static MARK: Mutex<Option<Mark>> = Mutex::new(None);
/// Wakes [`fade`] once there is another bar, or none.
static CHANGED: Condvar = Condvar::new();

fn mark() -> MutexGuard<'static, Option<Mark>> {
   MARK.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
   /// The channel whose message box is being drawn, 0 outside of one.
   pub(super) static CHANNEL: Cell<u64> = const { Cell::new(0) };
}

/// Whether the message box is drawn through the hook a bar is put in at.
pub fn supported() -> bool {
   super::draft::located() && modal::DIV_ID.load(std::sync::atomic::Ordering::Acquire) != 0
}

/// Shows `plugin`'s bar under `text`, which starts at the UTF-16 offset `start`
/// of the draft in `channel` or is about to, for `ms`. With Reduced Motion there
/// is none, as in the original.
pub fn set(plugin: &str, channel: u64, start: usize, text: &str, ms: u64) {
   // Read now, as one asks too rarely for `still::is` to be up to date.
   if crate::still::read_now() || !fades() {
      return;
   }
   *mark() = Some(Mark {
      plugin: plugin.to_owned(),
      channel,
      start,
      text: text.to_owned(),
      since: Instant::now(),
      shown: Duration::from_millis(ms.clamp(1, MAX_MS)),
   });
   CHANGED.notify_one();
   super::buttons::invalidate_composers();
}

/// Whether [`fade`] runs, starting it if it doesn't.
fn fades() -> bool {
   static RUNS: Mutex<bool> = Mutex::new(false);
   let mut runs = RUNS.lock().unwrap_or_else(PoisonError::into_inner);
   if !*runs {
      *runs = std::thread::Builder::new()
         .name("sunbird-draft-mark".to_owned())
         .spawn(fade)
         .inspect_err(|err| log::warn!("draft mark: no thread to fade it: {err}"))
         .is_ok();
   }
   *runs
}

/// Redraws the bar there is while it fades, then takes it off.
fn fade() {
   let mut held = mark();
   loop {
      let Some(bar) = held.as_ref() else {
         held = CHANGED.wait(held).unwrap_or_else(PoisonError::into_inner);
         continue;
      };
      let went = bar.since.elapsed();
      if let Some(left) = stays_whole(bar.shown, went) {
         held = CHANGED
            .wait_timeout(held, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
         continue;
      }
      if went >= bar.shown {
         *held = None;
      }
      drop(held);
      // Not `invalidate_composers`, which draws ten times a second at most.
      modal::force_redraw();
      std::thread::sleep(STEP);
      held = mark();
   }
}

/// How long a bar shown for `shown` is still whole after `went`, `None` once it
/// fades.
fn stays_whole(shown: Duration, went: Duration) -> Option<Duration> {
   shown
      .mul_f32(WHOLE)
      .checked_sub(went)
      .filter(|left| !left.is_zero())
}

/// Drops `plugin`'s bar, when it stops.
pub fn forget(plugin: &str) {
   let mut mark = mark();
   if mark.as_ref().is_some_and(|mark| mark.plugin == plugin) {
      *mark = None;
   }
   drop(mark);
   CHANGED.notify_one();
}

/// The bytes of `draft` that are `text` at the UTF-16 offset `start`, `None`
/// while something else is there.
fn stands(draft: &str, start: usize, text: &str) -> Option<(usize, usize)> {
   let start = super::draft::byte_at(draft, start)?;
   draft.get(start..)?.starts_with(text).then_some((start, start + text.len()))
}

/// CSS's `ease-in`, `cubic-bezier(.42, 0, 1, 1)`, at `x`.
fn ease_in(x: f32) -> f32 {
   let (mut low, mut high) = (0.0f32, 1.0f32);
   for _ in 0..16 {
      let t = f32::midpoint(low, high);
      let left = 1.0 - t;
      let at = (t * t).mul_add(t, 3.0 * left * t * left.mul_add(0.42, t));
      if at < x {
         low = t;
      } else {
         high = t;
      }
   }
   let t = f32::midpoint(low, high);
   t * t * 2.0f32.mul_add(-t, 3.0)
}

/// How much of the bar is seen once `share` of its time is over.
fn opacity(share: f32) -> f32 {
   1.0 - ease_in(((share - WHOLE) / (1.0 - WHOLE)).clamp(0.0, 1.0))
}

/// One piece of a line that never breaks: what is before the marked stretch,
/// what is in it and what is after.
type Word<'a> = [&'a str; 3];

/// The draft's own lines in their words, each with the space after it, cut
/// where the marked bytes begin and end.
fn words(text: &str, (start, end): (usize, usize)) -> Option<Vec<Vec<Word<'_>>>> {
   let mut count = 0;
   let mut lines = Vec::new();
   let mut at = 0;
   for line in text.split('\n') {
      let mut row = Vec::new();
      for word in line.split_inclusive(' ') {
         let cut = |edge: usize| edge.clamp(at, at + word.len()) - at;
         let (from, to) = (cut(start), cut(end));
         row.push([word.get(..from)?, word.get(from..to)?, word.get(to..)?]);
         at += word.len();
      }
      at += 1;
      count += row.len().max(1);
      if count > MAX_WORDS {
         return None;
      }
      lines.push(row);
   }
   Some(lines)
}

/// `text` unseen, on one line.
fn unseen(text: &str) -> Option<RawDiv> {
   let mut div = raw_div()?;
   style_div(&mut div, |s| {
      s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
      s.float(s.at.flex_shrink, 0.0);
      s.length(s.at.size[1], zoomed(LINE_PX));
      s.hsla(s.at.text_color, [0.0; 4]);
   });
   let mut text = str_to_any(text)?;
   push_any(&mut div, &mut text);
   Some(div)
}

/// The bar, along the bottom of what it is pushed into.
fn bar(color: [f32; 4]) -> Option<RawDiv> {
   let mut bar = raw_div()?;
   style_div(&mut bar, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.inset[2], zoomed(RISE_PX));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.length(s.at.size[1], zoomed(2.0));
      s.lengths(&s.at.corner_radii, zoomed(1.0));
      s.solid_background(color);
   });
   Some(bar)
}

/// The unseen draft with its bar, over the whole message box.
fn layer(text: &str, range: (usize, usize), color: [f32; 4]) -> Option<RawDiv> {
   let mut lines = v_stack(0.0)?;
   style_div(&mut lines, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.length(s.at.size[0], gpui::W_FULL);
      s.float(s.at.flex_shrink, 1.0);
      s.length(s.at.font_size, zoomed(TEXT_PX));
      s.length(s.at.line_height, zoomed(LINE_PX));
   });
   for words in words(text, range)? {
      let mut row = gpui::h_row(0.0, false)?;
      style_div(&mut row, |s| {
         s.set(s.at.flex_wrap, modal::FLEX_WRAP);
         s.length(s.at.min_size[1], zoomed(LINE_PX));
      });
      for [before, marked, after] in words {
         if marked.is_empty() {
            row = push_div(row, unseen(&format!("{before}{after}"))?);
            continue;
         }
         let mut word = gpui::h_row(0.0, false)?;
         style_div(&mut word, |s| s.float(s.at.flex_shrink, 0.0));
         if !before.is_empty() {
            word = push_div(word, unseen(before)?);
         }
         word = push_div(word, push_div(unseen(marked)?, bar(color)?));
         if !after.is_empty() {
            word = push_div(word, unseen(after)?);
         }
         row = push_div(row, word);
      }
      lines = push_div(lines, row);
   }
   // The message box centres its text, and grows around it once it is taller.
   let mut layer = gpui::h_row(0.0, false)?;
   style_div(&mut layer, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.length(s.at.padding[1], zoomed(END_PX));
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   Some(push_div(layer, lines))
}

/// Puts the bar into the message box Discord just named.
///
/// # Safety
/// `out` is the live, uniquely held native Div `Div::id` returned.
pub(super) unsafe fn named(out: *mut RawDiv) {
   let channel = CHANNEL.get();
   let Some(mark) = mark()
      .clone()
      .filter(|mark| mark.channel == channel && channel != 0)
   else {
      return;
   };
   let Some(text) = super::draft::current()
      .filter(|draft| draft.channel == channel)
      .map(|draft| draft.text)
   else {
      return;
   };
   let Some(range) = stands(&text, mark.start, &mark.text) else {
      return;
   };
   let color = mana_theme::read_token("text-link")
      .unwrap_or_else(|| mana_theme::sunbird_palette().accent);
   let [h, s, l, a] = mana_theme::color_to_hsla(color, None);
   let share = mark.since.elapsed().as_secs_f32() / mark.shown.as_secs_f32();
   let (Some(native), Some(layer)) =
      (gpui::layout(), layer(&text, range, [h, s, l, a * opacity(share)]))
   else {
      return;
   };
   let mut div = RawDiv::zeroed();
   // SAFETY: the decoded native size fits the scratch buffer, but Discord's
   // return slot may be smaller than RawDiv. Move only the live bytes.
   unsafe { ptr::copy_nonoverlapping(out.cast(), div.as_mut_ptr(), native.div.size) };
   let div = push_div(div, layer);
   // SAFETY: move the resulting div back into its original return slot.
   unsafe { ptr::copy_nonoverlapping(div.as_ptr(), out.cast(), native.div.size) };
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_bar_stays_whole_then_fades_out() {
      assert!((opacity(0.0) - 1.0).abs() < 0.001);
      assert!((opacity(0.6) - 1.0).abs() < 0.001);
      let half = opacity(0.8);
      assert!((half - 0.685).abs() < 0.01, "slow at first: {half}");
      assert!(opacity(1.0) < 0.001);
      assert!(opacity(2.0) < 0.001);
   }

   #[test]
   fn the_fade_waits_until_the_bar_is_no_longer_whole() {
      let ms = Duration::from_millis;
      assert_eq!(
         stays_whole(ms(1000), ms(0)).map(|left| left.as_millis()),
         Some(600)
      );
      assert_eq!(stays_whole(ms(1000), ms(700)), None);
      assert_eq!(stays_whole(ms(1000), ms(2000)), None);
   }

   #[test]
   fn a_draft_is_cut_at_its_words_and_the_marked_stretch() {
      let text = "a (the) b\n\nc";
      assert_eq!(words(text, (3, 6)).unwrap(), [
         vec![["a ", "", ""], ["(", "the", ") "], ["", "", "b"]],
         vec![],
         vec![["", "", "c"]],
      ]);
      // A stretch of two words has a bar under each.
      let both = words("ice cream", (0, 9)).unwrap();
      assert_eq!(both, [vec![["", "ice ", ""], ["", "cream", ""]]]);
      assert!(words(&"a ".repeat(MAX_WORDS + 1), (0, 1)).is_none());
   }

   #[test]
   fn offsets_count_as_the_draft_does() {
      assert_eq!(stands("\u{1f600} the", 3, "the"), Some((5, 8)));
      assert_eq!(stands("teh ", 0, "the"), None);
      assert_eq!(stands("the", 9, "the"), None);
   }
}
