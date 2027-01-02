//! Pictures and colors of plugins' own where Discord takes a Mana icon's
//! number, as every menu row does.
//!
//! The numbers index a static table Discord reaches through one slice, whose
//! length it checks ([`phoenix_sigs::locate::icon_table`]). The first plugin
//! icon has that slice hold a longer copy, whose spare entries the plugins'
//! SVGs then fill. A number stays valid until Discord exits, since a menu may
//! still hold it, so the copy stays too: without plugins nothing asks for the
//! entries past Discord's own.
//!
//! What an entry can't say, a label's color and a picture by URL, the hook on
//! the function that draws a menu row adds for the numbers that stand for one
//! ([`phoenix_sigs::locate::menu_row`]). A row with a slider is told by its
//! number too ([`crate::menu_sliders`]).

use std::{
   collections::HashMap,
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::IconSpec;
use phoenix_sigs::locate::{
   icon_table::{
      IconTable,
      LAYERS,
      NAME,
      VIEW,
   },
   menu_row::MenuRow,
};

use crate::{
   gpui::{
      self,
      SharedString,
   },
   os::{
      DesktopOs as _,
      Os,
   },
};

/// Entries past Discord's own, one per icon and color a plugin shows.
const SPARE: usize = 2048;
/// The number of a row without an icon.
const NO_ICON: u16 = u16::MAX;
/// The longest picture address a row keeps.
const URL_MAX: usize = 512;
/// What an icon that is an emoji's picture starts with, the emoji after it.
pub const EMOJI: &str = "emoji:";
/// How wide an emoji's picture is drawn, for a row's icon on a large screen.
const EMOJI_SIDE: u32 = 72;
/// Emojis drawn at most, as each picture stays.
const EMOJI_MAX: usize = 256;
/// How long the rows' own drawing gets to ask for an emoji's picture.
const EMOJI_WAIT: Duration = Duration::from_secs(1);
/// What an entry draws whose row shows a picture or only a color.
const BLANK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"></svg>"#;

/// What an icon number past Discord's own stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Base {
   Nothing,
   Mana(u16),
   /// An SVG by its [`crate::icons::register`] path.
   Svg(&'static str),
   /// A picture by its address.
   Picture(&'static str),
}

/// An icon in its own color, `0xRRGGBB`, on a row whose label has another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Look {
   base:   Base,
   tint:   Option<u32>,
   label:  Option<u32>,
   /// The place [`crate::menu_sliders`] keeps the row's slider at.
   slider: Option<u8>,
   /// A second SVG over the first and its color, `0xRRGGBB`, the row's without
   /// one.
   over:   Option<(&'static str, Option<u32>)>,
   /// Whether the radio button at the row's end is on, when it has one.
   radio:  Option<bool>,
}

impl Look {
   const PLAIN: Self = Self {
      base:   Base::Nothing,
      tint:   None,
      label:  None,
      slider: None,
      over:   None,
      radio:  None,
   };
}

impl Look {
   /// Whether the row's own drawing has a part in it.
   const fn on_row(self) -> bool {
      self.label.is_some()
         || self.slider.is_some()
         || self.radio.is_some()
         || matches!(self.base, Base::Nothing | Base::Picture(_))
   }
}

/// The longer copy of Discord's table.
struct Longer {
   /// The entries' address, from a buffer never freed.
   entries: usize,
   /// Entries filled so far.
   filled:  usize,
   ids:     HashMap<Look, u16>,
}

/// `fn(refs, element) -> element`.
type DrawRowFn = unsafe extern "C" fn(*mut usize, usize, usize, usize) -> usize;

static TABLE: OnceLock<IconTable> = OnceLock::new();
static LONGER: Mutex<Option<Longer>> = Mutex::new(None);
/// Whether the table could not be made longer.
static FIXED: AtomicBool = AtomicBool::new(false);
/// The looks [`draw_row_detour`] has a part in, by number.
static ON_ROW: RwLock<Vec<(u16, Look)>> = RwLock::new(Vec::new());
static ROW: OnceLock<(MenuRow, DrawRowFn)> = OnceLock::new();

/// `fn(&mut Formatter, names, len, start) -> bool`, one register each.
type PrintNameFn = unsafe extern "C" fn(*mut c_void, *const u8, usize, usize) -> bool;
static PRINT_NAME: OnceLock<PrintNameFn> = OnceLock::new();

/// Finds the icon table, which only grows once a plugin has an icon, and has
/// the one lookup past its slice read the slice too.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let table = match crate::located::ICON_TABLE.get(ix) {
      Ok(table) => table,
      Err(err) => {
         log::warn!("menu icons: {err}, plugins' own icons are left out of menus");
         return;
      },
   };
   if let Err(err) = guard_names(image, ix) {
      log::warn!("menu icons: {err}, plugins' own icons are left out of menus");
      return;
   }
   // SAFETY: runs from `prepare` before Discord threads execute, and the slice
   // still holds the address the instructions had in them.
   if let Err(err) = unsafe { image.write_code(table.direct.at, &table.direct.code) } {
      log::warn!("menu icons: {err}, plugins' own icons are left out of menus");
      return;
   }
   let _ = TABLE.set(table);
}

