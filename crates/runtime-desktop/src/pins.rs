//! Buttons, labels and pictures plugins put on parts of Discord the client
//! gives a name: listeners for `pin` in the `decorations` area.
//!
//! Each listener's options say which named box it is for and what goes on it.
//! As the box's layout begins it gets the pin among its children, and it is
//! taken off by dropping the listener.

use std::{
   cell::LazyCell,
   collections::HashMap,
   ffi::c_void,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      MutexGuard,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   SurfaceError,
   SurfaceListener,
};

use crate::{
   gpui::{
      self,
      RawAnyElement,
      RcFnVtbl,
      gpui_px,
   },
   modal,
   surfaces,
};

pub const KIND: &str = "pin";
/// The operation that opens a menu where a pin was last pressed, or its box
/// with the right button.
pub const MENU: &str = "pin-menu";
/// Before the ids of these menus, for [`row_pressed`].
const MENU_ID: &str = "pin:";
const MAX_ROWS: usize = 24;
const CENTER: u8 = 4;
/// The angle of a gradient from the bottom up.
const UP: f32 = 0.0;
/// Pressable pins remembered, past which the next frame counts them again.
const MOST: usize = 4096;
/// A pattern for whole families of names takes at least this much of them.
const SHORTEST: usize = 4;

static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(press as *const c_void);
static MENU_VTBL: RcFnVtbl = RcFnVtbl::zst(menu_press as *const c_void);
static WANTED: AtomicBool = AtomicBool::new(false);
static BY_LINK: AtomicBool = AtomicBool::new(false);
static PINS: LazyLock<RwLock<Pins>> = LazyLock::new(RwLock::default);
static DRAWN: LazyLock<Mutex<Drawn>> = LazyLock::new(Mutex::default);

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Place {
   /// Before the box's own children.
   Start,
   /// After them.
   #[default]
   End,
   /// Over the box, `inset` from its edges.
   Over,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize)]
struct Inset {
   top:    Option<f32>,
   right:  Option<f32>,
   bottom: Option<f32>,
   left:   Option<f32>,
}

#[derive(Clone, Debug, serde::Deserialize)]
struct Layer {
   svg:   String,
   color: Option<String>,
}

/// What a listener asks for.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per option a plugin sets")]
struct Spec {
   on:         String,
   under:      Option<String>,
   ids:        Option<Vec<String>>,
   /// Ids of which none may be there.
   without:    Vec<String>,
   /// Hosts of the link beside the box.
   hosts:      Option<Vec<String>>,
   place:      Place,
   inset:      Inset,
   fill:       bool,
   /// The side of the icon.
   size:       Option<f32>,
   /// Above and below, then beside.
   padding:    [f32; 2],
   radius:     f32,
   icon:       Vec<Layer>,
   text:       Option<String>,
   weight:     Option<f32>,
   color:      Option<String>,
   background: Option<String>,
   /// Turns `background` into a gradient from the bottom up, by two pairs of a
   /// share of the way and how opaque it is there.
   fade:       Option<[[f32; 2]; 2]>,
   /// What the box itself is filled with.
   paint:      Option<String>,
   tooltip:    Option<String>,
   press:      bool,
   /// Whether a press with the right button on the box is the pin's.
   menu:       bool,
   hide:       bool,
}

struct Pin {
   listener: SurfaceListener,
   spec:     Spec,
   ids:      Option<Vec<u64>>,
   without:  Vec<u64>,
   layers:   Vec<(&'static str, Option<String>)>,
}

/// The last press on a pin, or with the right button on a box, for its menu.
struct Asked {
   listener: SurfaceListener,
   payload:  serde_json::Value,
   at:       (f32, f32),
}

static ASKED: Mutex<Option<Asked>> = Mutex::new(None);

#[derive(Default)]
struct Pins {
   /// Those on the box with one name.
   named:    HashMap<String, Vec<Arc<Pin>>>,
   /// Those on every box whose name starts alike.
   families: Vec<Arc<Pin>>,
}

impl Pins {
   fn is_empty(&self) -> bool {
      self.named.is_empty() && self.families.is_empty()
   }

   fn on(&self, name: &str) -> Vec<Arc<Pin>> {
      let families = self.families.iter().filter(|pin| is(&pin.spec.on, name));
      self
         .named
         .get(name)
         .into_iter()
         .flatten()
         .chain(families)
         .cloned()
         .collect()
   }

