//! The wallpaper picture drawn behind Discord's surfaces, the way
//! `ClearVision` paints `body` on Electron: the theme's `--background-image`
//! (or one a plugin set through the `backdrop` surface) is fetched, decoded
//! and filtered on a thread of its own, then [`super::d3d`] paints it over
//! the window's clear in every renderer draw, under GPUI's quads.
//!
//! Until a picture has been painted once, [`drawn`] stays false and
//! `mana_theme` keeps the theme's translucent surfaces opaque, so a picture
//! that fails to load or draw never leaves the window see-through.

use std::{
   path::PathBuf,
   sync::{
      Arc,
      Mutex,
      MutexGuard,
      PoisonError,
      RwLock,
      atomic::{
         AtomicU32,
         AtomicU64,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_themes::{
   DataImage,
   ThemeImage,
   Wallpaper,
   WallpaperFilter,
   WallpaperSize,
   decode::{
      self,
      Picture,
   },
   layers::{
      Layer,
      Motion,
   },
   length::Window,
};

use crate::frames::Animator;

/// The largest local picture read, matching the theme data limit.
const MAX_FILE_BYTES: u64 = phoenix_themes::images::MAX_DATA_BYTES as u64;
/// Outermost renderer draws in a row that may pass without one clearing
/// through the hooked Direct3D calls before the picture counts as undrawable.
const MISSED_DRAWS: u32 = 240;

/// Where the picture comes from.
#[derive(Clone, Debug)]
pub enum Source {
   /// An `https` URL.
   Url(String),
   /// Bytes a theme inlined as a `data:` URI, or a plugin passed as one.
   Data(Arc<DataImage>),
   /// A picture file on this computer.
   File(PathBuf),
}

impl Source {
   fn same(&self, other: &Self) -> bool {
      match (self, other) {
         (Self::Url(a), Self::Url(b)) => a == b,
         (Self::Data(a), Self::Data(b)) => Arc::ptr_eq(a, b) || a.bytes == b.bytes,
         (Self::File(a), Self::File(b)) => a == b,
         _ => false,
      }
   }

   /// What `state` reports: the URL, the path, or `data:<mime>`.
   fn label(&self) -> String {
      match self {
         Self::Url(url) => url.clone(),
         Self::Data(image) => format!("data:{}", image.mime),
         Self::File(path) => path.display().to_string(),
      }
   }
}

/// A picture to show and how.
#[derive(Clone, Debug)]
pub struct Request {
   pub source:   Source,
   pub filter:   WallpaperFilter,
   pub size:     WallpaperSize,
   /// Which point stays in view when cropped, each axis 0 to 1.
   pub position: [f32; 2],
   /// 0 (invisible) to 1.
   pub opacity:  f32,
   /// The pictures a theme lays over it, the lowest first.
   pub layers:   Vec<Layer>,
}

impl Request {
   /// The request for a theme's parsed wallpaper.
   #[must_use]
   pub fn of_theme(wallpaper: &Wallpaper) -> Option<Self> {
      let source = match &wallpaper.data {
         Some(image) => Source::Data(Arc::clone(image)),
         None if !wallpaper.url.is_empty() => Source::Url(wallpaper.url.clone()),
         None => return None,
      };
      Some(Self {
         source,
         filter: wallpaper.filter,
         size: wallpaper.size,
         position: wallpaper.position,
         opacity: 1.0,
         layers: wallpaper.layers.clone(),
      })
   }

   #[expect(clippy::float_cmp, reason = "exact change detection: any different position is a new wallpaper")]
   fn same(&self, other: &Self) -> bool {
      self.source.same(&other.source)
         && self.filter == other.filter
         && self.size == other.size
         && self.position == other.position
         && self.opacity.to_bits() == other.opacity.to_bits()
         && self.layers == other.layers
   }
}

/// A theme's picture over the wallpaper, ready to paint.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Overlay {
   /// Premultiplied `RGBA8` frames.
   pub picture: Picture,
   pub layer:   Layer,
}

/// A decoded picture ready to paint.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Shown {
   pub generation: u64,
   /// Premultiplied `RGBA8` frames.
   pub picture:    Picture,
   pub size:       WallpaperSize,
   pub position:   [f32; 2],
   pub opacity:    f32,
   pub started:    Instant,
   /// The first frame's average colour as painted over black, what a
   /// see-through popout laid over the picture mostly shows.
   pub tint:       [u8; 3],
   pub overlays:   Vec<Overlay>,
}

/// `picture`'s first frame averaged, its premultiplied pixels laid over black
/// and dimmed by `opacity`.
fn average(picture: &Picture, opacity: f32) -> [u8; 3] {
   let Some(frame) = picture.frames.first() else {
      return [0; 3];
   };
   let pixels = frame.rgba.len() / 4;
   let step = (pixels / 65_536).max(1);
   let mut sum = [0u64; 3];
   let mut count = 0u64;
   for px in frame.rgba.as_chunks::<4>().0.iter().step_by(step) {
      for (total, &channel) in sum.iter_mut().zip(px) {
         *total += u64::from(channel);
      }
      count += 1;
   }
   if count == 0 {
      return [0; 3];
   }
   let opacity = opacity.clamp(0.0, 1.0);
   sum.map(|total| {
      let mean = f32::from(u8::try_from(total / count).unwrap_or(u8::MAX));
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "clamped to 0..=255 just before"
      )]
      let byte = (mean * opacity).round().clamp(0.0, 255.0) as u8;
      byte
   })
}