/// Hooks what prints an icon's name, which a menu does with every row's and
/// which panics on most numbers past Discord's own.
fn guard_names(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Result<(), String> {
   let Some(printer) = crate::located::ICON_NAME_PRINTER.get(ix)? else {
      return Ok(());
   };
   // SAFETY: runs from `prepare` before Discord threads execute, and the
   // detour forwards the function's four arguments.
   let orig = unsafe {
      crate::hook::<PrintNameFn>(
         image,
         printer,
         print_name_detour as *const () as usize,
         "menu icons: hook failed",
      )
   }
   .ok_or("the printing of icon names is not hooked")?;
   let _ = PRINT_NAME.set(orig);
   Ok(())
}

/// Prints the name at `start` of `names`, the first for a number that has
/// none.
unsafe extern "C" fn print_name_detour(
   formatter: *mut c_void,
   names: *const u8,
   len: usize,
   start: usize,
) -> bool {
   let Some(orig) = PRINT_NAME.get() else {
      return false;
   };
   if start >= len {
      static TOLD: std::sync::Once = std::sync::Once::new();
      TOLD.call_once(|| log::debug!("menu icons: a plugin's icon has no name to print"));
   }
   // SAFETY: forwards the caller's arguments, with a start inside its text.
   unsafe { orig(formatter, names, len, start_in(len, start)) }
}

const fn start_in(len: usize, start: usize) -> usize {
   if start < len { start } else { 0 }
}

/// Hooks the drawing of menu rows, for their colors and pictures.
pub fn install_rows(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let row = match crate::located::MENU_ROW.get(ix) {
      Ok(row) => row,
      Err(err) => {
         log::warn!("menu row colors: {err}, rows keep Discord's color and show no pictures");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute, and the
   // detour forwards the function's two arguments.
   if let Some(orig) = unsafe {
      crate::hook::<DrawRowFn>(
         image,
         row.draw,
         draw_row_detour as *const () as usize,
         "menu row colors: hook failed",
      )
   } {
      let _ = ROW.set((row, orig));
      log::info!("menu row colors: hooked the row drawing @ {:#x}", row.draw);
   }
}

/// `icon` as the menus keep it: a Mana name, an SVG's source or a picture's
/// address.
pub fn text(icon: Option<&IconSpec>) -> Option<String> {
   match icon? {
      IconSpec::Mana(text) | IconSpec::Svg(text) | IconSpec::Url(text) => Some(text.clone()),
   }
}

/// The icon [`text`] wrote as `icon`.
pub fn spec(icon: Option<&str>) -> Option<IconSpec> {
   let icon = icon?;
   let text = icon.to_owned();
   Some(if is_picture(icon) {
      IconSpec::Url(text)
   } else if icon.trim_start().starts_with('<') {
      IconSpec::Svg(text)
   } else {
      IconSpec::Mana(text)
   })
}

/// Whether `icon` is a picture's address.
pub fn is_picture(icon: &str) -> bool {
   icon.starts_with("https://") || icon.starts_with("http://")
}

/// The number `icon` has when it is no Mana name: `Some(None)` for one this
/// build can't draw.
#[expect(
   clippy::option_option,
   reason = "outer None: a Mana name; inner None: nothing to draw"
)]
pub fn own(icon: &str) -> Option<Option<u16>> {
   if let Some(name) = icon.strip_prefix(EMOJI) {
      return Some(emoji(name));
   }
   if icon.contains("<svg") {
      Some(svg(icon))
   } else if is_picture(icon) {
      Some(picture(icon))
   } else {
      None
   }
}

/// The number that draws `svg`, in its own color when it has one.
fn svg(svg: &str) -> Option<u16> {
   // Without a color of its own no layer can go over another.
   if TABLE.get()?.color_tag.is_some()
      && let Some(((lower, tint), (upper, color))) = crate::icons::stacked(svg)
      && let Some(base) = crate::icons::register(&lower)
      && let Some(over) = crate::icons::register(&upper)
   {
      return number(Look {
         base: Base::Svg(base),
         tint: tint.map(|color| color & 0xFF_FFFF),
         over: Some((over, color.map(|color| color & 0xFF_FFFF))),
         ..Look::PLAIN
      });
   }
   let path = crate::icons::register(svg)?;
   number(Look {
      base: Base::Svg(path),
      tint: crate::icons::fill(svg).map(|color| color & 0xFF_FFFF),
      ..Look::PLAIN
   })
}

/// The number whose row shows the picture at `url`.
fn picture(url: &str) -> Option<u16> {
   ROW.get()?.0.picture?;
   if url.len() > URL_MAX || !url.starts_with("https://") {
      return None;
   }
   number(Look {
      base: Base::Picture(kept(url, full())?),
      ..Look::PLAIN
   })
}

/// An emoji's picture: being drawn, one no font here has, or its PNG and the
/// path the client draws it from.
enum Emoji {
   Drawing,
   Missing,
   Drawn { path: &'static str, png: Vec<u8> },
}

static EMOJIS: Mutex<Option<HashMap<String, Emoji>>> = Mutex::new(None);
/// When a row first showed an emoji's picture, and whether the client then
/// asked for it. One that never does shows no pictures of ours.
static EMOJI_SHOWN: OnceLock<Instant> = OnceLock::new();
static EMOJI_ASKED: AtomicBool = AtomicBool::new(false);

/// The client asked for the picture at `path`, one of [`EMOJIS`] perhaps.
pub fn picture_asked(path: &str) {
   if !EMOJI_ASKED.load(Ordering::Relaxed)
      && EMOJIS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .is_some_and(|emojis| {
            emojis
               .values()
               .any(|emoji| matches!(emoji, Emoji::Drawn { path: known, .. } if *known == path))
         })
   {
      EMOJI_ASKED.store(true, Ordering::Relaxed);
   }
}

/// Whether the rows' drawing is known to have left our pictures out.
fn emojis_fail() -> bool {
   !EMOJI_ASKED.load(Ordering::Relaxed)
      && EMOJI_SHOWN
         .get()
         .is_some_and(|shown| shown.elapsed() > EMOJI_WAIT)
}

/// `label` and `icon` as a row shows them: an emoji without a picture (yet)
/// goes before the label instead.
pub fn or_in_label(label: &str, icon: Option<&str>) -> (String, Option<String>) {
   let Some(emoji) = icon.and_then(|icon| icon.strip_prefix(EMOJI)) else {
      return (label.to_owned(), icon.map(str::to_owned));
   };
   if emoji_path(emoji).is_some() {
      return (label.to_owned(), icon.map(str::to_owned));
   }
   (format!("{emoji} {label}").trim().to_owned(), None)
}

/// The path of `emoji`'s picture. The first ask draws it on another thread,
/// as that reads the system's fonts.
fn emoji_path(emoji: &str) -> Option<&'static str> {
   ROW.get()?.0.picture?;
   if emoji.is_empty() || emoji.len() > 64 || !crate::icons::ready() || emojis_fail() {
      return None;
   }
   let mut held = EMOJIS.lock().unwrap_or_else(PoisonError::into_inner);
   let emojis = held.get_or_insert_default();
   match emojis.get(emoji) {
      Some(Emoji::Drawn { path, png }) => {
         if !crate::icons::shows_picture(path) {
            crate::icons::show_picture(png.clone())?;
         }
         return Some(path);
      },
      Some(Emoji::Drawing | Emoji::Missing) => return None,
      None if emojis.len() >= EMOJI_MAX => return None,
      None => {},
   }
   emojis.insert(emoji.to_owned(), Emoji::Drawing);
   drop(held);
   let name = emoji.to_owned();
   let spawned = std::thread::Builder::new()
      .name("sunbird-emoji".to_owned())
      .spawn(move || {
         let drawn = phoenix_themes::decode::draw_emoji(&name, EMOJI_SIDE)
            .inspect_err(|err| log::warn!("menu rows: no picture of an emoji: {err}"))
            .ok()
            .and_then(|drawn| {
               Some(Emoji::Drawn {
                  path: gpui::intern_str(&crate::icons::show_picture(drawn.png.clone())?),
                  png:  drawn.png,
               })
            });
         EMOJIS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_default()
            .insert(name, drawn.unwrap_or(Emoji::Missing));
      });
   if let Err(err) = spawned {
      log::warn!("menu rows: no thread for an emoji: {err}");
   }
   None
}

/// The number whose row shows `emoji`'s picture.
fn emoji(emoji: &str) -> Option<u16> {
   let path = emoji_path(emoji)?;
   let number = number(Look {
      base: Base::Picture(path),
      ..Look::PLAIN
   });
   if number.is_some() {
      let _ = EMOJI_SHOWN.set(Instant::now());
   }
   number
}

/// `url` for as long as the client runs. Kept strings are never freed, so a
/// `full` table keeps no new one.
fn kept(url: &str, full: bool) -> Option<&'static str> {
   if full {
      gpui::interned_str(url)
   } else {
      Some(gpui::intern_str(url))
   }
}