   fn add(&mut self, pin: Arc<Pin>) {
      if pin.spec.on.ends_with('*') {
         self.families.push(pin);
      } else {
         self.named.entry(pin.spec.on.clone()).or_default().push(pin);
      }
   }

   /// Whether the pin of `listener` was among them.
   fn remove(&mut self, listener: u64) -> bool {
      let count = |pins: &Self| {
         pins.families.len() + pins.named.values().map(Vec::len).sum::<usize>()
      };
      let before = count(self);
      self.families.retain(|pin| pin.listener.id != listener);
      self.named.retain(|_, pins| {
         pins.retain(|pin| pin.listener.id != listener);
         !pins.is_empty()
      });
      count(self) != before
   }
}

/// Where each pressable pin was drawn, by what its listener carries.
#[derive(Default)]
struct Drawn {
   next:  usize,
   token: HashMap<(u64, String), usize>,
   what:  HashMap<usize, (SurfaceListener, String)>,
}

impl Drawn {
   fn token(&mut self, listener: &SurfaceListener, payload: &str) -> usize {
      let key = (listener.id, payload.to_owned());
      if let Some(&token) = self.token.get(&key) {
         return token;
      }
      if self.token.len() >= MOST {
         self.token.clear();
         self.what.clear();
      }
      self.next += 1;
      self
         .what
         .insert(self.next, (listener.clone(), payload.to_owned()));
      self.token.insert(key, self.next);
      self.next
   }
}

fn drawn() -> MutexGuard<'static, Drawn> {
   DRAWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `name` is `pattern`, or starts as one ending in `*` does.
fn is(pattern: &str, name: &str) -> bool {
   pattern
      .strip_suffix('*')
      .map_or_else(|| name == pattern, |start| name.starts_with(start))
}

/// Whether `pattern` is narrow enough to look for.
fn narrow(pattern: &str) -> bool {
   let start = pattern.strip_suffix('*').unwrap_or(pattern);
   start.len() >= SHORTEST && !start.contains('*')
}

/// The numbers written in `name`.
fn written(name: &str) -> impl Iterator<Item = u64> + '_ {
   name
      .split(|c: char| !c.is_ascii_digit())
      .filter_map(|digits| digits.parse().ok())
}

/// The names from the box a pin is `under`, or the box itself, down to the
/// box, where `spec` says so of them.
fn matched<'a, 'n>(spec: &Spec, names: &'a [&'n str]) -> Option<&'a [&'n str]> {
   let (own, above) = names.split_last()?;
   if !is(&spec.on, own) {
      return None;
   }
   let from = match &spec.under {
      Some(under) => above.iter().rposition(|name| is(under, name))?,
      None => above.len(),
   };
   Some(&names[from..])
}

impl Pin {
   fn new(listener: &SurfaceListener) -> Result<Self, SurfaceError> {
      let spec =
         serde_json::from_str::<Spec>(&listener.options).map_err(|_| SurfaceError::Invalid)?;
      let filled = spec.background.is_some() && spec.fill;
      let empty = spec.icon.is_empty() && spec.text.is_none() && !filled;
      let [tall, wide] = spec.padding;
      let pixels = [spec.size.unwrap_or(0.0), tall, wide, spec.radius];
      let inset = [spec.inset.top, spec.inset.right, spec.inset.bottom, spec.inset.left];
      if !narrow(&spec.on)
         || !spec.under.as_deref().is_none_or(narrow)
         || (empty && !spec.hide && !spec.menu && spec.paint.is_none())
         || !spec.fade.as_ref().is_none_or(|fade| {
            fade.iter().flatten().all(|share| (0.0..=1.0).contains(share))
         })
         || !pixels.iter().all(|px| (0.0..=512.0).contains(px))
         || !inset.iter().flatten().all(|px| (-512.0..=512.0).contains(px))
      {
         return Err(SurfaceError::Invalid);
      }
      let numbers = |ids: &[String]| {
         ids.iter()
            .map(|id| id.parse())
            .collect::<Result<Vec<u64>, _>>()
            .map_err(|_| SurfaceError::Invalid)
      };
      let ids = spec.ids.as_deref().map(numbers).transpose()?;
      let without = numbers(&spec.without)?;
      let layers = spec
         .icon
         .iter()
         .map(|layer| Some((crate::icons::register(&layer.svg)?, layer.color.clone())))
         .collect::<Option<_>>()
         .ok_or(SurfaceError::Invalid)?;
      Ok(Self {
         listener: listener.clone(),
         spec,
         ids,
         without,
         layers,
      })
   }