impl Shown {
   /// The frame showing now.
   #[must_use]
   #[cfg_attr(not(windows), allow(dead_code))]
   pub fn frame_now(&self) -> usize {
      self.picture.frame_at(self.shown_ms())
   }

   /// How long it has been showing, in milliseconds.
   #[must_use]
   pub fn shown_ms(&self) -> u64 {
      u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
   }

   /// How long its layers look the same at a time, if any of them moves.
   fn beat_ms(&self) -> Option<u64> {
      self
         .overlays
         .iter()
         .filter_map(|overlay| overlay.layer.motion.as_ref())
         .map(Motion::beat_ms)
         .min()
   }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
   Idle,
   Loading,
   Ready,
   Failed(String),
}

struct State {
   theme:      Option<Request>,
   /// A plugin's picture, which wins over the theme's, with the plugin.
   plugin:     Option<(String, Request)>,
   /// What shows: the plugin's, else the theme's.
   wanted:     Option<Request>,
   generation: u64,
   status:     Status,
}

static STATE: Mutex<State> = Mutex::new(State {
   theme:      None,
   plugin:     None,
   wanted:     None,
   generation: 0,
   status:     Status::Idle,
});
static SHOWN: RwLock<Option<Arc<Shown>>> = RwLock::new(None);
/// The generation painted at least once, 0 for none.
static PAINTED: AtomicU64 = AtomicU64::new(0);
/// Outermost renderer draws in a row with no hooked clear while a picture
/// waits to be painted.
static MISSED: AtomicU32 = AtomicU32::new(0);
/// The last `https` picture fetched, so switching back and forth between
/// modes doesn't download it again.
static FETCHED: Mutex<Option<(String, Arc<Vec<u8>>)>> = Mutex::new(None);

fn state() -> MutexGuard<'static, State> {
   STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The picture to paint, if one is loaded.
pub fn shown() -> Option<Arc<Shown>> {
   SHOWN
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
}

fn set_shown(shown: Option<Arc<Shown>>) {
   let whole = shown.is_some();
   *SHOWN.write().unwrap_or_else(PoisonError::into_inner) = shown;
   crate::frames::set_whole_frames(whole);
}

/// Whether a picture shows and has been painted under the surfaces.
pub fn drawn() -> bool {
   shown().is_some_and(|shown| PAINTED.load(Ordering::Acquire) == shown.generation)
}

/// Why the wanted picture can't show, once that is known.
pub fn failure() -> Option<String> {
   match &state().status {
      Status::Failed(why) => Some(why.clone()),
      _ => None,
   }
}

/// What `state` reports as the wallpaper: its URL, path or `data:<mime>`.
pub fn label() -> Option<String> {
   state().wanted.as_ref().map(|wanted| wanted.source.label())
}

/// The theme showing wants `wallpaper`, `None` for none. Cheap when nothing
/// changed; called under `mana_theme`'s lock, so it never calls back into it
/// or into the plugin engine.
pub fn themed(wallpaper: Option<&Wallpaper>) {
   let request = wallpaper.and_then(Request::of_theme);
   let mut state = state();
   if let Some((plugin, _)) = &state.plugin {
      let plugin = plugin.clone();
      // A stopped plugin's picture goes; asking the engine happens off this
      // lock and thread.
      let _ = std::thread::Builder::new()
         .name("sunbird-wallpaper-owner".to_owned())
         .spawn(move || {
            if !plugin_running(&plugin) {
               clear_plugin_of(&plugin);
            }
         });
   }
   let same = match (&state.theme, &request) {
      (Some(a), Some(b)) => a.same(b),
      (None, None) => true,
      _ => false,
   };
   if same {
      return;
   }
   state.theme = request;
   want(&mut state);
   drop(state);
}