/// Whether no new look gets a number.
fn full() -> bool {
   let held = LONGER.lock().unwrap_or_else(PoisonError::into_inner);
   held.as_ref().map_or_else(
      || TABLE.get().is_none() || FIXED.load(Ordering::Relaxed),
      |longer| TABLE.get().is_none_or(|table| longer.filled >= table.len + SPARE),
   )
}

/// The look `icon` is the number of, when it is one of the plugins'.
fn look_of(icon: u16) -> Option<Look> {
   LONGER
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()?
      .ids
      .iter()
      .find_map(|(look, &id)| (id == icon).then_some(*look))
}

/// Whether the drawing of menu rows is hooked.
pub fn draws_rows() -> bool {
   ROW.get().is_some()
}

/// The number for `icon` on the row whose slider is at `slider`.
pub fn sliding(icon: Option<u16>, slider: u8) -> Option<u16> {
   ROW.get()?;
   number(Look {
      slider: Some(slider),
      ..drawn(icon)
   })
}

/// The number for `icon` on a row that ends in a radio button.
pub fn radio(icon: Option<u16>, on: bool) -> Option<u16> {
   ROW.get()?;
   number(Look {
      radio: Some(on),
      ..drawn(icon)
   })
}

/// What `icon` draws, one of Discord's own or the plugins'.
fn drawn(icon: Option<u16>) -> Look {
   icon.map_or(Look::PLAIN, |icon| {
      look_of(icon).unwrap_or(Look {
         base: Base::Mana(icon),
         ..Look::PLAIN
      })
   })
}

