//! The avatars of who reacted, after the count in a reaction: the `reactions`
//! area of the plugin surfaces.
//!
//! Discord names the box of each reaction `reaction-{message}-{emoji}-{kind}`,
//! so as one's layout begins it gets the avatars as its last child. One no
//! plugin told about yet is reported as `drawn` first, once.
//!
//! The row is Discord's own row of overlapping avatars at 90%, where each
//! avatar has the next one's edge cut out of it. GPUI cuts no picture that
//! way, so the cut ones are pictures of our own.

use std::{
   collections::HashMap,
   ffi::c_void,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};
use phoenix_themes::decode;

use crate::{
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      gpui_px,
   },
   modal,
   popout::{
      self,
      Colors,
      token,
   },
   surfaces,
};

const DRAWN: &str = "drawn";
/// Reactions kept, past which all are asked for again.
const MOST: usize = 4096;
/// Cut avatars kept, past which all are made again.
const MOST_CUT: usize = 1024;
/// How many avatars show before the rest become a number.
const SHOWN: usize = 5;
/// The row is drawn at this share of its size, in the middle of its room.
const SCALE: f32 = 0.9;
const AVATAR: f32 = 24.0;
const OVERLAP: f32 = 6.0;
const LEAD: f32 = 8.0;
/// The side of a cut avatar's picture.
const SIDE: u32 = 48;

static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(press as *const c_void);

/// How many listen for reactions. None is drawn into without one.
static LISTENING: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Debug, serde::Deserialize)]
struct User {
   #[serde(deserialize_with = "id")]
   id:     u64,
   avatar: String,
}

#[derive(Debug, serde::Deserialize)]
struct Reaction {
   key:   String,
   users: Vec<User>,
}

#[derive(Debug, serde::Deserialize)]
struct Set {
   #[serde(deserialize_with = "id")]
   message:   u64,
   reactions: Vec<Reaction>,
   /// A press on an avatar opens its profile in place of reacting.
   #[serde(default)]
   clickable: bool,
}

#[derive(Debug, serde::Deserialize)]
struct Forget {
   #[serde(default, deserialize_with = "some_id")]
   message: Option<u64>,
}

fn id<'de, D: serde::Deserializer<'de>>(from: D) -> Result<u64, D::Error> {
   let text = <String as serde::Deserialize>::deserialize(from)?;
   text.parse().map_err(serde::de::Error::custom)
}

fn some_id<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
   id(from).map(Some)
}

struct Row {
   users:     Vec<User>,
   clickable: bool,
}

/// What each drawn reaction holds, `None` once reported and until a plugin
/// answers.
type Rows = HashMap<u64, HashMap<String, Option<Arc<Row>>>>;

static ROWS: LazyLock<Mutex<Rows>> = LazyLock::new(Mutex::default);

fn rows() -> MutexGuard<'static, Rows> {
   ROWS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs an operation of the area.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   let invalid = |_| SurfaceError::Invalid;
   match call.op {
      "set" => {
         let set: Set = serde_json::from_str(call.args).map_err(invalid)?;
         let mut rows = rows();
         let held = rows.entry(set.message).or_default();
         for reaction in set.reactions {
            held.insert(
               reaction.key,
               Some(Arc::new(Row {
                  users:     reaction.users,
                  clickable: set.clickable,
               })),
            );
         }
         drop(rows);
      },
      "forget" => {
         let forget: Forget = serde_json::from_str(call.args).map_err(invalid)?;
         let mut rows = rows();
         match forget.message {
            Some(message) => drop(rows.remove(&message)),
            None => rows.clear(),
         }
         drop(rows);
      },
      other => return Err(surfaces::unhooked(Surface::Reactions, other)),
   }
   crate::accessories::invalidate_discord_windows();
   Ok("null".to_owned())
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if listener.kind != DRAWN {
      return Err(surfaces::unhooked(Surface::Reactions, &listener.kind));
   }
   if !crate::elements::supported() || gpui::layout().is_none() {
      return Err(SurfaceError::NotFoundInThisBuild);
   }
   LISTENING.fetch_add(1, Ordering::AcqRel);
   // The hook that lays them out goes in, and out, at the next flush.
   crate::mana_theme::request_apply();
   crate::accessories::invalidate_discord_windows();
   Ok(())
}