/// Whether plugin `name` is on.
pub fn plugin_running(name: &str) -> bool {
   phoenix_runtime::plugins()
      .iter()
      .any(|plugin| plugin.name == name && plugin.state.is_on())
}

fn clear_plugin_of(plugin: &str) {
   let mut state = state();
   if state
      .plugin
      .as_ref()
      .is_some_and(|(owner, _)| owner == plugin)
   {
      state.plugin = None;
      want(&mut state);
   }
   drop(state);
}

/// `plugin` shows `request` instead of the theme's picture.
pub fn set_plugin(plugin: &str, request: Request) {
   let mut state = state();
   state.plugin = Some((plugin.to_owned(), request));
   want(&mut state);
   drop(state);
}

/// Drops a plugin's picture, back to the theme's.
pub fn clear_plugin() {
   let mut state = state();
   if state.plugin.take().is_some() {
      want(&mut state);
   }
}

/// Starts loading whatever should show now, if it changed.
fn want(state: &mut State) {
   let wanted = state
      .plugin
      .as_ref()
      .map(|(_, request)| request.clone())
      .or_else(|| state.theme.clone());
   let same = match (&state.wanted, &wanted) {
      (Some(a), Some(b)) => a.same(b),
      (None, None) => true,
      _ => false,
   };
   if same {
      return;
   }
   state.generation += 1;
   state.wanted.clone_from(&wanted);
   MISSED.store(0, Ordering::Release);
   let Some(request) = wanted else {
      state.status = Status::Idle;
      set_shown(None);
      super::notify();
      return;
   };
   state.status = Status::Loading;
   let generation = state.generation;
   if let Err(err) = std::thread::Builder::new()
      .name("sunbird-wallpaper".to_owned())
      .spawn(move || load_and_show(generation, &request))
   {
      state.status = Status::Failed(format!("couldn't start loading it: {err}"));
   }
}

fn load_and_show(generation: u64, request: &Request) {
   let hooks = super::d3d::install();
   let loaded = hooks.and_then(|()| load(request));
   let overlays = if loaded.is_ok() {
      overlays(&request.layers)
   } else {
      Vec::new()
   };
   let mut state = state();
   if state.generation != generation {
      return;
   }
   match loaded {
      Ok(picture) => {
         log::info!(
            "backdrop: wallpaper {} ready, {}x{} with {} frame(s)",
            request.source.label(),
            picture.width,
            picture.height,
            picture.frames.len()
         );
         let tint = average(&picture, request.opacity);
         set_shown(Some(Arc::new(Shown {
            generation,
            picture,
            size: request.size,
            position: request.position,
            opacity: request.opacity,
            started: Instant::now(),
            tint,
            overlays,
         })));
         state.status = Status::Ready;
         drop(state);
         // Popouts are laid over the picture's tint once it is known.
         super::notify();
         if shown().is_some_and(|shown| shown.picture.animated()) {
            super::animate(true);
         } else {
            keep_moving(generation);
         }
         crate::modal::force_redraw();
      },
      Err(why) => {
         log::warn!("backdrop: wallpaper {}: {why}", request.source.label());
         state.status = Status::Failed(why);
         set_shown(None);
         drop(state);
         super::notify();
      },
   }
}

/// Loads the pictures of `layers`. One that can't be is left out.
fn overlays(layers: &[Layer]) -> Vec<Overlay> {
   let (width, height, scale) = super::screen();
   #[expect(clippy::cast_precision_loss, reason = "screen sides are exact in f32")]
   let window = Window {
      width: width as f32,
      height: height as f32,
      scale,
   };
   let moves = super::moves();
   let read = |layer: &Layer| -> Result<Picture, String> {
      let [_, _, wide, high] = layer.place(window);
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a float cast saturates, and the picture's side is limited after"
      )]
      let side = (wide.max(high) * layer.largest()).ceil() as u32;
      let mut picture = match &layer.image {
         ThemeImage::Url(url) => {
            let bytes = phoenix_runtime::fetch::get(url).map_err(|err| err.to_string())?;
            decode::decode_for(&bytes, side)
         },
         ThemeImage::Data(image) => decode::decode_for(&image.bytes, side),
      }
      .map_err(|err| err.to_string())?;
      // They move by the theme's keyframes alone.
      picture.frames.truncate(1);
      for frame in &mut picture.frames {
         decode::premultiply(&mut frame.rgba);
      }
      Ok(picture)
   };
   layers
      .iter()
      .filter_map(|layer| {
         let picture = read(layer)
            .inspect_err(|why| log::warn!("backdrop: a picture over the wallpaper: {why}"))
            .ok()?;
         let mut layer = layer.clone();
         if !moves {
            layer.motion = None;
         }
         Some(Overlay { picture, layer })
      })
      .collect()
}