/// The number for `icon` and its row's label in `color`, `0xRRGGBB`.
pub fn colored(icon: Option<u16>, color: u32) -> Option<u16> {
   let color = color & 0xFF_FFFF;
   let label = ROW.get().map(|_| color);
   let look = match (icon.and_then(look_of), icon) {
      (Some(look), _) => {
         Look {
            tint: look.tint.or(Some(color)),
            label,
            ..look
         }
      },
      (None, Some(icon)) => {
         Look {
            base: Base::Mana(icon),
            tint: Some(color),
            label,
            ..Look::PLAIN
         }
      },
      (None, None) => {
         Look {
            label: Some(label?),
            ..Look::PLAIN
         }
      },
   };
   number(look).or(icon)
}

/// `look`'s number, for which an entry is filled the first time.
fn number(look: Look) -> Option<u16> {
   let table = TABLE.get()?;
   let mut held = LONGER.lock().unwrap_or_else(PoisonError::into_inner);
   if held.is_none() {
      // An open menu asks every frame, so a table that can't grow is tried
      // once.
      if FIXED.load(Ordering::Relaxed) {
         return None;
      }
      *held = lengthen(table);
      FIXED.store(held.is_none(), Ordering::Relaxed);
   }
   let longer = held.as_mut()?;
   if let Some(&id) = longer.ids.get(&look) {
      return Some(id);
   }
   if longer.filled >= table.len + SPARE {
      return None;
   }
   let id = u16::try_from(longer.filled)
      .ok()
      .filter(|&id| id != NO_ICON)?;
   let path = match look.base {
      Base::Mana(_) => None,
      Base::Svg(path) => Some(path),
      Base::Nothing | Base::Picture(_) => Some(crate::icons::register(BLANK)?),
   };
   let from = match look.base {
      Base::Mana(icon) if usize::from(icon) < table.len => usize::from(icon),
      Base::Mana(_) => return None,
      _ => plain_entry(table, longer.entries)?,
   };
   // SAFETY: `from` is one of Discord's own entries and `filled` a spare one
   // of the same buffer, which no number handed out names yet.
   unsafe { fill(table, longer.entries, from, longer.filled, path, look.tint, look.over) };
   if look.on_row() {
      ON_ROW
         .write()
         .unwrap_or_else(PoisonError::into_inner)
         .push((id, look));
   }
   longer.filled += 1;
   longer.ids.insert(look, id);
   drop(held);
   Some(id)
}