   /// Whether anything of its own goes on the box.
   const fn draws(&self) -> bool {
      !self.layers.is_empty()
         || self.spec.text.is_some()
         || (self.spec.fill && self.spec.background.is_some())
   }

   /// What goes on the box, with a press that says `payload`.
   fn draw(&self, payload: &str) -> Option<RawAnyElement> {
      let spec = &self.spec;
      let px = |px: f32| gpui_px(crate::headers::chrome_px(px));
      let mut cell = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut cell, |s| {
         for (at, side) in s.at.padding.into_iter().enumerate() {
            s.length(side, px(spec.padding[at % 2]));
         }
         s.lengths(&s.at.corner_radii, px(spec.radius));
         s.float(s.at.flex_shrink, 0.0);
         if spec.fill {
            s.length(s.at.size[0], gpui::W_FULL);
            s.length(s.at.size[1], gpui::W_FULL);
            s.set(s.at.align_items, CENTER);
            s.set(s.at.justify_content, CENTER);
         }
         if let Some(background) = spec.background.as_deref().and_then(color) {
            match spec.fade {
               Some(stops) => {
                  let [h, s1, l, a] = background;
                  s.gradient_background(
                     UP,
                     stops.map(|[at, share]| ([h, s1, l, a * share], at)),
                  );
               },
               None => s.solid_background(background),
            }
         }
      });
      let tint = spec
         .color
         .as_deref()
         .and_then(color)
         .unwrap_or_else(|| crate::popout::Colors::now().icon);
      if !self.layers.is_empty() {
         let side = px(spec.size.unwrap_or(20.0));
         let mut icon = gpui::raw_div()?;
         gpui::style_div(&mut icon, |s| {
            s.lengths(&s.at.size, side);
            s.float(s.at.flex_shrink, 0.0);
         });
         for (path, own) in &self.layers {
            let mut layer = gpui::raw_div()?;
            gpui::style_div(&mut layer, |s| {
               s.set(s.at.position, gpui::POSITION_ABSOLUTE);
               s.length(s.at.inset[0], gpui_px(0.0));
               s.length(s.at.inset[3], gpui_px(0.0));
            });
            let own = own.as_deref().and_then(color).unwrap_or(tint);
            gpui::push_any(&mut layer, &mut gpui::svg_any(path, side, own)?);
            icon = gpui::push_div(icon, layer);
         }
         cell = gpui::push_div(cell, icon);
      }
      if let Some(text) = &spec.text {
         let weight = Some(spec.weight.unwrap_or(500.0));
         cell = gpui::push_div(cell, gpui::text_line(text, tint, 12.0, weight)?);
      }
      if spec.press {
         gpui::pointing(&mut cell);
         let token = drawn().token(&self.listener, payload);
         modal::listen_mouse_down(
            &mut cell,
            std::ptr::without_provenance_mut(token),
            &PRESS_VTBL,
         );
      }
      let mut made = match &spec.tooltip {
         Some(tooltip) if crate::hover_bar::has_tooltips() => {
            let id = format!("pin-{}", self.listener.id);
            crate::hover_bar::with_tooltip(cell, &id, tooltip)?
         },
         _ => gpui::div_any(cell)?,
      };
      if spec.place != Place::Over {
         return Some(made);
      }
      let mut over = gpui::raw_div()?;
      gpui::style_div(&mut over, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         let Inset {
            top,
            right,
            bottom,
            left,
         } = spec.inset;
         for (at, inset) in [top, right, bottom, left].into_iter().enumerate() {
            if let Some(inset) = inset {
               s.length(s.at.inset[at], px(inset));
            }
         }
      });
      gpui::push_any(&mut over, &mut made);
      gpui::div_any(over)
   }

   /// A clear layer over the box that only hears the right button: what is
   /// under it keeps every other press and its hover.
   fn hears_menu(&self, payload: &str) -> Option<RawAnyElement> {
      let mut layer = gpui::raw_div()?;
      gpui::style_div(&mut layer, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
      });
      let token = drawn().token(&self.listener, payload);
      modal::listen_mouse_down(
         &mut layer,
         std::ptr::without_provenance_mut(token),
         &MENU_VTBL,
      );
      gpui::div_any(layer)
   }
}