/// The generation whose layers move, 0 for none.
static MOVING: AtomicU64 = AtomicU64::new(0);

/// In how many milliseconds the layers showing look different, while they
/// move.
pub fn next_beat() -> Option<u32> {
   let moving = MOVING.load(Ordering::Acquire);
   if moving == 0 {
      return None;
   }
   let shown = shown().filter(|shown| shown.generation == moving)?;
   let beat = shown.beat_ms()?;
   u32::try_from(beat - shown.shown_ms() % beat).ok()
}

/// Keeps window frames coming for the layers of `generation` while it shows,
/// and only while a window can be seen.
fn keep_moving(generation: u64) {
   /// How often the windows are looked at.
   const LOOK: Duration = Duration::from_millis(500);
   let now = move || shown().is_some_and(|shown| shown.generation == generation);
   if !shown().is_some_and(|shown| shown.generation == generation && shown.beat_ms().is_some()) {
      return;
   }
   let spawned = std::thread::Builder::new()
      .name("sunbird-wallpaper-layers".to_owned())
      .spawn(move || {
         let mut moving = false;
         while now() {
            let seen = super::in_sight();
            if seen {
               MOVING.store(generation, Ordering::Release);
               // Each time: an older generation's thread may just have let the
               // frames stop.
               crate::frames::set_animating_by(Animator::Layers, true);
               if !moving {
                  crate::modal::force_redraw();
               }
            } else if moving {
               MOVING.store(0, Ordering::Release);
               crate::frames::set_animating_by(Animator::Layers, false);
            }
            moving = seen;
            std::thread::sleep(LOOK);
         }
         // A newer generation's layers may move already.
         if MOVING
            .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
         {
            crate::frames::set_animating_by(Animator::Layers, false);
         }
      });
   if let Err(err) = spawned {
      log::warn!("backdrop: the wallpaper's layers stay still: {err}");
   }
}

fn read_file(path: &PathBuf) -> Result<Vec<u8>, String> {
   let size = std::fs::metadata(path)
      .map_err(|err| format!("{}: {err}", path.display()))?
      .len();
   if size > MAX_FILE_BYTES {
      return Err(format!("{} is larger than {MAX_FILE_BYTES} bytes", path.display()));
   }
   std::fs::read(path).map_err(|err| format!("{}: {err}", path.display()))
}

fn fetch(url: &str) -> Result<Arc<Vec<u8>>, String> {
   if let Some((at, bytes)) = FETCHED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      && at == url
   {
      return Ok(Arc::clone(bytes));
   }
   let bytes = Arc::new(phoenix_runtime::fetch::get(url).map_err(|err| err.to_string())?);
   *FETCHED.lock().unwrap_or_else(PoisonError::into_inner) =
      Some((url.to_owned(), Arc::clone(&bytes)));
   Ok(bytes)
}

/// Fetches, decodes and filters `request`'s picture into premultiplied
/// frames.
pub fn load(request: &Request) -> Result<Picture, String> {
   let bytes = match &request.source {
      Source::Url(url) => fetch(url)?,
      Source::Data(image) => Arc::new(image.bytes.clone()),
      Source::File(path) => Arc::new(read_file(path)?),
   };
   let mut picture = decode::decode(&bytes).map_err(|err| err.to_string())?;
   let blur = blur_in_picture(request.filter.blur, request.size, &picture);
   decode::apply_filter(&mut picture, request.filter, blur);
   for frame in &mut picture.frames {
      decode::premultiply(&mut frame.rgba);
   }
   Ok(picture)
}

/// A CSS `blur()` radius in the picture's own pixels, for a window the size
/// of the main screen: CSS pixels times the display scale, over how much the
/// picture is scaled to fill it.
fn blur_in_picture(css_px: f32, size: WallpaperSize, picture: &Picture) -> f32 {
   if css_px <= 0.0 {
      return 0.0;
   }
   let (screen_w, screen_h, scale) = super::screen();
   #[expect(clippy::cast_precision_loss, reason = "picture and screen sides are far below 2^24, exact in f32")]
   let (sx, sy) = {
      let (w, h) = (picture.width as f32, picture.height as f32);
      (screen_w as f32 / w, screen_h as f32 / h)
   };
   let fill = match size {
      WallpaperSize::Cover => sx.max(sy),
      WallpaperSize::Contain => sx.min(sy),
   };
   if fill <= 0.0 {
      return css_px;
   }
   css_px * scale / fill
}