/// Has Discord's slice hold a copy of the table with [`SPARE`] more entries.
fn lengthen(table: &IconTable) -> Option<Longer> {
   let at = |address: usize| std::ptr::with_exposed_provenance::<usize>(address);
   // SAFETY: `sigs` found the slice in Discord's image, which stays mapped.
   let [ptr, len] = unsafe { at(table.slice).cast::<[usize; 2]>().read() };
   let Some(old) = (len == table.len)
      .then(|| read_words(ptr, len.checked_mul(table.entry)?))
      .flatten()
   else {
      log::warn!("menu icons: the icon table changed since it was found");
      return None;
   };
   let mut copy = Vec::with_capacity((table.len + SPARE) * table.entry / 8);
   copy.extend_from_slice(&old);
   // A spare entry reads as the first icon until it is filled.
   for _ in 0..SPARE {
      copy.extend_from_slice(&old[..table.entry / 8]);
   }
   let entries = Box::leak(copy.into_boxed_slice())
      .as_mut_ptr()
      .expose_provenance();
   // SAFETY: both are aligned data of the image. The longer copy goes in before
   // its length, so a read in between sees the entries it knew.
   let grown = unsafe {
      phoenix_hook::image::swap_words(&[
         (table.slice, entries),
         (table.slice + 8, table.len + SPARE),
      ])
   };
   if let Err(err) = grown {
      log::warn!("menu icons: the icon table stays Discord's: {err}");
      return None;
   }
   Some(Longer {
      entries,
      filled: table.len,
      ids: HashMap::new(),
   })
}

/// The `bytes` at `ptr` as words, `None` where not all of them can be read.
fn read_words(ptr: usize, bytes: usize) -> Option<Vec<u64>> {
   if ptr == 0 || !ptr.is_multiple_of(8) || !bytes.is_multiple_of(8) {
      return None;
   }
   let read = Os::read_memory(ptr, bytes).filter(|read| read.len() == bytes)?;
   Some(read.as_chunks().0.iter().copied().map(u64::from_ne_bytes).collect())
}

/// An entry of Discord's of one layer in the row's own color, to copy for an
/// SVG.
fn plain_entry(table: &IconTable, entries: usize) -> Option<usize> {
   let word = |at: usize| {
      // SAFETY: `sigs` read every entry and its layers at these offsets.
      unsafe { std::ptr::with_exposed_provenance::<usize>(at).read() }
   };
   (0..table.len).find(|id| {
      let entry = entries + id * table.entry;
      let layers = word(entry + LAYERS);
      word(entry + LAYERS + 8) == 1
         && word(layers) << 32 == 0
         && (table.view + 8..table.entry)
            .step_by(8)
            .all(|at| word(entry + at) == 0)
   })
}