/// Stops what [`listened`] started, and takes the avatars away with the last.
pub fn unlistened(_listener: &SurfaceListener) {
   if LISTENING.fetch_sub(1, Ordering::AcqRel) == 1 {
      rows().clear();
      crate::mana_theme::request_apply();
      crate::accessories::invalidate_discord_windows();
   }
}

/// Whether reactions get avatars.
pub fn wanted() -> bool {
   LISTENING.load(Ordering::Acquire) > 0
}

/// The message and the emoji in a reaction's name. Its count, its glow and
/// the row they are in are named alike, with a word before the message.
fn named(name: &[u8]) -> Option<(u64, &str)> {
   let (message, key) = std::str::from_utf8(name)
      .ok()?
      .strip_prefix("reaction-")?
      .split_once('-')?;
   (!key.is_empty() && message.len() >= 15)
      .then(|| message.parse().ok())
      .flatten()
      .map(|message| (message, key))
}

/// Puts the avatars into the box `name` of a reaction, or reports it.
///
/// # Safety
/// `div` is the live `Div` named `name` whose layout begins, on the UI thread.
pub unsafe fn lay_out(name: &[u8], div: *mut u8) {
   let Some((message, key)) = named(name) else {
      return;
   };
   let row = {
      let mut rows = rows();
      let known = rows.get(&message).and_then(|held| held.get(key));
      match known {
         Some(row) => row.clone(),
         None => {
            if rows.len() >= MOST {
               rows.clear();
            }
            rows
               .entry(message)
               .or_default()
               .insert(key.to_owned(), None);
            drop(rows);
            report(message, key);
            return;
         },
      }
   };
   let Some(row) = row.filter(|row| !row.users.is_empty()) else {
      return;
   };
   let element = gpui::with_app(gpui::known_app(), || draw(&row)).and_then(gpui::div_any);
   if let Some(element) = element {
      // SAFETY: the caller's live `Div`, before it reads its children.
      unsafe { crate::views::fill(div, vec![], vec![element], false) };
   }
}

/// Tells the listeners, off the UI thread since a plugin may be busy.
fn report(message: u64, key: &str) {
   static TELL: LazyLock<Option<mpsc::Sender<String>>> = LazyLock::new(|| {
      let (tx, rx) = mpsc::channel::<String>();
      std::thread::Builder::new()
         .name("sunbird-reactions".to_owned())
         .spawn(move || {
            while let Ok(payload) = rx.recv() {
               surfaces::emit(Surface::Reactions, DRAWN, &payload);
            }
         })
         .ok()
         .map(|_| tx)
   });
   let payload = serde_json::json!({ "message": message.to_string(), "key": key }).to_string();
   if let Some(tell) = TELL.as_ref() {
      let _ = tell.send(payload);
   }
}

/// How many avatars show of `users`, and how many are only counted.
const fn split(users: usize) -> (usize, usize) {
   if users <= SHOWN {
      (users, 0)
   } else {
      (SHOWN - 1, users - (SHOWN - 1))
   }
}