#[derive(serde::Deserialize)]
struct MenuArgs {
   rows: Vec<crate::server_button::Row>,
}

/// Runs the `pin-menu` operation for `plugin`: its menu at its last press, or
/// new rows for the one already open.
pub fn menu(plugin: &str, args: &str) -> Result<String, SurfaceError> {
   let mut args = serde_json::from_str::<MenuArgs>(args).map_err(|_| SurfaceError::Invalid)?;
   if !crate::popout::ready() {
      return Err(surfaces::unhooked(phoenix_runtime::Surface::Decorations, MENU));
   }
   args.rows.truncate(MAX_ROWS);
   if args.rows.is_empty() {
      return Err(SurfaceError::Invalid);
   }
   let (at, id) = asked()
      .as_ref()
      .filter(|asked| asked.listener.plugin == plugin)
      .map(|asked| (asked.at, asked.listener.id))
      .ok_or(SurfaceError::Invalid)?;
   crate::popout::open_rows(at, plugin, &format!("{MENU_ID}{id}"), args.rows);
   Ok("null".to_owned())
}

/// Tells `plugin` a row of its menu `id` was pressed. False when the menu is
/// not a box's.
pub fn row_pressed(plugin: &str, id: &str, row: &str) -> bool {
   if !id.starts_with(MENU_ID) {
      return false;
   }
   let told = asked()
      .as_ref()
      .filter(|asked| {
         asked.listener.plugin == plugin && id == format!("{MENU_ID}{}", asked.listener.id)
      })
      .map(|asked| {
         let mut payload = asked.payload.clone();
         payload["row"] = row.into();
         (asked.listener.clone(), payload.to_string())
      });
   if let Some((listener, payload)) = told {
      surfaces::fire_event(&listener, &payload);
   }
   true
}

fn asked() -> MutexGuard<'static, Option<Asked>> {
   ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A theme color's name or `#rrggbb`.
fn color(text: &str) -> Option<[f32; 4]> {
   if let Some(hex) = text.strip_prefix('#') {
      let rgb = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6)?;
      return Some(gpui::argb_to_hsla(0xFF00_0000 | rgb));
   }
   crate::mana_theme::read_token(text)
      .map(|color| crate::mana_theme::color_to_hsla(color, None))
}

/// Whether anything is pinned, or goes on a menu's row.
pub fn wanted() -> bool {
   WANTED.load(Ordering::Acquire) || crate::menu_sliders::wanted()
}

/// Whether a pin goes by the link of what its box shows.
pub fn by_link() -> bool {
   BY_LINK.load(Ordering::Acquire)
}

/// Whether `link` is at one of `hosts`, or under one.
fn at_host(link: &str, hosts: &[String]) -> bool {
   let Some((_, rest)) = link.split_once("://") else {
      return false;
   };
   let host = rest.split(['/', '?', '#', ':']).next().unwrap_or_default();
   hosts.iter().any(|known| {
      host
         .strip_suffix(known.as_str())
         .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
   })
}

/// Whether pins can be drawn.
pub fn ready() -> bool {
   crate::elements::supported()
      && gpui::layout().is_some()
      && modal::can_listen()
      && crate::icons::ready()
}

fn changed(pins: &Pins) {
   let by_link = pins
      .named
      .values()
      .flatten()
      .chain(&pins.families)
      .any(|pin| pin.spec.hosts.is_some());
   if BY_LINK.swap(by_link, Ordering::AcqRel) != by_link {
      crate::mana_theme::request_apply();
   }
   if WANTED.swap(!pins.is_empty(), Ordering::AcqRel) == pins.is_empty() {
      // The hook that lays them out goes in, and out, at the next flush.
      crate::mana_theme::request_apply();
   }
   crate::accessories::invalidate_discord_windows();
}

pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if !ready() {
      return Err(surfaces::unhooked(listener.area, KIND));
   }
   let pin = Arc::new(Pin::new(listener)?);
   #[cfg(all(windows, x86_desktop))]
   let links = crate::elements::gif_tiles::ready();
   #[cfg(not(all(windows, x86_desktop)))]
   let links = false;
   if pin.spec.hosts.is_some() && !links {
      return Err(surfaces::unhooked(listener.area, "pin by link"));
   }
   let mut pins = PINS.write().unwrap_or_else(PoisonError::into_inner);
   pins.add(pin);
   changed(&pins);
   drop(pins);
   Ok(())
}

