//! Pictures a theme lays over its page background, such as twinkling stars.
//!
//! They are the `::before` and `::after` of Discord's background layer or of
//! the page itself, fixed in the window with a picture of their own, and the
//! `@keyframes` that move them.
//!
//! The host draws them over the wallpaper, under everything Discord draws.
//! What a layer asks for that cannot be drawn that way leaves it out.

use std::collections::BTreeMap;

use crate::{
   css::{
      MAX_MEDIA_DEPTH,
      Scope,
      ThemeMode,
      Vars,
      classify_media,
   },
   images::{
      ImageTable,
      ThemeImage,
      first_image,
   },
   length::{
      Length,
      Window,
      number,
      seconds,
   },
   read::{
      Statement,
      blank_comments,
      declarations,
      list,
      statements,
      words,
   },
   wallpaper::parse_position,
};

/// The most stops one `@keyframes` keeps.
const MAX_KEYS: usize = 256;

/// How a layer's picture fills its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerFill {
   /// As large as the box, whatever its shape.
   Stretch,
   Cover,
   Contain,
}

/// One picture over the wallpaper.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
   pub image:    ThemeImage,
   left:         Length,
   top:          Length,
   width:        Length,
   height:       Length,
   pub fill:     LayerFill,
   /// Where in its box a picture of another shape sits, each axis 0 to 1.
   pub position: [f32; 2],
   /// Whether it only lightens what is under it (`mix-blend-mode: screen`).
   pub screen:   bool,
   opacity:      f32,
   pub motion:   Option<Motion>,
}

/// An endless animation of a layer's opacity and size.
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
   /// How long it takes from the first key to the last.
   seconds:   f32,
   /// Whether every other run goes backwards.
   alternate: bool,
   /// By where they are, the first at 0 and the last at 1.
   keys:      Vec<Key>,
}

/// One stop of a [`Motion`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
   at:      f32,
   opacity: f32,
   scale:   f32,
   /// In how many jumps it goes to the next stop, 0 for smoothly.
   steps:   u32,
}

impl Motion {
   /// How often one that goes smoothly is drawn, in milliseconds.
   const SMOOTH_MS: f32 = 50.0;
   /// The shortest time between two draws, in milliseconds.
   const LEAST_MS: f32 = 33.0;

   /// The opacity and scale `ms` after it started.
   fn at(&self, ms: u64) -> (f32, f32) {
      #[expect(
         clippy::cast_precision_loss,
         reason = "f64 is exact for centuries of milliseconds"
      )]
      let runs = ms as f64 / 1000.0 / f64::from(self.seconds);
      let back = self.alternate && runs % 2.0 >= 1.0;
      #[expect(clippy::cast_possible_truncation, reason = "a fraction of one run")]
      let along = runs.fract() as f32;
      let along = if back { 1.0 - along } else { along };
      let next = self.keys.partition_point(|key| key.at <= along);
      let Some(from) = self.keys.get(next.saturating_sub(1)) else {
         return (1.0, 1.0);
      };
      let Some(to) = self.keys.get(next) else {
         return (from.opacity, from.scale);
      };
      let mut part = (along - from.at) / (to.at - from.at);
      if from.steps > 0 {
         #[expect(clippy::cast_precision_loss, reason = "at most 1000 steps")]
         let steps = from.steps as f32;
         part = (part * steps).floor() / steps;
      }
      let mix = |a: f32, b: f32| (b - a).mul_add(part, a);
      (mix(from.opacity, to.opacity), mix(from.scale, to.scale))
   }

   /// How long it looks the same at a time, in milliseconds.
   #[must_use]
   pub fn beat_ms(&self) -> u64 {
      let shortest = self
         .keys
         .windows(2)
         .map(|pair| {
            match pair {
               [from, to] if from.steps > 0 => {
                  #[expect(clippy::cast_precision_loss, reason = "at most 1000 steps")]
                  let steps = from.steps as f32;
                  (to.at - from.at) * self.seconds * 1000.0 / steps
               },
               _ => Self::SMOOTH_MS,
            }
         })
         .fold(1000.0, f32::min);
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "between 33 and 1000"
      )]
      let beat = shortest.clamp(Self::LEAST_MS, 1000.0).round() as u64;
      beat
   }
}

impl Layer {
   /// Where its box is in `window`, in real pixels: left, top, width and
   /// height, before its motion scales it.
   #[must_use]
   pub fn place(&self, window: Window) -> [f32; 4] {
      [
         self.left.at(window, window.width),
         self.top.at(window, window.height),
         self.width.at(window, window.width),
         self.height.at(window, window.height),
      ]
   }

