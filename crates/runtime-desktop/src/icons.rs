//! Plugin SVG icons for Desktop Phoenix.
//!
//! GPUI's `svg().path(path)` loads its bytes through Discord's asset loader
//! and fills the shape with the element's text color. Plugins hand the runtime
//! SVG source, which [`register`] files under a `sunbird/icons/` path, and the
//! hooked loader answers those paths with the source, in a `Vec` from Discord's
//! own allocator, which Discord frees when it is done.

use std::{
   collections::HashMap,
   sync::{
      Arc,
      LazyLock,
      OnceLock,
      PoisonError,
      RwLock,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::IconSpec;
use phoenix_sigs::locate::svg::asset_load;

use crate::{
   gpui,
   icon_packs,
};

/// What the loader returns: `Vec<u8>` as `{cap, ptr, len}`, or `NOT_FOUND` in
/// the first word.
#[repr(C)]
struct Loaded {
   cap: usize,
   ptr: *mut u8,
   len: usize,
}

type AssetLoadFn = unsafe extern "C" fn(*mut Loaded, *const u8, usize) -> *mut Loaded;

/// `Svg::path`'s signature: `(sret, svg, path ptr, path len) -> Svg`.
type SvgPathFn = unsafe extern "C" fn(*mut u8, *mut u8, *const u8, usize) -> *mut u8;

static ORIG_SVG_PATH: OnceLock<SvgPathFn> = OnceLock::new();

const PREFIX: &str = "sunbird/icons/";
const PICTURES: &str = "sunbird/pictures/";
/// Bytes of plugins' pictures held at once.
const MAX_PICTURES: usize = 128 * 1024 * 1024;
/// Longest accepted icon value.
pub const MAX_SVG: usize = 64 * 1024;
const MAX_ICONS: usize = 1024;

static ORIG_LOAD: OnceLock<AssetLoadFn> = OnceLock::new();
/// SVG source by asset path.
type Icons = HashMap<&'static str, Box<[u8]>>;

/// Pictures by asset path, the newest last.
static HELD: RwLock<Vec<(String, Arc<[u8]>)>> = RwLock::new(Vec::new());

static ICONS: LazyLock<RwLock<Icons>> = LazyLock::new(|| RwLock::new(HashMap::new()));

pub const IMAGES: &str = "sunbird/images/";
/// A theme's background images by asset path.
pub type ThemeImages = Vec<(String, Arc<[u8]>)>;

static THEME_IMAGES: RwLock<ThemeImages> = RwLock::new(Vec::new());

/// The asset path `bytes` have as a theme's image, named for its contents, as
/// GPUI keeps the picture of a path it decoded once.
pub fn image_path(bytes: &[u8]) -> String {
   format!("{IMAGES}{:016x}", fnv1a(bytes))
}

/// Serves `images` at their [`image_path`]s, in place of the theme's before.
pub fn set_images(images: ThemeImages) {
   *THEME_IMAGES.write().unwrap_or_else(PoisonError::into_inner) = images;
}

/// Whether plugin icons can be loaded and drawn.
pub fn ready() -> bool {
   ORIG_LOAD.get().is_some() && gpui::svg_ready()
}

/// Files `svg` under a path named for its contents and returns the path, or
/// nothing when icons cannot be drawn or the source is unusable.
pub fn register(svg: &str) -> Option<&'static str> {
   if !ready() || svg.is_empty() || svg.len() > MAX_SVG || !svg.contains("<svg") {
      return None;
   }
   let path = format!("{PREFIX}{:016x}.svg", fnv1a(svg.as_bytes()));
   let mut icons = ICONS.write().unwrap_or_else(PoisonError::into_inner);
   if let Some((&known, _)) = icons.get_key_value(path.as_str()) {
      return Some(known);
   }
   if icons.len() >= MAX_ICONS {
      return None;
   }
   let path = gpui::intern_str(&path);
   icons.insert(path, svg.as_bytes().into());
   drop(icons);
   Some(path)
}

/// Whether `path` of [`show_picture`] is still kept.
pub fn shows_picture(path: &str) -> bool {
   let held = HELD.read().unwrap_or_else(PoisonError::into_inner);
   held.iter().any(|(known, _)| known == path)
}

/// Keeps `bytes`, an encoded picture, and returns the path GPUI's `img()`
/// draws it from, or nothing when Discord's loader is not hooked.
pub fn show_picture(bytes: Vec<u8>) -> Option<String> {
   ORIG_LOAD.get()?;
   let path = format!("{PICTURES}{:016x}-{:x}", fnv1a(&bytes), bytes.len());
   let mut held = HELD.write().unwrap_or_else(PoisonError::into_inner);
   held.retain(|(known, _)| *known != path);
   let mut total = bytes.len();
   held.push((path.clone(), bytes.into()));
   // Newest last: keeps the newest ones that fit.
   let mut keep = held.len() - 1;
   while keep > 0 && total + held[keep - 1].1.len() <= MAX_PICTURES {
      keep -= 1;
      total += held[keep].1.len();
   }
   held.drain(..keep);
   drop(held);
   Some(path)
}

/// The first `fill="#rrggbb"` in `svg` as opaque ARGB. GPUI draws an SVG as
/// one shape tinted a single color, so a page icon takes its own fill the way
/// phones, which show the SVG as an image, already draw it.
pub fn fill(svg: &str) -> Option<u32> {
   first_color(svg, "fill").map(|(_, color)| color)
}

/// `svg`'s first `fill="#rrggbb"` shapes and its first `stroke="#rrggbb"`
/// lines apart, each with its color, for a tint to draw one over the other.
pub fn layers(svg: &str) -> Option<[(IconSpec, u32); 2]> {
   let (fill, stroke) = (first_color(svg, "fill")?, first_color(svg, "stroke")?);
   // The tint carries each color's opacity, so the shapes it masks keep none.
   let opaque = ["fill", "stroke"]
      .into_iter()
      .fold(svg.to_owned(), |svg, name| {
         let element = colored(&svg, name).and_then(|element| {
            let (head, rest) = element.split_once(&format!(" {name}-opacity=\""))?;
            Some((element, format!("{head}{}", rest.split_once('"')?.1)))
         });
         match element {
            Some((element, opaque)) => svg.replacen(element, &opaque, 1),
            None => svg,
         }
      });
   let without = |name: &str, hex: &str| {
      let set = format!("{name}=\"#{hex}\"");
      IconSpec::Svg(opaque.replace(&set, &format!("{name}=\"none\"")))
   };
   Some([
      (without("fill", fill.0), stroke.1),
      (without("stroke", stroke.0), fill.1),
   ])
}

/// The shape of an icon that names one of Discord's colors in its `class`,
/// like `status-danger`, apart from the rest of it, with that color. GPUI
/// draws an SVG in one color, so a red slash takes a second drawing.
pub fn marked(icon: &IconSpec) -> Option<(IconSpec, IconSpec, u32)> {
   let IconSpec::Svg(svg) = icon else {
      return None;
   };
   let (rest, mark, token) = split_mark(svg)?;
   let color = crate::mana_theme::read_token(token)
      .map(crate::mana_theme::color_to_argb)
      .or_else(|| first_color(&mark, "fill").map(|(_, color)| color))?;
   Some((IconSpec::Svg(rest), IconSpec::Svg(mark), color))
}

/// A lower and an upper shape, each with the color it has, if any.
type Stacked = ((String, Option<u32>), (String, Option<u32>));

/// `svg`'s two shapes in the order it draws them, each with its own color
/// unless it takes its row's. A shape's color is that of its `class`, or its
/// `fill` when Discord names none so. One of them has a class.
pub fn stacked(svg: &str) -> Option<Stacked> {
   let color = |shape: &str, class: &str| {
      crate::mana_theme::read_token(class)
         .map(crate::mana_theme::color_to_argb)
         .or_else(|| fill(shape))
   };
   let (rest, first, class) = split_mark(svg)?;
   if let Some((left, second, over)) = split_mark(&rest) {
      if has_shape(&left) {
         return None;
      }
      let (lower, upper) = (color(&first, class), color(&second, over)?);
      return Some(((first, lower), (second, Some(upper))));
   }
   // The rest reads as `svg` up to where the shape was.
   let at = svg[..svg.find(" class=\"")?].rfind('<')?;
   let under = draws(&rest[rest.find('>')? + 1..at]);
   let over = draws(&rest[at..]);
   let (plain, marked) = (fill(&rest), color(&first, class)?);
   match (under, over) {
      (true, false) => Some(((rest, plain), (first, Some(marked)))),
      (false, true) => Some(((first, Some(marked)), (rest, plain))),
      _ => None,
   }
}

/// Whether `part` of an SVG draws anything past the masks it opens with.
fn draws(mut part: &str) -> bool {
   part = part.trim_start();
   while let Some((_, after)) = part
      .starts_with("<mask")
      .then(|| part.split_once("</mask>"))
      .flatten()
   {
      part = after.trim_start();
   }
   part.starts_with('<') && !part.starts_with("</")
}

/// Whether `svg` has anything in it.
fn has_shape(svg: &str) -> bool {
   svg.split_once('>')
      .is_some_and(|(_, inside)| !inside.trim_start().starts_with("</svg"))
}

/// `svg` without its first element of a `class`, that element in an SVG of its
/// own, and the class.
fn split_mark(svg: &str) -> Option<(String, String, &str)> {
   let at = svg.find(" class=\"")?;
   let start = svg[..at].rfind('<')?;
   let end = at + svg[at..].find("/>")? + 2;
   let element = &svg[start..end];
   let token = svg[at + 8..].split_once('"')?.0;
   let open = &svg[..=svg.find('>')?];
   (start >= open.len()).then(|| {
      (
         format!("{}{}", &svg[..start], &svg[end..]),
         format!("{open}{element}</svg>"),
         token,
      )
   })
}

/// The width an icon's `<svg>` asks for, in pixels, when it isn't the size of
/// Discord's own.
pub fn width(icon: &IconSpec) -> Option<f32> {
   let IconSpec::Svg(svg) = icon else {
      return None;
   };
   let open = &svg[..svg.find('>')?];
   let (_, width) = open.split_once(" width=\"")?;
   let width = width.split_once('"')?.0.parse::<f32>().ok()?;
   (8.0..=32.0).contains(&width).then_some(width)
}

/// The opening tag of the element `svg`'s first `name="#"` is in.
fn colored<'s>(svg: &'s str, name: &str) -> Option<&'s str> {
   let at = svg.find(&format!("{name}=\"#"))?;
   let element = &svg[svg[..at].rfind('<')?..];
   Some(element.split_once('>').map_or(element, |(tag, _)| tag))
}