pub fn unlistened(listener: &SurfaceListener) {
   let mut pins = PINS.write().unwrap_or_else(PoisonError::into_inner);
   if pins.remove(listener.id) {
      changed(&pins);
   }
   drop(pins);
   asked().take_if(|asked| asked.listener.id == listener.id);
   // A press on its last frame finds nothing to tell.
   let mut drawn = drawn();
   drawn.what.retain(|_, (held, _)| held.id != listener.id);
   drawn.token.retain(|(held, _), _| *held != listener.id);
}

/// Puts the pins for the box `name` on it.
///
/// # Safety
/// `div` is the live `Div` named `name` whose layout begins, on the UI thread.
/// `above` answers the names of the boxes it is in and its own, outermost
/// first, `ids` the ids beside those names, and `link` that of what it shows.
pub unsafe fn lay_out<'a>(
   name: &[u8],
   div: *mut u8,
   above: impl FnOnce() -> Vec<&'a [u8]>,
   ids: impl FnOnce(usize) -> Vec<u64>,
   link: impl FnOnce() -> Option<String>,
) {
   let Ok(name) = std::str::from_utf8(name) else {
      return;
   };
   let pins = PINS.read().unwrap_or_else(PoisonError::into_inner).on(name);
   if pins.is_empty() {
      return;
   }
   let names = above()
      .into_iter()
      .filter_map(|name| std::str::from_utf8(name).ok())
      .collect::<Vec<_>>();
   let ids = ids(names.len());
   let link = LazyCell::new(link);
   let (mut before, mut after, mut hidden) = (Vec::new(), Vec::new(), false);
   let mut paint = None;
   for pin in pins {
      let Some(names) = matched(&pin.spec, &names) else {
         continue;
      };
      let known = names
         .iter()
         .flat_map(|name| written(name))
         .chain(ids.iter().copied())
         .collect::<Vec<_>>();
      let among = |ids: &[u64]| ids.iter().any(|id| known.contains(id));
      if pin.ids.as_deref().is_some_and(|ids| !among(ids)) || among(&pin.without) {
         continue;
      }
      if let Some(hosts) = &pin.spec.hosts
         && !link.as_deref().is_some_and(|link| at_host(link, hosts))
      {
         continue;
      }
      hidden |= pin.spec.hide;
      paint = pin.spec.paint.as_deref().and_then(color).or(paint);
      if !pin.draws() && !pin.spec.menu {
         continue;
      }
      let ids = known.iter().map(u64::to_string).collect::<Vec<_>>();
      let payload = serde_json::json!({ "names": names, "ids": ids }).to_string();
      if pin.spec.menu {
         after.extend(gpui::with_app(gpui::known_app(), || pin.hears_menu(&payload)));
      }
      if !pin.draws() {
         continue;
      }
      let made = gpui::with_app(gpui::known_app(), || pin.draw(&payload));
      match pin.spec.place {
         Place::Start => before.extend(made),
         Place::End | Place::Over => after.extend(made),
      }
   }
   // SAFETY: the caller's live `Div`, before it reads its style and children.
   unsafe {
      if hidden {
         gpui::restyle(div, |s| s.set(s.at.display, gpui::DISPLAY_NONE));
         return;
      }
      if let Some(paint) = paint {
         gpui::restyle(div, |s| s.solid_background(paint));
      }
      if !(before.is_empty() && after.is_empty()) {
         crate::views::fill(div, before, after, false);
      }
   }
}

/// `(event, phase, hitbox, window, app)`, the data pointer the pin's token.
/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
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
      let Some((listener, payload)) = drawn().what.get(&data.addr()).cloned() else {
         return;
      };
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      if let Ok(payload) = serde_json::from_str(&payload) {
         let at = crate::double_click::press_position(event.cast()).unwrap_or_default();
         *asked() = Some(Asked {
            listener: listener.clone(),
            payload,
            at,
         });
      }
      surfaces::fire_event(&listener, &payload);
   });
}