   /// How much larger its motion makes it at most.
   #[must_use]
   pub fn largest(&self) -> f32 {
      self
         .motion
         .iter()
         .flat_map(|motion| &motion.keys)
         .map(|key| key.scale)
         .fold(1.0, f32::max)
   }

   /// Its opacity and how much larger it is, `ms` after it first showed.
   #[must_use]
   pub fn look(&self, ms: u64) -> (f32, f32) {
      self
         .motion
         .as_ref()
         .map_or((self.opacity, 1.0), |motion| motion.at(ms))
   }
}

/// What the layers of one element are, by the order they are drawn in: the
/// page, the app in it and the background in that, each `::before` first.
type Drawn = (u8, bool);

/// The element `selector` draws a layer of, if that is all it says.
fn drawn_by(selector: &str) -> Option<Drawn> {
   let (of, side) = selector.trim().rsplit_once(':')?;
   let after = match side.to_ascii_lowercase().as_str() {
      "before" => false,
      "after" => true,
      _ => return None,
   };
   let of = of.strip_suffix(':').unwrap_or(of);
   let quoted = of.replace('\'', "\"");
   let place = match quoted.as_str() {
      "body" | "html body" => 0,
      "#app-mount" => 1,
      r#"[class^="bg_"]"# | r#"[class*="bg_"]"# | r#"[class*=" bg_"]"# => 2,
      class
         if class
            .strip_prefix(".bg_")
            .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) =>
      {
         2
      },
      _ => return None,
   };
   Some((place, after))
}

type Block = BTreeMap<String, String>;

/// Everything of a theme's sheets that layers are made of.
#[derive(Default)]
struct Found {
   boxes:  BTreeMap<Drawn, Block>,
   frames: BTreeMap<String, Vec<(f32, Block)>>,
}

impl Found {
   fn read(&mut self, text: &str, mode: ThemeMode, depth: usize) {
      for Statement { head, body, .. } in statements(text, 0).0 {
         let Some((body, _)) = body else {
            continue;
         };
         let lower = head.to_ascii_lowercase();
         if let Some(name) = lower
            .strip_prefix("@keyframes")
            .or_else(|| lower.strip_prefix("@-webkit-keyframes"))
         {
            let name = &head[head.len() - name.len()..];
            self.frames.insert(
               name.trim().trim_matches(['"', '\'']).to_owned(),
               stops(body),
            );
         } else if head.starts_with('@') {
            let ours = lower.starts_with("@supports")
               || lower.starts_with("@layer")
               || matches!(
                  (classify_media(head), mode),
                  (Some(Scope::Dark), ThemeMode::Dark) | (Some(Scope::Light), ThemeMode::Light)
               );
            if ours && depth < MAX_MEDIA_DEPTH {
               self.read(body, mode, depth + 1);
            }
         } else {
            for drawn in list(head).filter_map(drawn_by) {
               said(body, self.boxes.entry(drawn).or_default());
            }
         }
      }
   }
}

/// Puts a block's declarations into `into`, over those it has.
fn said(body: &str, into: &mut Block) {
   for (name, value) in declarations(body, 0).filter_map(|one| one.said.ok()) {
      let value = value
         .rsplit_once('!')
         .filter(|(_, last)| last.trim().eq_ignore_ascii_case("important"))
         .map_or(value, |(value, _)| value.trim_end());
      let name = name.to_ascii_lowercase();
      // A shorthand sets all it stands for.
      match name.as_str() {
         "background" => into.retain(|name, _| !name.starts_with("background-")),
         "animation" => into.retain(|name, _| !name.starts_with("animation-")),
         "inset" => {
            into.retain(|name, _| !matches!(name.as_str(), "top" | "right" | "bottom" | "left"));
         },
         _ => {},
      }
      into.insert(name, value.to_owned());
   }
}