fn draw(row: &Row) -> Option<RawDiv> {
   const CENTER: u8 = 4;
   let (avatars, rest) = split(row.users.len());
   let px = |px: f32| gpui_px(crate::headers::chrome_px(px));
   let side = AVATAR * SCALE;
   let more = (rest > 0).then(|| format!("+{rest}"));
   let more_wide = more
      .as_deref()
      .map(|more| (crate::tab_bar::wide(more, 12.0) + 16.0).max(AVATAR));
   #[expect(clippy::cast_precision_loss, reason = "at most five")]
   let across = more_wide.map_or_else(
      || (AVATAR - OVERLAP).mul_add(avatars as f32, OVERLAP),
      |more| (AVATAR - OVERLAP).mul_add(avatars as f32, more),
   );
   let around = across * (1.0 - SCALE) / 2.0;
   let mut line = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.margin[3], px(LEAD + around));
      s.length(s.at.margin[1], px(around));
      s.length(s.at.size[1], px(AVATAR));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.align_items, CENTER);
   });
   for (at, user) in row.users.iter().take(avatars).enumerate() {
      let last = at + 1 == avatars && more.is_none();
      let mut cell = gpui::raw_div()?;
      gpui::style_div(&mut cell, |s| {
         s.lengths(&s.at.size, px(side));
         s.float(s.at.flex_shrink, 0.0);
         if !last {
            s.length(s.at.margin[1], px(-OVERLAP * SCALE));
         }
      });
      let cut = if last { None } else { cut(&user.avatar) };
      let radius = if cut.is_some() { 0.0 } else { side / 2.0 };
      let source = cut.as_deref().unwrap_or(&user.avatar);
      if let Some(mut image) = gpui::image_sized(source, px(side), px(side), px(radius)) {
         gpui::push_any(&mut cell, &mut image);
      }
      if row.clickable
         && let Ok(user) = usize::try_from(user.id)
      {
         gpui::pointing(&mut cell);
         modal::listen_mouse_down(
            &mut cell,
            std::ptr::without_provenance_mut(user),
            &PRESS_VTBL,
         );
      }
      line = gpui::push_div(line, cell);
   }
   if let (Some(more), Some(wide)) = (more, more_wide) {
      let colors = Colors::now();
      let mut cell = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut cell, |s| {
         s.length(s.at.size[0], px(wide * SCALE));
         s.length(s.at.size[1], px(side));
         s.lengths(&s.at.corner_radii, px(side / 2.0));
         s.float(s.at.flex_shrink, 0.0);
         s.set(s.at.align_items, CENTER);
         s.set(s.at.justify_content, CENTER);
         s.solid_background(token("background-base-lowest", colors.border));
      });
      if row.clickable {
         modal::swallow_presses(&mut cell);
      }
      let text = popout::text_in(
         &more,
         12.0 * SCALE,
         600.0,
         token("text-default", colors.strong),
         false,
         |size| gpui_px(crate::headers::chrome_px(size)),
      )?;
      line = gpui::push_div(line, gpui::push_div(cell, text));
   }
   Some(line)
}

/// Opens the profile of the avatar pressed, which the reaction never hears of.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_BUBBLE
         || !modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      crate::open_profile(data.addr() as u64);
   });
}

/// An avatar with the next one's edge cut out: where its picture is drawn
/// from, and the picture. `None` while it is made, or when it cannot be.
type Cuts = HashMap<String, Option<(String, Vec<u8>)>>;

static CUTS: LazyLock<Mutex<Cuts>> = LazyLock::new(Mutex::default);

fn cuts() -> MutexGuard<'static, Cuts> {
   CUTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the cut form of `avatar` is drawn from, made on a thread the first
/// time.
fn cut(avatar: &str) -> Option<String> {
   static MAKE: LazyLock<Option<mpsc::Sender<String>>> = LazyLock::new(|| {
      let (tx, rx) = mpsc::channel::<String>();
      std::thread::Builder::new()
         .name("sunbird-avatars".to_owned())
         .spawn(move || {
            while let Ok(avatar) = rx.recv() {
               match make(&avatar) {
                  Ok(made) => {
                     cuts().insert(avatar, Some(made));
                     crate::accessories::invalidate_discord_windows();
                  },
                  Err(err) => log::warn!("reactions: an avatar stays whole: {err}"),
               }
            }
         })
         .ok()
         .map(|_| tx)
   });
   let mut cuts = cuts();
   if let Some(known) = cuts.get(avatar) {
      let (path, png) = known.as_ref()?;
      return if crate::icons::shows_picture(path) {
         Some(path.clone())
      } else {
         crate::icons::show_picture(png.clone())
      };
   }
   if cuts.len() >= MOST_CUT {
      cuts.clear();
   }
   cuts.insert(avatar.to_owned(), None);
   drop(cuts);
   if let Some(make) = MAKE.as_ref() {
      let _ = make.send(avatar.to_owned());
   }
   None
}