/// As [`press`], for a box's menu.
unsafe fn menu_press(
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
         || !crate::double_click::right_press(event.cast())
      {
         return;
      }
      let Some((listener, payload)) = drawn().what.get(&data.addr()).cloned() else {
         return;
      };
      let Ok(mut payload) = serde_json::from_str::<serde_json::Value>(&payload) else {
         return;
      };
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      let at = crate::double_click::press_position(event.cast()).unwrap_or_default();
      *asked() = Some(Asked {
         listener: listener.clone(),
         payload:  payload.clone(),
         at,
      });
      payload["menu"] = true.into();
      surfaces::fire_event(&listener, &payload.to_string());
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   fn spec(on: &str, under: Option<&str>) -> Spec {
      Spec {
         on: on.to_owned(),
         under: under.map(str::to_owned),
         ..Spec::default()
      }
   }

   #[test]
   fn finds_a_box_by_name_and_by_what_it_is_in() {
      let names = ["app-body", "voice-message-7-0-1", "el", "voice-message"];
      let found = |on, under| matched(&spec(on, under), &names).map(<[&str]>::len);
      assert_eq!(found("voice-message", None), Some(1));
      assert_eq!(found("voice-*", None), Some(1));
      assert_eq!(found("voice-message", Some("voice-message-*")), Some(3));
      assert_eq!(found("voice-message", Some("quest-tile")), None);
      assert_eq!(found("voice", None), None);
   }

   #[test]
   fn looks_for_no_family_that_is_everything() {
      assert!(narrow("quest-tile") && narrow("embed-article-*"));
      assert!(!narrow("*") && !narrow("el*") && !narrow("embed-*-*"));
   }

   #[test]
   fn knows_a_link_by_its_host() {
      let hosts = ["tenor.com".to_owned()];
      assert!(at_host("https://tenor.com/view/1", &hosts));
      assert!(at_host("https://media.tenor.com/a.gif", &hosts));
      assert!(!at_host("https://nottenor.com/a", &hosts));
      assert!(!at_host("https://a.com/tenor.com", &hosts) && !at_host("tenor.com", &hosts));
   }

   #[test]
   fn a_box_may_only_be_filled_or_pressed() {
      let made = |options: &str| {
         let mut listener = listener(1);
         listener.options = options.to_owned();
         Pin::new(&listener).map(|pin| pin.draws())
      };
      assert_eq!(made(r##"{"on":"quest-tile","paint":"#2b5dff"}"##), Ok(false));
      assert_eq!(made(r#"{"on":"quest-tile","menu":true}"#), Ok(false));
      let faded =
         r##"{"on":"quest-tile","fill":true,"background":"#000000","fade":[[0,1],[1,0]]}"##;
      assert_eq!(made(faded), Ok(true));
      assert!(made(r#"{"on":"quest-tile"}"#).is_err());
      assert!(made(&faded.replace("[1,0]", "[2,0]")).is_err());
   }

   #[test]
   fn reads_the_ids_in_a_name() {
      assert_eq!(written("embed-article-123456-0").collect::<Vec<_>>(), [123_456, 0]);
      assert_eq!(written("quest-tile").count(), 0);
   }

   fn listener(id: u64) -> SurfaceListener {
      SurfaceListener {
         id,
         plugin: "test".to_owned(),
         owner: phoenix_runtime::SurfaceOwner::Wasm,
         area: phoenix_runtime::Surface::Decorations,
         kind: KIND.to_owned(),
         options: "null".to_owned(),
      }
   }

   #[test]
   fn counts_the_same_pin_once() {
      let mut drawn = Drawn::default();
      let first = drawn.token(&listener(1), "a");
      assert_eq!(drawn.token(&listener(1), "a"), first);
      assert_ne!(drawn.token(&listener(2), "a"), first);
      assert_eq!(drawn.what[&first].0.id, 1);
   }

   #[test]
   fn keeps_pins_by_name_and_by_family() {
      let pin = |id, on| {
         Arc::new(Pin {
            listener: listener(id),
            spec:     spec(on, None),
            ids:      None,
            without:  Vec::new(),
            layers:   Vec::new(),
         })
      };
      let mut pins = Pins::default();
      pins.add(pin(1, "quest-tile"));
      pins.add(pin(2, "quest-*"));
      let on = |pins: &Pins, name| {
         pins
            .on(name)
            .iter()
            .map(|pin| pin.listener.id)
            .collect::<Vec<_>>()
      };
      assert_eq!(on(&pins, "quest-tile"), [1, 2]);
      assert_eq!(on(&pins, "quest-bar"), [2]);
      assert!(pins.remove(2) && !pins.remove(2));
      assert_eq!(on(&pins, "quest-tile"), [1]);
      assert!(pins.remove(1) && pins.is_empty());
   }
}