/// The painter drew generation `generation` under the surfaces.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn painted(generation: u64) {
   MISSED.store(0, Ordering::Relaxed);
   if PAINTED.swap(generation, Ordering::AcqRel) != generation {
      log::info!("backdrop: wallpaper drawn under the window");
      super::notify();
      // The first paint may cover only the damaged part of the window.
      crate::mana_theme::repaint_all();
   }
}

/// The painter couldn't draw generation `generation`.
pub fn paint_failed(generation: u64, why: &str) {
   let mut state = state();
   if state.generation != generation || matches!(state.status, Status::Failed(_)) {
      return;
   }
   log::warn!("backdrop: wallpaper can't be drawn: {why}");
   state.status = Status::Failed(why.to_owned());
   drop(state);
   set_shown(None);
   super::notify();
}

/// An outermost renderer draw ended; `cleared` says whether a hooked clear
/// ran in it. A picture never painted after [`MISSED_DRAWS`] such draws in a
/// row counts as undrawable, so the surfaces stay opaque and say why.
pub fn draw_ended(cleared: bool) {
   let Some(shown) = shown() else {
      return;
   };
   if cleared || PAINTED.load(Ordering::Acquire) == shown.generation {
      MISSED.store(0, Ordering::Relaxed);
      return;
   }
   if MISSED.fetch_add(1, Ordering::Relaxed) + 1 == MISSED_DRAWS {
      paint_failed(
         shown.generation,
         "Discord's renderer doesn't clear its window through the Direct3D calls Cindercord \
          hooks",
      );
   }
}

/// Shows `picture` as is (already premultiplied), for tests of the painter.
#[cfg(test)]
#[cfg_attr(not(windows), allow(dead_code))]
#[expect(
   clippy::significant_drop_tightening,
   reason = "as in load_and_show, the picture is set under the state lock so a newer generation can't be overwritten"
)]
pub fn show_for_test(
   picture: Picture,
   size: WallpaperSize,
   position: [f32; 2],
   opacity: f32,
   overlays: Vec<Overlay>,
) -> u64 {
   let mut state = state();
   state.generation += 1;
   state.status = Status::Ready;
   let generation = state.generation;
   let tint = average(&picture, opacity);
   set_shown(Some(Arc::new(Shown {
      generation,
      picture,
      size,
      position,
      opacity,
      started: Instant::now(),
      tint,
      overlays,
   })));
   generation
}

#[cfg(test)]
mod tests {
   use super::*;

   fn picture(width: u32, height: u32) -> Picture {
      Picture {
         width,
         height,
         frames: vec![decode::Frame {
            rgba:     vec![255; (width * height * 4) as usize],
            delay_ms: 0,
         }],
      }
   }

   #[test]
   fn requests_compare_by_content() {
      let image = Arc::new(DataImage {
         mime:     "image/png".to_owned(),
         kind:     phoenix_themes::ImageKind::Png,
         bytes:    vec![1, 2, 3],
         size:     None,
         animated: false,
      });
      let a = Request {
         source:   Source::Data(Arc::clone(&image)),
         filter:   WallpaperFilter::default(),
         size:     WallpaperSize::Cover,
         position: [0.5, 0.5],
         opacity:  1.0,
         layers:   Vec::new(),
      };
      let mut b = a.clone();
      b.source = Source::Data(Arc::new((*image).clone()));
      assert!(a.same(&b));
      b.position = [0.0, 0.5];
      assert!(!a.same(&b));
      assert_eq!(a.source.label(), "data:image/png");
   }

   #[test]
   fn blur_scales_to_picture_pixels() {
      let (sw, sh, scale) = super::super::screen();
      // A picture twice the screen's size is shown at half size, so a blur
      // covers twice as many of its own pixels.
      let big = picture(sw * 2, sh * 2);
      let blur = blur_in_picture(10.0, WallpaperSize::Cover, &big);
      assert!(20.0f32.mul_add(-scale, blur).abs() < 0.01, "{blur}");
      assert!(blur_in_picture(0.0, WallpaperSize::Cover, &big).abs() < f32::EPSILON);
   }
}