fn make(avatar: &str) -> Result<(String, Vec<u8>), String> {
   let bytes = phoenix_runtime::fetch::get(avatar).map_err(|err| err.to_string())?;
   let picture = decode::decode_for(&bytes, SIDE).map_err(|err| err.to_string())?;
   let frame = picture.frames.first().ok_or("no frame")?;
   let mut rgba = if (picture.width, picture.height) == (SIDE, SIDE) {
      frame.rgba.clone()
   } else {
      decode::downscale(&frame.rgba, picture.width, picture.height, SIDE, SIDE)
   };
   mask(&mut rgba, SIDE);
   let png = decode::encode_png(SIDE, SIDE, &rgba)?;
   let path = crate::icons::show_picture(png.clone()).ok_or("pictures are not hooked")?;
   Ok((path, png))
}

/// Keeps the circle of a square avatar `side` across, without the circle the
/// next avatar and the space around it take, with soft edges.
#[expect(clippy::cast_precision_loss, reason = "pixels of a small picture")]
fn mask(rgba: &mut [u8], side: u32) {
   const NEXT: f32 = 1.208_333_4;
   const NEXT_RADIUS: f32 = 0.541_666_7;
   let across = side as f32;
   let middle = across / 2.0;
   for (at, pixel) in rgba.chunks_exact_mut(4).enumerate() {
      let at = u32::try_from(at).unwrap_or(u32::MAX);
      let (x, y) = ((at % side) as f32 + 0.5, (at / side) as f32 + 0.5);
      let from = |center: f32| (x - center).hypot(y - middle);
      let own = (middle - from(middle) + 0.5).clamp(0.0, 1.0);
      let next = NEXT_RADIUS.mul_add(-across, from(NEXT * across)) + 0.5;
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a share of a byte"
      )]
      let alpha = (f32::from(pixel[3]) * own * next.clamp(0.0, 1.0)).round() as u8;
      pixel[3] = alpha;
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_the_reaction_itself_is_one() {
      let custom = b"reaction-1583262653936312490-1470190733901303859-n";
      assert_eq!(
         named(custom),
         Some((1_583_262_653_936_312_490, "1470190733901303859-n"))
      );
      assert_eq!(
         named("reaction-1583262653936312490-\u{1F44D}-n".as_bytes()),
         Some((1_583_262_653_936_312_490, "\u{1F44D}-n"))
      );
      for other in [
         &b"reaction-count-1583262653936312490-1"[..],
         b"reaction-bar-1583262653936312490",
         b"reaction-add-1583262653936312490",
         b"reaction-1583262653936312490-",
         b"reaction-1-2",
         b"super-reaction-toggle-1",
      ] {
         assert_eq!(named(other), None);
      }
   }

   #[test]
   fn five_show_and_a_sixth_makes_a_number() {
      assert_eq!(split(0), (0, 0));
      assert_eq!(split(5), (5, 0));
      assert_eq!(split(6), (4, 2));
      assert_eq!(split(100), (4, 96));
   }

   #[test]
   fn the_next_avatar_is_cut_out_on_the_right() {
      let mut rgba = vec![255; 48 * 48 * 4];
      mask(&mut rgba, 48);
      let alpha = |x: usize, y: usize| rgba[(y * 48 + x) * 4 + 3];
      assert_eq!(alpha(0, 0), 0, "the corner");
      assert_eq!(alpha(24, 24), 255, "the middle");
      assert_eq!(alpha(1, 24), 255, "the left edge");
      assert_eq!(alpha(47, 24), 0, "under the next");
      assert_eq!(alpha(30, 24), 255, "short of the next");
   }

   #[test]
   fn arguments_take_ids_as_text() {
      let set: Set = serde_json::from_str(
         r#"{"message":"15","reactions":[{"key":"a","users":[{"id":"7","avatar":"x"}]}]}"#,
      )
      .expect("valid");
      assert_eq!((set.message, set.clickable), (15, false));
      assert_eq!(set.reactions[0].users[0].id, 7);
      let forget: Forget = serde_json::from_str("{}").expect("valid");
      assert_eq!(forget.message, None);
      assert!(serde_json::from_str::<Forget>(r#"{"message":"x"}"#).is_err());
   }
}