/// The stops of an `@keyframes` block, by where they are.
fn stops(body: &str) -> Vec<(f32, Block)> {
   let mut stops: Vec<(f32, Block)> = Vec::new();
   for Statement { head, body, .. } in statements(body, 0).0 {
      let Some((body, _)) = body else {
         continue;
      };
      for word in list(head) {
         let at = match word.to_ascii_lowercase().as_str() {
            "from" => Some(0.0),
            "to" => Some(1.0),
            word => {
               word
                  .strip_suffix('%')
                  .and_then(|part| part.trim().parse::<f32>().ok())
                  .map(|part| part / 100.0)
            },
         };
         let Some(at) = at.filter(|at| (0.0..=1.0).contains(at)) else {
            continue;
         };
         let same = stops
            .iter()
            .position(|(there, _)| (there - at).abs() < f32::EPSILON);
         let slot = match same {
            Some(slot) => slot,
            None if stops.len() < MAX_KEYS => {
               stops.push((at, Block::new()));
               stops.len() - 1
            },
            None => continue,
         };
         said(body, &mut stops[slot].1);
      }
   }
   stops.sort_by(|a, b| a.0.total_cmp(&b.0));
   stops
}

/// The layers of `source`'s sheets in `mode`, in the order they are drawn.
pub(crate) fn read(
   source: &[String],
   vars: &mut Vars<'_>,
   images: &ImageTable,
   mode: ThemeMode,
) -> Vec<Layer> {
   let mut found = Found::default();
   for css in source {
      found.read(&blank_comments(css).0, mode, 0);
   }
   let Found { boxes, frames } = found;
   boxes
      .into_values()
      .filter_map(|mut block| {
         expand(&mut block, vars)?;
         layer(&block, &frames, vars, images)
      })
      .collect()
}

/// Puts the variables into a block's values. A value whose variable is not
/// there is as if it was never said.
fn expand(block: &mut Block, vars: &mut Vars<'_>) -> Option<()> {
   block.retain(|_, value| {
      let Ok(read) = vars.expand(value) else {
         return false;
      };
      read.trim().clone_into(value);
      true
   });
   (!block.is_empty()).then_some(())
}

fn layer(
   block: &Block,
   frames: &BTreeMap<String, Vec<(f32, Block)>>,
   vars: &mut Vars<'_>,
   images: &ImageTable,
) -> Option<Layer> {
   let get = |name: &str| block.get(name).map(String::as_str);
   let is =
      |name: &str, value: &str| get(name).is_some_and(|said| said.eq_ignore_ascii_case(value));
   if get("content").is_none_or(|content| content.eq_ignore_ascii_case("none"))
      || is("display", "none")
   {
      return None;
   }
   if is("visibility", "hidden") || !(is("position", "fixed") || is("position", "absolute")) {
      return None;
   }
   // Over Discord itself, which the host cannot draw there.
   if get("z-index").and_then(number).is_some_and(|z| z > 0.0) {
      return None;
   }
   let screen = match get("mix-blend-mode") {
      None | Some("normal") => false,
      Some("screen") => true,
      Some(_) => return None,
   };
   let image = first_image(
      get("background-image").or_else(|| get("background"))?,
      images,
   )?;
   let (fill, position) = filled(block)?;
   let ([left, width], [top, height]) = (side(block, 0)?, side(block, 1)?);
   let opacity = get("opacity")
      .and_then(number)
      .unwrap_or(1.0)
      .clamp(0.0, 1.0);
   Some(Layer {
      image,
      left,
      top,
      width,
      height,
      fill,
      position,
      screen,
      opacity,
      motion: motion(block, opacity, frames, vars),
   })
}

/// Where a box starts and how long it is, across (0) or down (1).
fn side(block: &Block, axis: usize) -> Option<[Length; 2]> {
   let [start, end, long] = [["left", "right", "width"], ["top", "bottom", "height"]][axis];
   let inset = |place: usize| {
      let parts = words(block.get("inset")?);
      let part = parts
         .get(place)
         .or_else(|| parts.get(place % 2))
         .or_else(|| parts.first())?;
      Length::parse(part)
   };
   let read = |name: &str| block.get(name).and_then(|value| Length::parse(value));
   // `inset` goes round from the top.
   let (start_at, end_at) = if axis == 0 { (3, 1) } else { (0, 2) };
   let start = read(start).or_else(|| inset(start_at));
   let end = read(end).or_else(|| inset(end_at));
   match (start, read(long), end) {
      (Some(start), Some(long), _) => Some([start, long]),
      (Some(start), None, Some(end)) => Some([start.clone(), Length::between(start, end)]),
      (None, Some(long), Some(end)) => Some([Length::between(long.clone(), end), long]),
      (None, Some(long), None) => Some([Length::ZERO, long]),
      _ => None,
   }
}