/// Writes entry `to` as entry `from`, with one layer of `path` when there is
/// one, its main layers in `tint`, and `over` with its color on top.
///
/// # Safety
///
/// `entries` is the longer copy, `from` one of Discord's entries, and `to` one
/// nobody reads yet.
unsafe fn fill(
   table: &IconTable,
   entries: usize,
   from: usize,
   to: usize,
   path: Option<&'static str>,
   tint: Option<u32>,
   over: Option<(&'static str, Option<u32>)>,
) {
   let words = |id: usize| std::ptr::with_exposed_provenance_mut::<u64>(entries + id * table.entry);
   // SAFETY: the caller's guarantee, and every layer the entry counts is
   // `layer` bytes.
   unsafe {
      let (old, new) = (words(from), words(to));
      std::ptr::copy_nonoverlapping(old, new, table.entry / 8);
      let [layers, count] = old.byte_add(LAYERS).cast::<[usize; 2]>().read();
      let layers = std::ptr::with_exposed_provenance::<u64>(layers);
      let mut own = std::slice::from_raw_parts(layers, count * table.layer / 8).to_vec();
      if let Some(path) = path {
         own.truncate(table.layer / 8);
         put_text(&mut own, table.path / 8, path);
         new.byte_add(NAME)
            .cast::<[usize; 2]>()
            .write([path.as_ptr().expose_provenance(), path.len()]);
         new.byte_add(table.view - 16)
            .cast::<[f32; 4]>()
            .write([0.0, 0.0, VIEW, VIEW]);
      }
      let mut top = own[..table.layer / 8].to_vec();
      if let (Some(tint), Some(tag)) = (tint, table.color_tag) {
         tint_layers(&mut own, table.layer / 8, tag, tint);
      }
      if let (Some((over, color)), Some(tag)) = (over, table.color_tag) {
         put_text(&mut top, table.path / 8, over);
         if let Some(color) = color {
            top[0] = tinted(tag, color);
         }
         own.extend(top);
      }
      let count = own.len() * 8 / table.layer;
      let own = Box::leak(own.into_boxed_slice())
         .as_ptr()
         .expose_provenance();
      new.byte_add(LAYERS)
         .cast::<[usize; 2]>()
         .write([own, count]);
   }
}

fn put_text(words: &mut [u64], at: usize, text: &'static str) {
   words[at] = text.as_ptr().expose_provenance() as u64;
   words[at + 1] = text.len() as u64;
}

/// A layer's first word with color `tint`.
const fn tinted(tag: u32, tint: u32) -> u64 {
   tag as u64 | ((tint << 8 | 0xFF) as u64) << 32
}

/// Gives the layers in the row's own color, tag 0, or without any all of them,
/// `tint`.
fn tint_layers(words: &mut [u64], layer: usize, tag: u32, tint: u32) {
   let main = |words: &[u64]| words[0] << 32 == 0;
   let all = !words.chunks_exact(layer).any(main);
   for words in words.chunks_exact_mut(layer) {
      if all || main(words) {
         words[0] = tinted(tag, tint);
      }
   }
}

/// Draws a row as Discord does, with the label's color, the picture and the
/// slider its icon's number stands for.
unsafe extern "C" fn draw_row_detour(refs: *mut usize, a1: usize, a2: usize, a3: usize) -> usize {
   let Some(&(row, orig)) = ROW.get() else {
      return a1;
   };
   // SAFETY: Discord passes the row's references, which `sigs` found the item
   // and its colors in. The item is only this thread's while it is drawn.
   let look = (!refs.is_null())
      .then(|| unsafe { Dressed::new(&row, refs) })
      .flatten();
   // SAFETY: forwards every argument to the original.
   let node = unsafe { orig(refs, a1, a2, a3) };
   // SAFETY: the row's node as Discord's own function just returned it.
   unsafe {
      match look.map(|look| (look.slider, look.radio)) {
         Some((Some(slider), _)) => crate::menu_sliders::mark(node, slider),
         Some((None, Some(on))) => crate::menu_sliders::mark_radio(node, on),
         _ => node,
      }
   }
}

/// A row's item as Discord made it, put back once the row is drawn.
struct Dressed {
   icon:    (*mut u16, u16),
   colors:  Option<[(*mut usize, usize); 2]>,
   picture: Option<(*mut [u64; 6], [u64; 6])>,
   slider:  Option<u8>,
   radio:   Option<bool>,
   /// What the row's colors point at meanwhile.
   _color:  Box<u32>,
}

impl Dressed {
   /// # Safety
   ///
   /// `refs` are the references `row.draw` is called with.
   unsafe fn new(row: &MenuRow, refs: *mut usize) -> Option<Self> {
      // SAFETY: the caller's guarantee.
      unsafe {
         let item = refs.byte_add(row.item).read();
         if item == 0 {
            return None;
         }
         let icon = std::ptr::with_exposed_provenance_mut::<u16>(item + row.icon);
         let number = icon.read_unaligned();
         if number == NO_ICON || usize::from(number) < TABLE.get()?.len {
            return None;
         }
         let look = ON_ROW
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find_map(|&(id, look)| (id == number).then_some(look))?;
         let color = Box::new(look.label.unwrap_or_default() << 8 | 0xFF);
         let colors = look.label.map(|_| {
            row.colors.map(|at| {
               let slot = refs.byte_add(at);
               (
                  slot,
                  slot.replace(std::ptr::from_ref(&*color).expose_provenance()),
               )
            })
         });
         if matches!(look.base, Base::Nothing | Base::Picture(_)) {
            icon.write_unaligned(NO_ICON);
         }
         let picture = match (look.base, row.picture) {
            (Base::Picture(url), Some(at)) => {
               let strings = std::ptr::with_exposed_provenance_mut::<[u64; 6]>(item + at);
               let old = strings.read_unaligned();
               let new = [
                  SharedString::from_static(""),
                  SharedString::from_static(url),
               ];
               strings.cast::<[SharedString; 2]>().write_unaligned(new);
               Some((strings, old))
            },
            _ => None,
         };
         Some(Self {
            icon: (icon, number),
            colors,
            picture,
            slider: look.slider,
            radio: look.radio,
            _color: color,
         })
      }
   }
}

impl Drop for Dressed {
   fn drop(&mut self) {
      // SAFETY: the item and the references outlive the draw call this guards.
      // The strings written are static, so nothing needs dropping.
      unsafe {
         self.icon.0.write_unaligned(self.icon.1);
         for (slot, old) in self.colors.into_iter().flatten() {
            slot.write(old);
         }
         if let Some((strings, old)) = self.picture {
            strings.write_unaligned(old);
         }
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_name_starts_inside_the_names() {
      assert_eq!([0, 5, 9].map(|start| super::start_in(10, start)), [0, 5, 9]);
      assert_eq!(
         [10, 11, usize::MAX].map(|start| super::start_in(10, start)),
         [0; 3]
      );
   }

   #[test]
   fn a_tint_colors_the_main_layers() {
      let mut words = [0, 7, 1, 8, 0, 9];
      tint_layers(&mut words, 2, 3, 0x11_2233);
      let color = 0x1122_33FF_0000_0003;
      assert_eq!(words, [color, 7, 1, 8, color, 9]);
      let mut words = [1, 7, 2, 8];
      tint_layers(&mut words, 2, 3, 0x11_2233);
      assert_eq!(words, [color, 7, color, 8]);
   }

   #[test]
   fn words_are_read_only_where_they_all_are() {
      let words = [1_u64, 2, 3];
      let at = words.as_ptr().expose_provenance();
      assert_eq!(read_words(at, 24), Some(words.to_vec()));
      assert_eq!(read_words(at + 1, 16), None);
      assert_eq!(read_words(at, 12), None);
      assert_eq!(read_words(0, 24), None);
      assert_eq!(read_words(8, 24), None);
   }

   #[test]
   fn no_address_is_kept_without_a_number_for_it() {
      let url = "https://example.com/kept-only-with-room.png";
      assert!(full());
      assert_eq!(kept(url, true), None);
      assert_eq!(gpui::interned_str(url), None);
      let known = kept(url, false);
      assert_eq!(known, Some(url));
      assert_eq!(kept(url, true), known);
   }

   #[test]
   fn a_longer_table_keeps_the_old_entries() {
      const ENTRY: usize = 0x50;
      let layer = [0_u64, 0, 0, 1, 2, 0];
      let layers = layer.as_ptr().expose_provenance() as u64;
      let mut entries = [[0_u64; ENTRY / 8]; 2];
      let view = u64::from(VIEW.to_bits()) | u64::from(VIEW.to_bits()) << 32;
      entries[0] = [5, 6, layers, 1, 0, 0, 1, 1, view, 0];
      let table = IconTable {
         slice:     0,
         len:       1,
         entry:     ENTRY,
         layer:     0x30,
         path:      0x18,
         color_tag: Some(3),
         view:      0x40,
         direct:    phoenix_sigs::locate::icon_table::Direct::default(),
      };
      let at = entries.as_mut_ptr().expose_provenance();
      assert_eq!(plain_entry(&table, at), Some(0));
      // SAFETY: both entries and the layer are of the sizes `table` has.
      unsafe {
         fill(
            &table,
            at,
            0,
            1,
            Some("sunbird/icons/a.svg"),
            Some(0xAA_BBCC),
            None,
         );
      }
      assert_eq!(entries[0], [5, 6, layers, 1, 0, 0, 1, 1, view, 0]);
      assert_eq!(entries[1][1], 19);
      assert_eq!(entries[1][3], 1);
      assert_eq!(entries[1][6..], [0, view, view, 0]);
      let own = std::ptr::with_exposed_provenance::<[u64; 6]>(
         usize::try_from(entries[1][2]).expect("64-bit"),
      );
      // SAFETY: `fill` leaked one layer there.
      let own = unsafe { own.read() };
      assert_eq!((own[0], own[4]), (0xAABB_CCFF_0000_0003, 19));
      // SAFETY: as above, the second entry anew.
      unsafe {
         fill(
            &table,
            at,
            0,
            1,
            Some("sunbird/icons/a.svg"),
            None,
            Some(("sunbird/icons/ab.svg", Some(0xFF_FFFF))),
         );
      }
      assert_eq!(entries[1][3], 2);
      let own = std::ptr::with_exposed_provenance::<[u64; 12]>(
         usize::try_from(entries[1][2]).expect("64-bit"),
      );
      // SAFETY: `fill` leaked two layers there.
      let own = unsafe { own.read() };
      assert_eq!((own[0], own[4]), (0, 19));
      assert_eq!((own[6], own[10]), (0xFFFF_FFFF_0000_0003, 20));
      // SAFETY: as above, with the row's color on top.
      unsafe {
         fill(
            &table,
            at,
            0,
            1,
            Some("sunbird/icons/a.svg"),
            Some(0xAA_BBCC),
            Some(("sunbird/icons/ab.svg", None)),
         );
      }
      let own = std::ptr::with_exposed_provenance::<[u64; 12]>(
         usize::try_from(entries[1][2]).expect("64-bit"),
      );
      // SAFETY: `fill` leaked two layers there.
      let own = unsafe { own.read() };
      assert_eq!((own[0], own[6], own[10]), (0xAABB_CCFF_0000_0003, 0, 20));
   }

   #[test]
   fn only_colors_and_pictures_need_the_row() {
      let look = |base, label| {
         Look {
            base,
            label,
            ..Look::PLAIN
         }
      };
      assert!(!look(Base::Mana(1), None).on_row());
      assert!(!look(Base::Svg("a"), None).on_row());
      assert!(look(Base::Mana(1), Some(0)).on_row());
      assert!(look(Base::Picture("a"), None).on_row());
      let slider = Look {
         slider: Some(0),
         ..look(Base::Mana(1), None)
      };
      assert!(slider.on_row());
      let radio = Look {
         radio: Some(false),
         ..look(Base::Mana(1), None)
      };
      assert!(radio.on_row());
   }
}
