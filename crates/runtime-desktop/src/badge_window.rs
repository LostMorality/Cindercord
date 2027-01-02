//! The tier Discord's badge window shows of a badge: the `badge-shown` event
//! and the `show-badge-tier` operation of the `profile` surface.
//!
//! The window's view of one badge asks a function which tier that is, from
//! its own copy of the badge. While the view is built and a tier is picked,
//! the detour answers that one, the badge counts as owned, so its name and
//! rarity show, and the line under the name is the picker's. The grid of all
//! tiers is still made from what is really owned.
//!
//! A tile of the grid is a box named `badge-tier` with a hash beside it, so
//! the tiles are known by the order they are laid out in.

use std::{
   cell::RefCell,
   collections::HashMap,
   ffi::c_void,
   sync::{
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   Surface,
   SurfaceError,
};
use phoenix_sigs::locate::badge_window::BadgeWindow;

use crate::{
   gpui::SharedString,
   surfaces,
};

pub const SHOWN: &str = "badge-shown";
static WANTED: AtomicBool = AtomicBool::new(false);
/// The box Discord draws each tile of the grid in.
const TILE: &str = "badge-tier";
/// More tiers, and longer keys, than a badge has.
const MOST_TIERS: usize = 256;
const MOST_KEY: usize = 256;
/// The longest line under a badge's name, in bytes.
const MOST_TEXT: usize = 200;

type ViewFn = unsafe extern "C" fn(
   *mut c_void,
   *const c_void,
   *mut u8,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
) -> *mut c_void;
type ShownFn = unsafe extern "C" fn(*const u8) -> *const u8;
type StatusFn =
   unsafe extern "C" fn(*mut SharedString, *const u8, usize, usize) -> *mut SharedString;
type GridFn = unsafe extern "C" fn(*mut c_void, *mut u8, usize, usize) -> *mut c_void;

static FOUND: OnceLock<BadgeWindow> = OnceLock::new();
static VIEW: OnceLock<ViewFn> = OnceLock::new();
static TIER: OnceLock<ShownFn> = OnceLock::new();
static STATUS: OnceLock<StatusFn> = OnceLock::new();
static GRID: OnceLock<GridFn> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
struct Tier {
   key:   String,
   owned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Pick {
   key:  String,
   /// The line under the badge's name, Discord's own without one.
   text: Option<String>,
}

/// The badge window as it was last built.
#[derive(Default)]
struct Window {
   /// Discord's view, which a window opened anew has another of.
   view:  usize,
   tiers: Vec<Tier>,
   /// The hashes of the grid's tiles, in its order.
   tiles: Vec<u64>,
   /// The tier picked of each badge, by the key of its first tier.
   picks: HashMap<String, Pick>,
   about: About,
}

/// What else the listeners hear of the badge on screen.
#[derive(Default)]
struct About {
   /// The key of the tier Discord itself shows.
   shows:  Option<String>,
   owned:  bool,
   others: bool,
}

impl Window {
   /// Notes that `view` shows the badge with `tiers`, and answers whether that
   /// is news.
   fn show(&mut self, view: usize, tiers: Vec<Tier>) -> bool {
      if self.view != view {
         self.view = view;
         self.picks.clear();
      } else if self.tiers == tiers {
         return false;
      }
      self.tiers = tiers;
      self.tiles.clear();
      true
   }

   fn pick(&self) -> Option<&Pick> {
      self.picks.get(&self.tiers.first()?.key)
   }

   /// Notes a tile of the grid, and answers whether it was the last one
   /// missing.
   fn laid(&mut self, tile: u64) -> bool {
      if self.tiles.len() == self.tiers.len() || self.tiles.contains(&tile) {
         return false;
      }
      self.tiles.push(tile);
      self.tiles.len() == self.tiers.len()
   }

   fn at(&self, tile: u64) -> Option<&Tier> {
      let at = self.tiles.iter().position(|known| *known == tile)?;
      self.tiers.get(at)
   }

   /// Shows the tier `key`, which the badge on screen has to have.
   fn choose(&mut self, key: &str, text: Option<String>) -> Option<Tier> {
      let tier = self.tiers.iter().find(|tier| tier.key == key)?.clone();
      let pick = Pick {
         key: tier.key.clone(),
         text,
      };
      self.picks.insert(self.tiers.first()?.key.clone(), pick);
      Some(tier)
   }

   /// Back to the tier Discord shows itself.
   fn leave(&mut self) {
      if let Some(first) = self.tiers.first() {
         self.picks.remove(&first.key);
      }
   }
}

static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

fn window() -> MutexGuard<'static, Option<Window>> {
   WINDOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the view being built shows instead of Discord's own choice.
struct Building {
   pick:  Pick,
   /// The badge it is of. On another one's, the grid is made from yours.
   badge: usize,
   /// Whether the badge is really owned.
   real:  bool,
}

thread_local! {
   static BUILDING: RefCell<Option<Building>> = const { RefCell::new(None) };
}

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::BADGE_WINDOW.get(ix) {
      Ok(found) => found,
      Err(err) => return log::warn!("badge window: {err}"),
   };
   // The parts go in before the view, whose detour is what makes them differ.
   // SAFETY: runs before Discord's threads, and each detour has the ABI the
   // locator checked.
   unsafe {
      let Some(tier) =
         crate::hook::<ShownFn>(image, found.shown, shown as *const () as usize, "badge tier")
      else {
         return;
      };
      let _ = TIER.set(tier);
      let Some(line) =
         crate::hook::<StatusFn>(image, found.status, status as *const () as usize, "badge line")
      else {
         return;
      };
      let _ = STATUS.set(line);
      let Some(tiles) =
         crate::hook::<GridFn>(image, found.grid, grid as *const () as usize, "badge tiers")
      else {
         return;
      };
      let _ = GRID.set(tiles);
      let _ = FOUND.set(found);
      if let Some(whole) =
         crate::hook::<ViewFn>(image, found.view, view as *const () as usize, "badge window")
      {
         let _ = VIEW.set(whole);
      }
   }
}

/// Whether the badge window's tiers can be picked in this build.
pub fn hooked() -> bool {
   VIEW.get().is_some()
}

/// The tiers of `badge`, `None` when they don't read as such.
///
/// # Safety
/// `badge` is a live `Badge`.
unsafe fn tiers(found: &BadgeWindow, badge: *const u8) -> Option<Vec<Tier>> {
   // SAFETY: the caller's badge, at the offsets the locator read from
   // Discord's own code for it.
   unsafe {
      let at = badge.add(found.tiers[0]).cast::<*const u8>().read_unaligned();
      let count = badge.add(found.tiers[1]).cast::<usize>().read_unaligned();
      if count > MOST_TIERS || at.is_null() {
         return None;
      }
      (0..count)
         .map(|index| {
            let tier = at.add(index * found.tier);
            let key = tier.add(found.key[0]).cast::<*const u8>().read_unaligned();
            let len = tier.add(found.key[1]).cast::<usize>().read_unaligned();
            if len > MOST_KEY || key.is_null() {
               return None;
            }
            let key = std::slice::from_raw_parts(key, len);
            Some(Tier {
               key:   std::str::from_utf8(key).ok()?.to_owned(),
               owned: tier.add(found.got).read() != 0,
            })
         })
         .collect()
   }
}

/// Notes the badge that is about to be shown, and answers the tier picked of
/// it.
///
/// # Safety
/// As [`tiers`].
unsafe fn built(found: &BadgeWindow, at: usize, badge: *const u8) -> Option<Building> {
   // SAFETY: the caller's badge, whose name is an `Option<String>` with the
   // niche in its capacity, as the locator saw it compared.
   let (tiers, shows, real, others) = unsafe {
      let first = badge.add(found.tiers[0]).cast::<usize>().read_unaligned();
      (
         tiers(found, badge)?,
         TIER.wait()(badge).addr().checked_sub(first),
         badge.add(found.owned).read() != 0,
         badge.add(found.whose).cast::<usize>().read_unaligned() != usize::MAX,
      )
   };
   let shows = shows
      .and_then(|past| tiers.get(past / found.tier))
      .map(|tier| tier.key.clone());
   let mut held = window();
   let window = held.get_or_insert_default();
   window.about = About {
      shows,
      owned: real,
      others,
   };
   let news = window.show(at, tiers).then(|| payload(window));
   let pick = window.pick().cloned();
   drop(held);
   if let Some(news) = news
      && surfaces::any(Surface::Profile, SHOWN)
   {
      surfaces::emit(Surface::Profile, SHOWN, &news);
   }
   Some(Building {
      pick: pick?,
      badge: badge.addr(),
      real,
   })
}

fn payload(window: &Window) -> String {
   let tiers = window
      .tiers
      .iter()
      .map(|tier| serde_json::json!({ "key": tier.key, "owned": tier.owned }))
      .collect::<Vec<_>>();
   let tiles = if window.tiles.len() == window.tiers.len() {
      window.tiles.iter().map(u64::to_string).collect()
   } else {
      Vec::new()
   };
   serde_json::json!({
      "tiers": tiers,
      "tiles": tiles,
      "shows": window.about.shows,
      "picked": window.pick().map(|pick| &pick.key),
      "owned": window.about.owned,
      "own": !window.about.others,
   })
   .to_string()
}

unsafe extern "C" fn view(
   out: *mut c_void,
   at: *const c_void,
   badge: *mut u8,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
   a8: usize,
   a9: usize,
   a10: usize,
   a11: usize,
) -> *mut c_void {
   let found = FOUND.wait();
   let wanted = surfaces::any(Surface::Profile, SHOWN);
   let building = wanted
      .then(|| {
         // SAFETY: Discord hands the view a live badge of its own.
         std::panic::catch_unwind(|| unsafe { built(found, at.addr(), badge) })
            .ok()
            .flatten()
      })
      .flatten();
   if building.is_some() {
      // SAFETY: the view owns this copy of the badge, and the field is a bool.
      unsafe { badge.add(found.owned).write(1) };
   }
   BUILDING.set(building);
   // SAFETY: forwards all arguments to Discord's function.
   let out = unsafe { VIEW.wait()(out, at, badge, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
   BUILDING.set(None);
   out
}

unsafe extern "C" fn shown(badge: *const u8) -> *const u8 {
   let picked = BUILDING.with_borrow(|building| {
      let key = building.as_ref()?.pick.key.as_bytes();
      let found = FOUND.get()?;
      if badge.is_null() {
         return None;
      }
      // SAFETY: Discord passes a live badge, whose tiers `built` could read.
      unsafe {
         let at = badge.add(found.tiers[0]).cast::<*const u8>().read_unaligned();
         let count = badge.add(found.tiers[1]).cast::<usize>().read_unaligned();
         if count > MOST_TIERS || at.is_null() {
            return None;
         }
         (0..count).map(|index| at.add(index * found.tier)).find(|tier| {
            let start = tier.add(found.key[0]).cast::<*const u8>().read_unaligned();
            let len = tier.add(found.key[1]).cast::<usize>().read_unaligned();
            len == key.len()
               && !start.is_null()
               && std::slice::from_raw_parts(start, len) == key
         })
      }
   });
   // SAFETY: forwards the argument to Discord's function.
   picked.unwrap_or_else(|| unsafe { TIER.wait()(badge) })
}

unsafe extern "C" fn status(
   out: *mut SharedString,
   badge: *const u8,
   a2: usize,
   a3: usize,
) -> *mut SharedString {
   let text = BUILDING.with_borrow(|building| building.as_ref()?.pick.text.clone());
   let Some(text) = text else {
      // SAFETY: forwards all arguments to Discord's function.
      return unsafe { STATUS.wait()(out, badge, a2, a3) };
   };
   // SAFETY: `out` is the slot Discord's function would write its text to.
   unsafe { out.write(SharedString::from_str(&text)) };
   out
}

unsafe extern "C" fn grid(out: *mut c_void, badge: *mut u8, a2: usize, a3: usize) -> *mut c_void {
   let real = BUILDING.with_borrow(|building| {
      building
         .as_ref()
         .filter(|building| building.badge == badge.addr())
         .map(|building| building.real)
   });
   let owned = real.zip(FOUND.get()).map(|(real, found)| {
      // SAFETY: the badge `view` marked, which this thread is alone with.
      let owned = unsafe { badge.add(found.owned) };
      unsafe { owned.write(u8::from(real)) };
      owned
   });
   // SAFETY: forwards all arguments to Discord's function.
   let out = unsafe { GRID.wait()(out, badge, a2, a3) };
   if let Some(owned) = owned {
      // SAFETY: as above, back to what `view` made of it.
      unsafe { owned.write(1) };
   }
   out
}

/// Whether a plugin hears of the window, whose tiles are then followed.
pub fn wanted() -> bool {
   WANTED.load(Ordering::Acquire)
}

/// Hears that the box `name` is laid out, with `ids` beside its name and those
/// around it.
pub fn laid(name: &str, ids: &[u64]) {
   if name == TILE
      && hooked()
      && let Some(tile) = ids.last()
   {
      let news = window()
         .as_mut()
         .and_then(|window| window.laid(*tile).then(|| payload(window)));
      if let Some(news) = news {
         surfaces::emit(Surface::Profile, SHOWN, &news);
      }
   }
}

/// Whether the box `name` is a tile, whose hash is no id of Discord's.
pub fn is_tile(name: &[u8]) -> bool {
   name == TILE.as_bytes()
}

pub fn listened() -> Result<(), SurfaceError> {
   if !hooked() {
      return Err(surfaces::unhooked(Surface::Profile, SHOWN));
   }
   follow(true);
   Ok(())
}

/// Has the tiles followed from now on, or no more.
fn follow(on: bool) {
   if WANTED.swap(on, Ordering::AcqRel) != on {
      // The hook that lays them out goes in, and out, at the next flush.
      crate::mana_theme::request_apply();
   }
   crate::accessories::invalidate_discord_windows();
}

/// With the last listener gone, the window shows its own tiers again.
pub fn unlistened() {
   if surfaces::any(Surface::Profile, SHOWN) {
      return;
   }
   *window() = None;
   follow(false);
}

/// `show-badge-tier`.
pub fn call(args: &str) -> Result<String, SurfaceError> {
   #[derive(serde::Deserialize)]
   #[serde(deny_unknown_fields)]
   struct Args {
      tile: Option<String>,
      key:  Option<String>,
      text: Option<String>,
   }

   if !hooked() {
      return Err(surfaces::unhooked(Surface::Profile, "show-badge-tier"));
   }
   let args = serde_json::from_str::<Args>(args).map_err(|_| SurfaceError::Invalid)?;
   if args.text.as_ref().is_some_and(|text| text.len() > MOST_TEXT) {
      return Err(SurfaceError::Invalid);
   }
   let mut held = window();
   let window = held.as_mut().ok_or(SurfaceError::Failed)?;
   match (args.tile, args.key) {
      (Some(tile), None) => {
         let tile = tile.parse().map_err(|_| SurfaceError::Invalid)?;
         let tier = window.at(tile).ok_or(SurfaceError::Failed)?;
         return Ok(serde_json::json!({ "key": tier.key, "owned": tier.owned }).to_string());
      },
      (None, Some(key)) => {
         window.choose(&key, args.text).ok_or(SurfaceError::Failed)?;
      },
      (None, None) => window.leave(),
      (Some(_), Some(_)) => return Err(SurfaceError::Invalid),
   }
   drop(held);
   crate::accessories::invalidate_discord_windows();
   Ok("null".to_owned())
}

#[cfg(test)]
mod tests {
   use super::*;

   fn tier(key: &str, owned: bool) -> Tier {
      Tier {
         key: key.to_owned(),
         owned,
      }
   }

   #[test]
   fn a_tile_is_the_tier_at_its_place() {
      let mut window = Window::default();
      assert!(window.show(1, vec![tier("a", true), tier("b", false)]));
      assert!(payload(&window).contains(r#""tiles":[]"#));
      assert_eq!([70, 71, 70, 72].map(|tile| window.laid(tile)), [false, true, false, false]);
      assert!(payload(&window).contains(r#""tiles":["70","71"]"#));
      assert_eq!(window.at(70), Some(&tier("a", true)));
      assert_eq!(window.at(71), Some(&tier("b", false)));
      assert_eq!(window.at(72), None);
      assert!(!window.show(1, vec![tier("a", true), tier("b", false)]));
      assert!(window.show(1, vec![tier("c", true)]));
      assert_eq!(window.at(70), None);
   }

   #[test]
   fn a_pick_lasts_until_the_window_is_another() {
      let mut window = Window::default();
      let both = || vec![tier("a", true), tier("b", false)];
      window.show(1, both());
      assert_eq!(window.choose("z", None), None);
      assert!(window.choose("b", Some("Needs 6 months".to_owned())).is_some());
      window.show(1, vec![tier("c", true)]);
      assert_eq!(window.pick(), None);
      window.show(1, both());
      assert_eq!(window.pick().map(|pick| pick.key.as_str()), Some("b"));
      window.leave();
      assert_eq!(window.pick(), None);
      window.choose("b", None);
      window.show(2, both());
      assert_eq!(window.pick(), None);
   }

   #[test]
   fn a_badge_is_read_at_the_located_places() {
      let found = BadgeWindow {
         view:   0,
         shown:  0,
         status: 0,
         grid:   0,
         tiers:  [0, 8],
         owned:  16,
         whose:  24,
         tier:   24,
         key:    [0, 8],
         got:    16,
      };
      let keys = ["one", "two"];
      let list = [
         [keys[0].as_ptr().addr(), 3, 1],
         [keys[1].as_ptr().addr(), 3, 0],
      ];
      let badge = [list.as_ptr().addr(), 2, 0, usize::MAX];
      // SAFETY: `badge` and what it points at live through the call.
      let read = unsafe { tiers(&found, badge.as_ptr().cast()) };
      assert_eq!(read, Some(vec![tier("one", true), tier("two", false)]));
      assert_eq!(
         payload(&Window {
            tiers: read.unwrap(),
            ..Window::default()
         }),
         r#"{"own":true,"owned":false,"picked":null,"shows":null,"tiers":[{"key":"one","owned":true},{"key":"two","owned":false}],"tiles":[]}"#
      );
   }
}