/// `svg`'s first `name="#rrggbb"`, as its digits and as ARGB with that
/// element's `name-opacity`.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "the opacity is clamped to 0..=1 first, so the alpha is 0..=255"
)]
fn first_color<'s>(svg: &'s str, name: &str) -> Option<(&'s str, u32)> {
   let (_, rest) = svg.split_once(&format!("{name}=\"#"))?;
   let hex = rest
      .get(..6)
      .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))?;
   if rest.as_bytes().get(6) != Some(&b'"') {
      return None;
   }
   u32::from_str_radix(hex, 16).ok().map(|rgb| {
      let alpha = colored(svg, name)
         .unwrap_or_default()
         .split_once(&format!("{name}-opacity=\""))
         .and_then(|(_, rest)| rest.split_once('"'))
         .and_then(|(opacity, _)| opacity.parse::<f32>().ok())
         .map_or(0xFF, |opacity| {
            (opacity.clamp(0.0, 1.0) * 255.0).round() as u32
         });
      (hex, alpha << 24 | rgb)
   })
}

/// The asset path GPUI's `svg()` draws `icon` from: a plugin's SVG source
/// filed by [`register`], or one of Discord's own `icons/<Name>.svg` Mana
/// icons. URL icons have none.
pub fn path(icon: &IconSpec) -> Option<&'static str> {
   match icon {
      IconSpec::Svg(svg) => register(svg),
      IconSpec::Mana(name) => {
         let name = crate::context_menu::mana_name(name)?;
         ready().then(|| gpui::intern_str(&format!("icons/{name}.svg")))
      },
      IconSpec::Url(_) => None,
   }
}