/// How the picture fills its box and where in it one of another shape sits.
/// `None` for one shown at its own size or repeated.
fn filled(block: &Block) -> Option<(LayerFill, [f32; 2])> {
   let short = block.get("background").map_or("", String::as_str);
   let (before, after) = crate::read::split_once(short, b'/').unwrap_or((short, ""));
   let written = block
      .get("background-size")
      .map_or(after, String::as_str)
      .to_ascii_lowercase();
   let sizes = words(&written);
   let fill = match sizes.as_slice() {
      ["cover", ..] => LayerFill::Cover,
      ["contain", ..] => LayerFill::Contain,
      ["100%", "100%", ..] => LayerFill::Stretch,
      _ => return None,
   };
   let position = block
      .get("background-position")
      .cloned()
      .unwrap_or_else(|| {
         let places = ["left", "right", "top", "bottom", "center"];
         words(before)
            .into_iter()
            .filter(|word| {
               places.contains(&word.to_ascii_lowercase().as_str())
                  || word.ends_with('%')
                  || *word == "0"
            })
            .collect::<Vec<_>>()
            .join(" ")
      });
   let position = if position.is_empty() {
      [0.0; 2]
   } else {
      parse_position(&position)
   };
   Some((fill, position))
}

/// The animation a block names, if it never ends. One that does leaves the
/// layer as it is without.
fn motion(
   block: &Block,
   opacity: f32,
   frames: &BTreeMap<String, Vec<(f32, Block)>>,
   vars: &mut Vars<'_>,
) -> Option<Motion> {
   let long = |part: &str| {
      block
         .get(&format!("animation-{part}"))
         .map_or("", String::as_str)
   };
   let written = [
      block.get("animation").map_or("", String::as_str),
      long("name"),
      long("duration"),
      long("iteration-count"),
      long("direction"),
      long("timing-function"),
   ]
   .join(" ");
   let parts = words(&written);
   let has = |word: &str| parts.iter().any(|part| part.eq_ignore_ascii_case(word));
   if !has("infinite") || has("paused") {
      return None;
   }
   let marks = parts
      .iter()
      .find_map(|part| frames.get(part.trim_matches(['"', '\''])))?;
   let seconds = parts
      .iter()
      .find_map(|part| seconds(part))
      .filter(|&time| time > 0.05)?;
   let steps = parts.iter().find_map(|part| jumps(part)).unwrap_or(0);
   let mut last = Key {
      at: 0.0,
      opacity,
      scale: 1.0,
      steps,
   };
   let mut keys = Vec::with_capacity(marks.len() + 2);
   for (at, block) in marks {
      let mut read = |name: &str| block.get(name).and_then(|value| vars.expand(value).ok());
      last = Key {
         at:      *at,
         opacity: read("opacity")
            .and_then(|value| number(value.trim()))
            .map_or(last.opacity, |value| value.clamp(0.0, 1.0)),
         scale:   read("transform")
            .and_then(|value| scaled(&value))
            .unwrap_or(last.scale),
         steps:   read("animation-timing-function")
            .and_then(|value| jumps(value.trim()))
            .unwrap_or(steps),
      };
      keys.push(last);
   }
   // An end that is not written is the layer without its animation.
   let still = Key {
      at: 0.0,
      opacity,
      scale: 1.0,
      steps,
   };
   if keys.first()?.at > 0.0 {
      keys.insert(0, still);
   }
   if keys.last()?.at < 1.0 {
      keys.push(Key { at: 1.0, ..still });
   }
   let alternate = has("alternate");
   Some(Motion {
      seconds,
      alternate,
      keys,
   })
}

/// How many jumps `steps(n)` makes, 0 for a smooth timing function. `None`
/// for anything else.
fn jumps(text: &str) -> Option<u32> {
   let lower = text.to_ascii_lowercase();
   if let Some(inner) = lower
      .strip_prefix("steps(")
      .and_then(|rest| rest.strip_suffix(')'))
   {
      let count = inner.split(',').next()?.trim().parse::<u32>().ok()?;
      return (1..=1000).contains(&count).then_some(count);
   }
   (lower == "linear" || lower.starts_with("ease") || lower.starts_with("cubic-bezier("))
      .then_some(0)
}

/// The size `transform: scale(…)` alone gives, or `none`.
fn scaled(text: &str) -> Option<f32> {
   let lower = text.trim().to_ascii_lowercase();
   if lower == "none" {
      return Some(1.0);
   }
   let inner = lower.strip_prefix("scale(")?.strip_suffix(')')?;
   number(inner).filter(|scale| (0.0..=16.0).contains(scale))
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::ThemeSpec;

   const WINDOW: Window = Window {
      width:  1920.0,
      height: 1080.0,
      scale:  1.0,
   };

   fn layers(css: &str) -> Vec<Layer> {
      let css = format!(":root {{ --background-image: url(https://a.b/c.png); }}\n{css}");
      let palette = ThemeSpec::parse_css(&css).resolve(ThemeMode::Dark);
      palette.wallpaper.expect("wallpaper").layers
   }

   #[test]
   fn stars_and_eyes_are_read_as_written() {
      let found = layers(
         r#"
         :root { --k: max(100vw / 1920, 100vh / 1080); --speed: 1; --stars: block; }
         [class^="bg_"]::after { content: ""; position: fixed; mix-blend-mode: screen;
            left: calc((100vw - 1920 * var(--k)) / 2 + 1280 * var(--k)); top: 10px;
            width: calc(400 * var(--k)); height: calc(220 * var(--k));
            background: url(https://a.b/eyes.png) 0 0 / 100% 100% no-repeat;
            animation: charge calc(4s * var(--speed)) linear infinite alternate; }
         [class^="bg_"]::before { content: ""; display: var(--stars); position: fixed; inset: 0;
            background: url(https://a.b/stars.png) center / cover no-repeat; opacity: .5 }
         @keyframes charge {
            0% { opacity: calc(var(--speed) * .2); transform: scale(.9); animation-timing-function: steps(10) }
            50% { opacity: .4; transform: scale(1); }
            to { opacity: 1; transform: scale(1.1) } }
         "#,
      );
      let [stars, eyes] = found.as_slice() else {
         panic!("{found:?}");
      };
      assert_eq!(
         stars.image,
         ThemeImage::Url("https://a.b/stars.png".to_owned())
      );
      assert_eq!((stars.fill, stars.position), (LayerFill::Cover, [0.5, 0.5]));
      assert_eq!(stars.place(WINDOW).map(f32::round), [
         0.0, 0.0, 1920.0, 1080.0
      ]);
      assert_eq!(
         (stars.look(9), stars.screen, stars.motion.is_none()),
         ((0.5, 1.0), false, true)
      );
      assert_eq!((eyes.fill, eyes.screen), (LayerFill::Stretch, true));
      let placed = eyes.place(WINDOW).map(f32::round);
      assert_eq!(placed, [1280.0, 10.0, 400.0, 220.0]);
      let near =
         |(a, b): (f32, f32), (c, d): (f32, f32)| (a - c).abs() < 1.0e-3 && (b - d).abs() < 1.0e-3;
      assert!(near(eyes.look(0), (0.2, 0.9)));
      // One step of ten holds until the next.
      assert!(near(eyes.look(1190), (0.3, 0.95)), "{:?}", eyes.look(1190));
      assert!(near(eyes.look(3000), (0.7, 1.05)));
      // Every other run goes back.
      assert!(near(eyes.look(5000), eyes.look(3000)));
      assert_eq!(eyes.motion.as_ref().map(Motion::beat_ms), Some(50));
   }

   #[test]
   fn what_the_host_cannot_draw_under_discord_is_left_out() {
      let good =
         "content: ''; position: fixed; inset: 0; background: url(https://a.b/c.png) 0 0 / cover;";
      assert_eq!(layers(&format!("body::before {{ {good} }}")).len(), 1);
      for bad in [
         "content: none",
         "display: none",
         "position: static",
         "z-index: 5",
         "mix-blend-mode: hue",
         "background: red",
         "background-size: auto",
      ] {
         assert!(
            layers(&format!("body::before {{ {good} {bad} }}")).is_empty(),
            "{bad}"
         );
      }
      assert_eq!(layers(&format!("body > div::before {{ {good} }}")).len(), 0);
      assert_eq!(
         layers(&format!(
            "@media (prefers-color-scheme: light) {{ body::before {{ {good} }} }}"
         ))
         .len(),
         0
      );
   }

   #[test]
   fn an_animation_that_ends_leaves_the_layer_still() {
      let good =
         "content: ''; position: fixed; inset: 0; background: url(https://a.b/c.png) 0 0 / cover;";
      let frames = "@keyframes a { from { opacity: 0 } }";
      let one = |animation: &str| {
         let found = layers(&format!(
            "{frames} body::before {{ {good} animation: {animation} }}"
         ));
         found[0].motion.clone()
      };
      assert!(one("a 2s").is_none());
      assert!(one("b 2s infinite").is_none());
      let motion = one("a 2s infinite").expect("motion");
      assert_eq!(motion.at(1000), (0.5, 1.0));
      assert_eq!(motion.beat_ms(), 50);
   }
}