fn fnv1a(bytes: &[u8]) -> u64 {
   bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
      (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
   })
}

/// Resolves the `Img` builders, then hooks Discord's asset loader during
/// [`crate::prepare`] once [`gpui::locate_svg`] found the `Svg` builders.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   // Images don't need `Svg`, so they still draw when its locator misses.
   gpui::locate_img(ix);
   if !gpui::svg_ready() {
      return;
   }
   let found = crate::located::get("svg::asset_load", || asset_load(ix));
   let load = match found {
      Ok(load) => load,
      Err(err) => {
         log::warn!("desktop icons: {err}, icons fall back to text");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute; `load_detour`
   // has the loader's `(sret, path ptr, path len)` signature (adapted via
   // `sret_callee`/`sret_caller` on arm64).
   if let Some(orig) = unsafe {
      crate::hook_sret::<AssetLoadFn>(
         image,
         load,
         load_detour as *const () as usize,
         "desktop icons: asset loader hook failed",
      )
   } {
      let _ = ORIG_LOAD.set(orig);
      log::info!("desktop icons: hooked the asset loader @ {load:#x}");
   }
   // `Svg::path` is where Mana icons are resolved, before the asset loader,
   // and the pack paths it hands out are served by the loader hook above.
   if ORIG_LOAD.get().is_some()
      && let Some(target) = crate::gpui::svg_path_target()
      && let Some(orig) = unsafe {
         crate::hook_sret::<SvgPathFn>(
            image,
            target,
            svg_path_detour as *const () as usize,
            "desktop icons: Svg::path hook failed",
         )
      }
   {
      let _ = ORIG_SVG_PATH.set(orig);
      log::info!("desktop icons: hooked Svg::path @ {target:#x}");
   }
}

/// Draws another icon in place of a Mana one. `Svg::path` gets a pack icon's
/// asset path, which [`load_detour`] serves, or that of the online status
/// ([`crate::plain_status_icons`]).
unsafe extern "C" fn svg_path_detour(
   sret: *mut u8,
   svg: *mut u8,
   path: *const u8,
   len: usize,
) -> *mut u8 {
   if !path.is_null() && (1..200).contains(&len) {
      // SAFETY: `Svg::path` gets `len` bytes of UTF-8.
      let text = unsafe { std::slice::from_raw_parts(path, len) };
      if let Ok(text) = std::str::from_utf8(text)
         && let Some(packed) = crate::plain_status_icons::shown(text)
            .or_else(|| icon_packs::path(&mana_icon(text)?))
      {
         let Some(orig) = ORIG_SVG_PATH.get().copied() else {
            return sret;
         };
         // SAFETY: forwards the builder's arguments with the other icon's path.
         return unsafe { orig(sret, svg, packed.as_ptr(), packed.len()) };
      }
   }
   let Some(orig) = ORIG_SVG_PATH.get().copied() else {
      return sret;
   };
   // SAFETY: forwards the builder's arguments.
   unsafe { orig(sret, svg, path, len) }
}

unsafe extern "C" fn load_detour(sret: *mut Loaded, path: *const u8, len: usize) -> *mut Loaded {
   if !path.is_null() && len > PREFIX.len() && len < 256 && !sret.is_null() {
      // SAFETY: the loader's path, `len` bytes of UTF-8.
      let bytes = unsafe { std::slice::from_raw_parts(path, len) };
      let text = std::str::from_utf8(bytes).ok();
      // A pack icon, filed under [`icon_packs::PACK`] by `Svg::path`, after
      // the generation that keeps a switched pack's paths apart.
      if let Some(owned) = text
         .and_then(|path| path.strip_prefix(icon_packs::PACK))
         .and_then(|rest| rest.split_once('/').map(|(_, name)| name))
         .and_then(icon_packs::icon)
         .and_then(|svg| to_host(&svg))
      {
         // SAFETY: `sret` is the loader's result slot.
         unsafe { sret.write(owned) };
         return sret;
      }
      let copy = text.and_then(|path| {
         if path.starts_with(PREFIX) {
            copy_icon(path)
         } else if path.starts_with(PICTURES) {
            copy_picture(path)
         } else if path.starts_with(IMAGES) {
            copy_image(path)
         } else {
            None
         }
      });
      if let Some(owned) = copy {
         // SAFETY: `sret` is the loader's result slot.
         unsafe { sret.write(owned) };
         return sret;
      }
   }
   let Some(orig) = ORIG_LOAD.get().copied() else {
      return sret;
   };
   // SAFETY: forwards the loader's arguments.
   unsafe { orig(sret, path, len) }
}

/// The Phoenix name of a Mana icon path, `icons/AngleBrackets.svg` to
/// `ic_mana_angle_brackets`.
fn mana_icon(path: &str) -> Option<String> {
   let name = path.strip_prefix("icons/")?.strip_suffix(".svg")?;
   Some(phoenix_themes::icon_name(name))
}

/// The icon at `path` in a fresh `Vec` from Discord's allocator.
fn copy_icon(path: &str) -> Option<Loaded> {
   let svg = ICONS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .get(path)?
      .clone();
   to_host(&svg)
}

/// The picture at `path` in a fresh `Vec` from Discord's allocator.
fn copy_picture(path: &str) -> Option<Loaded> {
   let picture = HELD
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find(|(known, _)| known == path)
      .map(|(_, bytes)| Arc::clone(bytes))?;
   crate::mana_icons::picture_asked(path);
   to_host(&picture)
}

/// The theme's image at `path` in a fresh `Vec` from Discord's allocator.
fn copy_image(path: &str) -> Option<Loaded> {
   let bytes = THEME_IMAGES
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find_map(|(known, bytes)| (known == path).then(|| Arc::clone(bytes)))?;
   to_host(&bytes)
}

/// `bytes` in a fresh `Vec` from Discord's allocator.
fn to_host(bytes: &[u8]) -> Option<Loaded> {
   let ptr = gpui::host_alloc(bytes.len().max(1), 1)?;
   // SAFETY: `ptr` holds `bytes.len()` fresh bytes.
   unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
   Some(Loaded {
      cap: bytes.len(),
      ptr,
      len: bytes.len(),
   })
}

#[cfg(test)]
mod tests {
   #[test]
   fn a_shape_with_a_class_is_drawn_apart() {
      let svg = concat!(
         r#"<svg width="24" viewBox="0 0 24 24"><path fill="currentColor" d="M1"/>"#,
         r##"<path class="status-danger" fill="#f23f43" d="M2"/></svg>"##,
      );
      assert_eq!(
         super::split_mark(svg),
         Some((
            r#"<svg width="24" viewBox="0 0 24 24"><path fill="currentColor" d="M1"/></svg>"#
               .to_owned(),
            concat!(
               r#"<svg width="24" viewBox="0 0 24 24">"#,
               r##"<path class="status-danger" fill="#f23f43" d="M2"/></svg>"##,
            )
            .to_owned(),
            "status-danger",
         ))
      );
      assert_eq!(
         super::split_mark(r#"<svg class="a"><path d="M1"/></svg>"#),
         None
      );
      let icon = phoenix_runtime::IconSpec::Svg(svg.to_owned());
      assert_eq!(super::width(&icon), Some(24.0));
   }

   #[test]
   fn two_colors_stack_one_shape_on_the_other() {
      let svg = |shapes: &str| format!(r#"<svg viewBox="0 0 18 18">{shapes}</svg>"#);
      let disc = r#"<circle r="8"/>"#;
      let top = r##"<circle class="top" r="3" fill="#000000"/>"##;
      assert_eq!(
         super::stacked(&svg(&format!("{disc}{top}"))),
         Some(((svg(disc), None), (svg(top), Some(0xFF00_0000))))
      );
      let red = r##"<circle class="under" r="8" fill="#f23f43"/>"##;
      assert_eq!(
         super::stacked(&svg(&format!("{red}{top}"))),
         Some(((svg(red), Some(0xFFF2_3F43)), (svg(top), Some(0xFF00_0000))))
      );
      assert_eq!(super::stacked(&svg(disc)), None);
      assert_eq!(super::stacked(&svg(top)), None);
      assert_eq!(super::stacked(&svg(&format!("{disc}{red}{top}"))), None);
   }

   #[test]
   fn a_shape_with_a_class_stays_under_what_is_drawn_after_it() {
      let svg = |shapes: &str| format!(r#"<svg viewBox="0 0 18 18">{shapes}</svg>"#);
      let red = r##"<circle class="under" r="8" fill="#f23f43"/>"##;
      let plain = r#"<path d="M1"/>"#;
      let white = r##"<path fill="#ffffff" d="M1"/>"##;
      let mask = r#"<mask id="gap"><path d="M2"/></mask>"#;
      assert_eq!(
         super::stacked(&svg(&format!("{red}{plain}"))),
         Some(((svg(red), Some(0xFFF2_3F43)), (svg(plain), None)))
      );
      assert_eq!(
         super::stacked(&svg(&format!("{red}{white}"))),
         Some((
            (svg(red), Some(0xFFF2_3F43)),
            (svg(white), Some(0xFFFF_FFFF))
         ))
      );
      assert_eq!(
         super::stacked(&svg(&format!("{mask}{red}{plain}"))),
         Some((
            (svg(red), Some(0xFFF2_3F43)),
            (svg(&format!("{mask}{plain}")), None)
         ))
      );
      assert_eq!(super::stacked(&svg(&format!("{plain}{red}{plain}"))), None);
   }

   #[test]
   fn fill_reads_the_first_hex_fill() {
      assert_eq!(
         super::fill(r##"<svg><path fill="#23a55a" d="M0"/></svg>"##),
         Some(0xFF23_A55A)
      );
      assert_eq!(super::fill(r#"<svg><path fill="red" d="M0"/></svg>"#), None);
      assert_eq!(super::fill(r##"<svg fill="#fff"/>"##), None);
      assert_eq!(super::fill("<svg/>"), None);
   }

   #[test]
   fn layers_leave_other_elements_their_opacity() {
      let svg = r##"<svg><path fill="none" fill-opacity="0.2"/><path fill="#ff0000" fill-opacity="0.5"/><path stroke="#00ff00"/></svg>"##;
      let [(lines, green), (shapes, red)] = super::layers(svg).unwrap();
      assert_eq!((green, red), (0xFF00_FF00, 0x80FF_0000));
      for layer in [lines, shapes] {
         let phoenix_runtime::IconSpec::Svg(svg) = layer else {
            panic!("a layer is an SVG");
         };
         assert!(
            svg.contains(r#"fill-opacity="0.2""#) && !svg.contains("0.5"),
            "{svg}"
         );
      }
   }
}
