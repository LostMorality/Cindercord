//! Plugin icons and text after the author's name in message headers
//! (`phoenix.ui.addMessageHeaderDecoration`) on Desktop Phoenix.
//!
//! Headers are Discord's own `Rc<Node>` trees, not GPUI elements. Each display
//! mode's header row adds the name wrapper with one `child_node` call, found by
//! [`header::message_header`]; those calls are pointed at [`name_detour`],
//! which adds the decorations' icons as Discord's node SVG leaves right after,
//! and their text as nodes of its own ([`header::node_text`]).
//!
//! The header only knows the message id, so a worker looks its author up in
//! Phoenix's message store once per message.
//!
//! A message tint also colors the name: the name producer takes the role color
//! as an argument ([`header::name_color`]), which a detour swaps for the tint.

use std::{
   collections::HashSet,
   ffi::c_void,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::Decoration;
#[cfg(x86_desktop)]
use phoenix_sigs::locate::message_time::RowList;
use phoenix_sigs::locate::{
   Frame,
   header,
};

#[cfg(x86_desktop)] use crate::gpui::SharedString;
use crate::{
   accessories::{
      self,
      RenderedAccessory,
      redraw,
   },
   cache::BoundedCache,
   gpui::{
      NodeStyleFn,
      Style,
   },
   members::{
      HEADERS,
      MIN_SNOWFLAKE,
   },
};

/// `child_node(node, child) -> node`, `Rc<Node>` handles in and out.
type ChildNodeFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
/// `svg_new(out, path ptr, path len, size)`, writing a node SVG leaf.
type SvgNewFn = unsafe extern "C" fn(*mut u8, *const u8, usize, f32) -> *mut u8;
/// `push_svg(node, &leaf) -> node`, moving the leaf into a child.
type PushSvgFn = unsafe extern "C" fn(*mut c_void, *mut u8) -> *mut c_void;
/// `node_new() -> node`.
type NodeNewFn = unsafe extern "C" fn() -> *mut c_void;
/// `text_color(node, rgba) -> node`.
type TextColorFn = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
/// `push_text(node, &text) -> node`, moving the text into a child.
type PushTextFn = unsafe extern "C" fn(*mut c_void, *const SmolStr) -> *mut c_void;
/// `typography(node, style) -> node`.
type TypographyFn = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
/// `style_mut(&mut node) -> &mut StyleRefinement`.
type RefineFn = unsafe extern "C" fn(*mut *mut c_void) -> *mut u8;
/// `scale(px) -> px`.
type ScaleFn = unsafe extern "C" fn(f32) -> f32;
/// `skip_second() -> bool` of an inlined scale.
type SkipFn = unsafe extern "C" fn() -> bool;
/// `read(setting) -> f32` of an inlined scale.
type ReadFn = unsafe extern "C" fn(*const c_void) -> f32;
/// `line_height(node, px) -> node`.
type LineHeightFn = unsafe extern "C" fn(*mut c_void, f32) -> *mut c_void;

/// Room for the leaf, which is 0x38 bytes on builds so far; a larger one turns
/// the feature off.
const LEAF_WORDS: usize = 32;
/// The box each header icon gets, in px, where the name's line height
/// ([`header::NameStyle::height`]) is unknown. Icons get the line height
/// itself: a taller box made the row taller than the name, which the row then
/// centred at a fractional offset (1.5 device px at 150%), and since GPUI
/// snaps icons and glyphs to device pixels apart, icons bobbed a pixel against
/// the name. Plugins place the shape inside it with their SVG's viewBox.
/// Discord scales node SVG sizes by its zoom itself (the icon measured 1.5
/// times as large at 150%), so this stays in px where GPUI rows use rems.
const ICON_SIZE: f32 = 22.0;
/// The gap before a tag, in px.
const TAG_LEAD: f32 = 4.0;
/// One detour per header builder.
const SITES: usize = header::MAX_HEADER_BUILDERS;

pub struct Symbols {
   nodes:    Nodes,
   /// `[frame+slot]` holds the message id at each site.
   slots:    Vec<usize>,
   /// [`header::HeaderSite::trailing`] at each site.
   trailing: Vec<Option<usize>>,
   #[cfg(x86_desktop)]
   time:     Option<TimeRow>,
}

/// Discord's node builders that decorations are drawn with.
struct Nodes {
   child_node: ChildNodeFn,
   svg_new:    SvgNewFn,
   push_svg:   PushSvgFn,
   svg_color:  usize,
   /// Absent where [`header::node_text`] missed, so only icons are drawn.
   text:       Option<TextFns>,
}

struct TextFns {
   new:   NodeNewFn,
   color: TextColorFn,
   push:  PushTextFn,
   /// Absent where [`header::name_style`] missed, so text keeps GPUI's font.
   style: Option<NameStyle>,
   /// Absent where [`header::node_style`] missed, so long text keeps its width.
   node:  Option<NodeStyleFn>,
}

/// The name's typography, set on text so it lines up with the name.
struct NameStyle {
   typography:  TypographyFn,
   style:       u32,
   scale:       Scale,
   line_height: LineHeightFn,
   height:      f32,
   /// Absent where the style is not laid out as a GPUI element's is, so tags
   /// are drawn as plain text.
   refine:      Option<RefineFn>,
}

/// [`header::Scale`] with its functions typed.
enum Scale {
   Call(ScaleFn),
   Inline {
      skip_second: SkipFn,
      read:        ReadFn,
      first:       usize,
      second:      usize,
   },
}

impl Scale {
   /// # Safety
   ///
   /// `scale` holds the functions and settings the locator found on this
   /// build.
   unsafe fn typed(scale: header::Scale) -> Self {
      // SAFETY: decoded from Discord's own calls with these signatures: a
      // float, or nothing and a setting's address.
      unsafe {
         match scale {
            header::Scale::Call(scale) => Self::Call(std::mem::transmute::<usize, ScaleFn>(scale)),
            header::Scale::Inline {
               skip_second,
               read,
               first,
               second,
            } => {
               Self::Inline {
                  skip_second: std::mem::transmute::<usize, SkipFn>(skip_second),
                  read: std::mem::transmute::<usize, ReadFn>(read),
                  first,
                  second,
               }
            },
         }
      }
   }

   /// `px` at Discord's zoom, as the name's own line height gets it.
   ///
   /// # Safety
   ///
   /// The functions and settings are the ones the locator found on this
   /// build, called where Discord's render code calls them.
   unsafe fn apply(&self, px: f32) -> f32 {
      // SAFETY: forwarded from the caller.
      unsafe {
         match *self {
            Self::Call(scale) => scale(px),
            Self::Inline {
               skip_second,
               read,
               first,
               second,
            } => {
               let scaled = px * read(first as *const c_void);
               if skip_second() {
                  scaled
               } else {
                  scaled * read(second as *const c_void)
               }
            },
         }
      }
   }
}

/// The `SmolStr` Discord keeps node text in. All but [`Self::shared`] own
/// nothing: up to 23 bytes inline after the length byte, longer text as a
/// `&'static str`.
#[repr(C, align(8))]
pub struct SmolStr([u8; 24]);

impl SmolStr {
   const INLINE: usize = 23;
   const STATIC: u8 = 0x18;
   const HEAP: u8 = 0x19;
   /// Longer text is kept for good, so it is cut to this many bytes, and only
   /// this many distinct ones are kept before the rest are shortened instead.
   const MAX: usize = 64;
   const MAX_KEPT: usize = 2048;

   fn new(text: &str) -> Self {
      if text.len() <= Self::INLINE {
         return Self::inline(text);
      }
      let text = &text[..text.floor_char_boundary(Self::MAX)];
      let Some(text) = keep(text, Self::MAX_KEPT) else {
         let cut = text.floor_char_boundary(Self::INLINE - '…'.len_utf8());
         return Self::inline(&format!("{}…", &text[..cut]));
      };
      Self::borrowed(text)
   }

   /// `text`, borrowed for good.
   pub(crate) fn borrowed(text: &'static str) -> Self {
      if text.len() <= Self::INLINE {
         return Self::inline(text);
      }
      let mut raw = [0; 24];
      raw[0] = Self::STATIC;
      raw[8..16].copy_from_slice(&text.as_ptr().addr().to_ne_bytes());
      raw[16..].copy_from_slice(&text.len().to_ne_bytes());
      Self(raw)
   }

   /// `text` whole, longer text as an `Arc` of Discord's allocator that goes
   /// with its last holder. The one this returns must move into Discord or
   /// [`Self::release`].
   pub(crate) fn shared(text: &str) -> Self {
      if text.len() <= Self::INLINE {
         return Self::inline(text);
      }
      let Some(arc) = HostArc::new(text) else {
         return Self::new(text);
      };
      let mut raw = [0; 24];
      raw[0] = Self::HEAP;
      raw[8..16].copy_from_slice(&arc.at.to_ne_bytes());
      raw[16..].copy_from_slice(&arc.len.to_ne_bytes());
      Self(raw)
   }

   /// Gives up what [`Self::shared`] made and nothing took.
   #[cfg(x86_desktop)]
   pub(crate) fn release(self) {
      if self.0[0] != Self::HEAP {
         return;
      }
      let word = |at: usize| {
         let mut bytes = [0; size_of::<usize>()];
         bytes.copy_from_slice(&self.0[at..at + size_of::<usize>()]);
         usize::from_ne_bytes(bytes)
      };
      let arc = HostArc {
         at:  word(8),
         len: word(16),
      };
      // SAFETY: `shared` made it, and this is the reference it holds.
      unsafe { arc.release() };
   }

   fn inline(text: &str) -> Self {
      let mut raw = [0; 24];
      raw[0] = u8::try_from(text.len()).unwrap_or(0);
      raw[1..=text.len()].copy_from_slice(text.as_bytes());
      Self(raw)
   }
}

/// An `Arc<str>` as Discord keeps one: a strong and a weak count, then the
/// text.
#[derive(Clone, Copy)]
struct HostArc {
   at:  usize,
   len: usize,
}

impl HostArc {
   const TEXT: usize = 2 * size_of::<usize>();

   const fn bytes(len: usize) -> usize {
      (Self::TEXT + len).next_multiple_of(align_of::<usize>())
   }

   /// Whether it can be an `Arc<str>` of Discord's at all: aligned to its
   /// counts, with a length an allocation can have.
   const fn plausible(&self) -> bool {
      const MOST: usize = isize::MAX.cast_unsigned() - HostArc::TEXT - align_of::<usize>();
      self.at != 0 && self.at.is_multiple_of(align_of::<usize>()) && self.len <= MOST
   }

   /// A new one with one reference, or `None` without Discord's allocator.
   #[expect(clippy::cast_ptr_alignment, reason = "allocated with a word's alignment")]
   fn new(text: &str) -> Option<Self> {
      let (Some(alloc), Some(_)) = crate::discord::host_allocator() else {
         return None;
      };
      // SAFETY: Discord's allocator, given the layout its `Arc<str>` frees with;
      // the buffer holds both counts and the text.
      unsafe {
         let at = alloc(Self::bytes(text.len()), align_of::<usize>());
         if at.is_null() {
            return None;
         }
         at.cast::<[usize; 2]>().write([1, 1]);
         at.add(Self::TEXT).copy_from_nonoverlapping(text.as_ptr(), text.len());
         Some(Self {
            at:  at.expose_provenance(),
            len: text.len(),
         })
      }
   }

   /// Drops one reference, freeing the text with the last.
   ///
   /// # Safety
   ///
   /// `at` is a live `Arc<str>` of `len` bytes, one reference to which is the
   /// caller's to give up.
   #[expect(clippy::cast_ptr_alignment, reason = "an `Arc` aligned to its counts")]
   unsafe fn release(self) {
      use std::sync::atomic::{
         AtomicUsize,
         Ordering,
         fence,
      };
      // SAFETY: forwarded from the caller; the counts and free are `Arc`'s own.
      unsafe {
         let at = std::ptr::with_exposed_provenance_mut::<u8>(self.at);
         let counts = at.cast::<AtomicUsize>();
         if (*counts).fetch_sub(1, Ordering::Release) != 1 {
            return;
         }
         fence(Ordering::Acquire);
         if (*counts.add(1)).fetch_sub(1, Ordering::Release) != 1 {
            return;
         }
         fence(Ordering::Acquire);
         if let (_, Some(dealloc)) = crate::discord::host_allocator() {
            dealloc(at, Self::bytes(self.len), align_of::<usize>());
         }
      }
   }
}

/// Longer header text, leaked so Discord can borrow it as `&'static str`.
static KEPT: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Mutex::default);

/// `text` as `&'static str`, or nothing once `cap` texts are kept.
fn keep(text: &str, cap: usize) -> Option<&'static str> {
   let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(&known) = kept.get(text) {
      return Some(known);
   }
   if kept.len() >= cap {
      return None;
   }
   let leaked: &'static str = Box::leak(text.into());
   kept.insert(leaked);
   drop(kept);
   Some(leaked)
}

static SYMBOLS: OnceLock<Symbols> = OnceLock::new();

/// The name style's scale, which Discord gives its chrome too: px times the
/// zoom, without the chat font size the rem size also carries.
static CHROME: OnceLock<Scale> = OnceLock::new();

/// Takes the name style's scale for [`chrome_px`], where it is found.
#[cfg(x86_desktop)]
pub fn locate_chrome_scale(ix: &crate::located::LazyIndex<'_>) {
   if let Ok(style) = crate::located::NAME_STYLE.get(ix) {
      // SAFETY: the locator found the style's scale on this build.
      let _ = CHROME.set(unsafe { Scale::typed(style.scale) });
   }
}

/// Takes the name style's scale for [`chrome_px`], where it is found.
#[cfg(not(x86_desktop))]
pub const fn locate_chrome_scale(_: &crate::located::LazyIndex<'_>) {}

/// `px` at Discord's zoom as its chrome draws it, or as is where the scale was
/// not found. Only the UI thread may call it, from a render.
pub fn chrome_px(px: f32) -> f32 {
   // SAFETY: called from a render on the UI thread, as Discord's own renders
   // call the scale.
   CHROME.get().map_or(px, |scale| unsafe { scale.apply(px) })
}

/// Reads Discord's zoom alone, and the setting it reads.
#[cfg(x86_desktop)]
static ZOOM: OnceLock<(ReadFn, usize)> = OnceLock::new();

/// Takes Discord's zoom for [`zoom_px`], where it is found.
#[cfg(x86_desktop)]
pub fn locate_zoom(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::ZOOM.get(ix) {
      Ok(zoom) => {
         // SAFETY: the locator found this reader in Discord's own scale.
         let read = unsafe { std::mem::transmute::<usize, ReadFn>(zoom.read) };
         let _ = ZOOM.set((read, zoom.setting));
      },
      Err(err) => {
         log::warn!("zoom: {err}");
         locate_chrome_scale(ix);
      },
   }
}

/// `px` at Discord's zoom alone, as the buttons it draws on media are:
/// [`chrome_px`] can carry the chat font size too, as rems do. Only the UI
/// thread may call it, from a render.
#[cfg(x86_desktop)]
pub fn zoom_px(px: f32) -> f32 {
   ZOOM.get().map_or_else(
      || chrome_px(px),
      // SAFETY: called from a render on the UI thread, as Discord's own
      // renders call the reader with this setting.
      |&(read, setting)| px * unsafe { read(setting as *const c_void) },
   )
}

/// `px` as is, on a build where Discord's zoom isn't located.
#[cfg(not(x86_desktop))]
pub const fn zoom_px(px: f32) -> f32 {
   px
}

/// `Some(Hsla)` as the name producers take the name's color: a `u32` tag, then
/// the color.
#[repr(C)]
pub struct NameColor {
   tag:  u32,
   hsla: [f32; 4],
}

impl NameColor {
   pub fn of(argb: u32) -> Self {
      Self {
         tag:  1,
         hsla: crate::gpui::argb_to_hsla(argb),
      }
   }
}

/// The tint of the message rendering on this thread, as its name's color.
fn name_tint() -> Option<NameColor> {
   if !accessories::active() {
      return None;
   }
   let argb = accessories::cached_tint(accessories::current_rendering_message_id())?;
   Some(NameColor::of(argb))
}

/// What plugins draw in place of the name of the message rendering on this
/// thread, and its color.
fn renamed() -> Option<(Option<String>, Option<NameColor>)> {
   let items = author_items(accessories::current_rendering_message_id())?;
   let name = crate::names::first(&items, |names| names.name.as_ref());
   let color = crate::names::first(&items, |names| names.color.as_ref())
      .and_then(crate::names::color)
      .map(NameColor::of);
   Some((name.map(ToOwned::to_owned), color))
}

/// What the header decorations drew for the author of `message_id`.
fn author_items(message_id: u64) -> Option<Vec<RenderedAccessory>> {
   if message_id < MIN_SNOWFLAKE || !HEADERS.active() {
      return None;
   }
   HEADERS.lookup(author_of(message_id)?)
}

/// Whether a plugin hides Discord's tag after the author of the message
/// rendering on this thread.
#[cfg(x86_desktop)]
pub fn hides_tag() -> bool {
   author_items(accessories::current_rendering_message_id())
      .is_some_and(|items| items.iter().any(|item| item.hides_tag))
}

/// A node that draws nothing, once Discord's node builders were found.
#[cfg(x86_desktop)]
pub fn empty_node() -> Option<*mut c_void> {
   let fns = SYMBOLS.get()?.nodes.text.as_ref()?;
   // SAFETY: called where Discord's own render code makes a node.
   let node = unsafe { (fns.new)() };
   (!node.is_null()).then_some(node)
}

/// The name producer up to its color, then the rest of its registers and the
/// stack words its callers pass, all forwarded untouched.
type ProducerFn = unsafe extern "C" fn(
   usize,
   usize,
   usize,
   *const NameColor,
   usize,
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

static PRODUCERS: [OnceLock<ProducerFn>; SITES] = [const { OnceLock::new() }; SITES];

/// Hooks the name producers that take the name's color.
fn install_name_tint(image: &Image<'static>, producers: &[usize]) {
   let detours: [usize; SITES] = [
      producer_detour::<0> as *const () as usize,
      producer_detour::<1> as *const () as usize,
      producer_detour::<2> as *const () as usize,
   ];
   for ((&producer, detour), orig) in producers.iter().zip(detours).zip(&PRODUCERS) {
      // SAFETY: runs from `prepare` before Discord threads execute; the detour
      // forwards every argument register and the stack words callers pass.
      let Some(hooked) = (unsafe {
         crate::hook::<ProducerFn>(
            image,
            producer,
            detour,
            "desktop headers: name color hook failed",
         )
      }) else {
         continue;
      };
      let _ = orig.set(hooked);
      log::info!("desktop headers: hooked the name color @ {producer:#x}");
   }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn producer_detour<const PRODUCER: usize>(
   a0: usize,
   a1: usize,
   a2: usize,
   color: *const NameColor,
   a4: usize,
   a5: usize,
   s0: usize,
   s1: usize,
   s2: usize,
   s3: usize,
   s4: usize,
   s5: usize,
   s6: usize,
   s7: usize,
) -> *mut c_void {
   let Some(orig) = PRODUCERS[PRODUCER].get() else {
      return std::ptr::null_mut();
   };
   let tint = std::panic::catch_unwind(name_tint).ok().flatten();
   let (name, own) = std::panic::catch_unwind(renamed)
      .ok()
      .flatten()
      .unwrap_or_default();
   let color = tint
      .as_ref()
      .or(own.as_ref())
      .map_or(color, std::ptr::from_ref);
   let theirs = HostArc { at: a1, len: a2 };
   let ours = name
      .filter(|_| theirs.plausible() && crate::names::HEADER_NAME.load(std::sync::atomic::Ordering::Acquire))
      .and_then(|name| HostArc::new(&name));
   let name = ours.unwrap_or(theirs);
   // SAFETY: forwards the producer's own arguments, the color swapped for one
   // of the same layout that outlives the call and the name for one it owns
   // as it does its own.
   let node = unsafe {
      orig(
         a0, name.at, name.len, color, a4, a5, s0, s1, s2, s3, s4, s5, s6, s7,
      )
   };
   if ours.is_some() {
      // SAFETY: the producer was handed this reference and never saw it.
      unsafe { theirs.release() };
   }
   node
}

/// Hooks the header builders' name calls, from `DllMain`.
pub fn install(image: &Image<'static>, found: Result<Located, String>) {
   let (symbols, sites, frame, tinted, named) = match found {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop headers: {err}, skipping");
         return;
      },
   };
   let detours: [usize; SITES] = [
      name_detour::<0> as *const () as usize,
      name_detour::<1> as *const () as usize,
      name_detour::<2> as *const () as usize,
   ];
   let child_node = symbols.nodes.child_node as usize;
   if SYMBOLS.set(symbols).is_err() {
      return;
   }
   let abi = phoenix_hook::x86::Abi::of(image);
   let frame = frame.island(abi.arg(2));
   for (index, (site, detour)) in sites.into_iter().zip(detours).enumerate() {
      #[cfg(not(x86_desktop))]
      let _ = index;
      #[cfg(x86_desktop)]
      let time = SYMBOLS
         .get()
         .and_then(|symbols| symbols.time.as_ref())
         .filter(|time| time.site == index);
      #[cfg_attr(not(x86_desktop), expect(unused_mut, reason = "x86-64 rows add to it"))]
      let mut island = frame.clone();
      #[cfg(x86_desktop)]
      if let Some(RowList::Kept(list)) = time.map(|time| time.list) {
         island.extend(list.island(abi.arg(3)));
      }
      // SAFETY: runs from `prepare` before Discord threads execute; the island
      // only sets the third and fourth argument registers, which the
      // two-argument `child_node` does not read, and the detour calls
      // `child_node` itself, stored above.
      match unsafe { image.hook_call(site, &island, detour) } {
         Ok(target) if target == child_node => {
            crate::names::HEADER_BEFORE.store(true, std::sync::atomic::Ordering::Release);
            #[cfg(x86_desktop)]
            if time.is_some() {
               crate::names::HEADER_TIME.store(true, std::sync::atomic::Ordering::Release);
            }
            log::info!("desktop headers: hooked the header name @ {site:#x}");
         },
         Ok(target) => log::warn!("desktop headers: {site:#x} called {target:#x}"),
         Err(err) => log::warn!("desktop headers: header name hook failed: {err}"),
      }
   }
   install_name_tint(image, &tinted);
   #[cfg(x86_desktop)]
   {
      use std::sync::atomic::Ordering::Release;
      let hooked = PRODUCERS.iter().filter(|orig| orig.get().is_some()).count();
      let all = !tinted.is_empty() && hooked == tinted.len();
      crate::names::HEADER_COLOR.store(all, Release);
      crate::names::HEADER_NAME.store(all && named, Release);
   }
   #[cfg(not(x86_desktop))]
   let _ = named;
}

/// [`header::TimeoutIcon::build`], with the rest of its registers.
type TimeoutIconFn = unsafe extern "C" fn(u64, usize, usize, usize) -> usize;
/// `translate(out, key, key_len, hash, default) -> out`.
#[cfg(x86_desktop)]
type TranslateFn = unsafe extern "C" fn(
   *mut SharedString,
   *const u8,
   usize,
   u64,
   *const c_void,
) -> *mut SharedString;

/// The timeout icon's own builder, and the translate its tooltip calls.
static TIMEOUT_ICON: OnceLock<TimeoutIconFn> = OnceLock::new();
/// What the tooltip's hook took the call from, which stays in when the icon's
/// fails.
#[cfg(x86_desktop)]
static TIMEOUT_TEXT: OnceLock<TranslateFn> = OnceLock::new();

#[cfg(x86_desktop)]
std::thread_local! {
   /// The message whose timeout icon this thread is building.
   static TIMED_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether the timeout icon's tooltip can be changed on this build. Without
/// GPUI's allocator every second of a countdown would stay in memory.
pub fn has_timeout_icon() -> bool {
   TIMEOUT_ICON.get().is_some() && crate::gpui::located()
}

/// Hooks the icon on timed out authors, whose tooltip plugins can word.
#[cfg(x86_desktop)]
pub fn install_timeout_icon(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let icon = match crate::located::TIMEOUT_ICON.get(ix) {
      Ok(icon) => icon,
      Err(err) => {
         log::warn!("desktop headers: {err}, the timeout icon keeps its tooltip");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute; each detour
   // has its target's ABI and forwards every argument.
   unsafe {
      let Some(translate) = crate::hook_call::<TranslateFn>(
         image,
         icon.text,
         timeout_text_detour as *const () as usize,
         "desktop headers: timeout tooltip hook failed",
      ) else {
         return;
      };
      let _ = TIMEOUT_TEXT.set(translate);
      let Some(build) = crate::hook::<TimeoutIconFn>(
         image,
         icon.build,
         timeout_icon_detour as *const () as usize,
         "desktop headers: timeout icon hook failed",
      ) else {
         return;
      };
      let _ = TIMEOUT_ICON.set(build);
   }
}

#[cfg(x86_desktop)]
unsafe extern "C" fn timeout_icon_detour(message: u64, a1: usize, a2: usize, a3: usize) -> usize {
   let build = TIMEOUT_ICON.wait();
   let held = TIMED_OUT.replace(message);
   // SAFETY: forwards the builder's own arguments.
   let icon = unsafe { build(message, a1, a2, a3) };
   TIMED_OUT.set(held);
   icon
}

/// Answers the tooltip's text with a plugin's, when one has it.
#[cfg(x86_desktop)]
unsafe extern "C" fn timeout_text_detour(
   out: *mut SharedString,
   key: *const u8,
   key_len: usize,
   hash: u64,
   default: *const c_void,
) -> *mut SharedString {
   let text = std::panic::catch_unwind(|| accessories::timeout_text(TIMED_OUT.get()));
   if let Ok(Some(text)) = text {
      // SAFETY: `out` is the caller's slot for the text, which drops it.
      unsafe { out.write(SharedString::from_str(&text)) };
      return out;
   }
   // SAFETY: forwards translate's own arguments.
   unsafe { (TIMEOUT_TEXT.wait())(out, key, key_len, hash, default) }
}

/// The symbols, the call adding the name in each header builder, what the
/// detours read the message id from, the name producers taking a color, and
/// whether each of those takes the name as text it owns.
type Located = (Symbols, Vec<usize>, Frame, Vec<usize>, bool);

/// Finds [`Located`]. Runs before any hook goes in.
pub fn locate(image: &Image<'_>, ix: &crate::located::LazyIndex<'_>) -> Result<Located, String> {
   let found = crate::located::HEADER.get(ix)?;
   if found.sites.len() > SITES {
      return Err(format!("{} header name calls", found.sites.len()));
   }
   let svg = found.svg;
   if svg.size > LEAF_WORDS * 8 {
      return Err(format!("the node SVG leaf is {:#x} bytes", svg.size));
   }
   let sites = found.sites.iter().map(|site| site.site).collect::<Vec<_>>();
   // SAFETY: decoded from Discord's own calls with these signatures: two
   // handles; `out`, path and the float size; the handle and the leaf's
   // address.
   let symbols = unsafe {
      Symbols {
         nodes:    Nodes {
            child_node: std::mem::transmute::<usize, ChildNodeFn>(found.child_node),
            svg_new:    std::mem::transmute::<usize, SvgNewFn>(svg.new),
            push_svg:   std::mem::transmute::<usize, PushSvgFn>(svg.push),
            svg_color:  svg.color,
            text:       text_fns(ix),
         },
         slots:    found.sites.iter().map(|site| site.slot).collect(),
         trailing: found.sites.iter().map(|site| site.trailing).collect(),
         #[cfg(x86_desktop)]
         time: TimeRow::locate(ix, &sites),
      }
   };
   let tinted = crate::located::get("header::name_color", || header::name_color(ix, &found))
      .inspect_err(|err| log::warn!("desktop headers: {err}, names keep their color"))
      .map_or_else(|_| Vec::new(), |color| color.producers);
   let named = !tinted.is_empty()
      && crate::located::get("names::takes_name", || {
         tinted.iter().try_fold(true, |all, &producer| {
            Ok(all && phoenix_sigs::locate::names::takes_name(ix, producer)?)
         })
      })
      .inspect_err(|err| log::warn!("desktop headers: {err}, names keep their text"))
      .unwrap_or(false);
   Ok((
      symbols,
      sites,
      Frame::of(phoenix_hook::x86::Abi::of(image)),
      tinted,
      named,
   ))
}

/// Discord's node text builders and the name's typography, as far as they
/// are found.
fn text_fns(ix: &crate::located::LazyIndex<'_>) -> Option<TextFns> {
   let text = crate::located::HEADER_TEXT
      .get(ix)
      .inspect_err(|err| log::warn!("desktop headers: {err}, drawing icons only"))
      .ok()?;
   // macOS picks the name's style with a select `name_style` does not read,
   // and member rows draw the text at their own size without it.
   #[cfg(x86_desktop)]
   let style = crate::located::NAME_STYLE
      .get(ix)
      .inspect_err(|err| log::warn!("desktop headers: {err}, text keeps the default font"))
      .ok();
   #[cfg(not(x86_desktop))]
   let style = None::<header::NameStyle>;
   let node = crate::located::NODE_STYLE
      .get(ix)
      .inspect_err(|err| log::warn!("desktop headers: {err}, long text keeps its width"))
      .ok();
   // SAFETY: decoded from Discord's own calls with these signatures: nothing;
   // a handle and a packed color; a handle and the text's address; a handle
   // and a style index; a float, or nothing and a setting's address; a handle
   // and a float; a handle's address.
   unsafe {
      Some(TextFns {
         new:   std::mem::transmute::<usize, NodeNewFn>(text.new),
         color: std::mem::transmute::<usize, TextColorFn>(text.color),
         push:  std::mem::transmute::<usize, PushTextFn>(text.push),
         style: style.map(|style| {
            NameStyle {
               typography:  std::mem::transmute::<usize, TypographyFn>(style.typography),
               style:       style.style,
               scale:       Scale::typed(style.scale),
               line_height: std::mem::transmute::<usize, LineHeightFn>(style.line_height),
               height:      style.height,
               refine:      style
                  .refine
                  .filter(|&(_, field)| {
                     crate::located::GPUI_LAYOUTS
                        .get(ix)
                        .is_ok_and(|layout| layout.style.line_height == field)
                  })
                  .map(|(refine, _)| std::mem::transmute::<usize, RefineFn>(refine)),
            }
         }),
         node:  node.map(|node| std::mem::transmute::<usize, NodeStyleFn>(node)),
      })
   }
}

/// Message id to author id, `0` while the lookup is pending or found nothing.
static AUTHORS: LazyLock<RwLock<BoundedCache<u64>>> =
   LazyLock::new(|| RwLock::new(BoundedCache::new(MAX_AUTHORS)));
static RESOLVER: OnceLock<mpsc::Sender<u64>> = OnceLock::new();
const MAX_AUTHORS: usize = 8192;

#[derive(serde::Deserialize)]
struct Authored {
   author: Author,
}

#[derive(serde::Deserialize)]
struct Author {
   id: String,
}

/// Learns the author of the row about to render `message_id` from its live
/// JSON ([`crate::rows`]), so its header icons draw with it. A new message
/// renders before Phoenix stores it, where [`author_of`] otherwise reads.
pub fn rendered(message_id: u64, json: Option<&str>) {
   if !HEADERS.active() || message_id < MIN_SNOWFLAKE {
      return;
   }
   let author = json
      .and_then(|json| serde_json::from_str::<Authored>(json).ok())
      .and_then(|authored| authored.author.id.parse::<u64>().ok());
   let Some(author) = author else {
      // The store lookup, when Discord's serializer was not found.
      let _ = author_of(message_id);
      return;
   };
   if let Ok(mut map) = AUTHORS.write() {
      map.insert(message_id, author);
   }
   let _ = HEADERS.lookup(author);
}

/// The author of `message_id`, queueing the store lookup when unknown.
fn author_of(message_id: u64) -> Option<u64> {
   if let Some(&author) = AUTHORS.read().ok()?.get(message_id) {
      return (author != 0).then_some(author);
   }
   let queue = AUTHORS.write().is_ok_and(|mut map| {
      if map.contains_key(message_id) {
         return false;
      }
      map.insert(message_id, 0);
      true
   });
   if queue {
      let _ = resolver().send(message_id);
   }
   None
}

fn resolver() -> &'static mpsc::Sender<u64> {
   RESOLVER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<u64>();
      let _ = std::thread::Builder::new()
         .name("sunbird-authors".to_owned())
         .spawn(move || {
            while let Ok(message_id) = rx.recv() {
               let Some(revision) = AUTHORS.read().ok().and_then(|map| {
                  if map.get(message_id) == Some(&0) {
                     map.revision(message_id)
                  } else {
                     None
                  }
               }) else {
                  continue;
               };
               let Some(author) = crate::js::ui::cached_author(message_id) else {
                  continue;
               };
               let stored = AUTHORS
                  .write()
                  .is_ok_and(|mut map| map.replace_at(message_id, revision, author).is_some());
               // Queues the decorations, or redraws with ones already known.
               if stored && HEADERS.lookup(author).is_some() {
                  redraw();
               }
            }
         });
      tx
   })
}

std::thread_local! {
   /// Whether the row this thread renders drew its header while
   /// `message-header` decorators were on, so their decorations draw there and
   /// not under the content. A message can lose its header later, when older
   /// ones by its author load above it.
   static WITH_HEADER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Sets whether the row this thread renders drew its header, for
/// [`has_header`], and returns what it was, which the row around it needs back.
pub fn set_header(drawn: bool) -> bool {
   WITH_HEADER.replace(drawn)
}

/// Whether a wasm plugin draws on messages where their header takes it.
fn wasm_in_headers() -> bool {
   phoenix_runtime::wasm_decorates(Decoration::MessageHeader)
      || phoenix_runtime::wasm_decorates(Decoration::MessageMark)
}

/// Whether anything draws in message headers.
fn active() -> bool {
   HEADERS.active() || wasm_in_headers()
}

/// Whether the row this thread renders drew its header, which takes its
/// `message-header` decorations.
pub fn has_header() -> bool {
   WITH_HEADER.get()
}

/// What the header decorations drew for `message_id`'s author, then what
/// `message-header` decorators drew for the message itself, queueing what is
/// unknown.
fn drawn_for_message(message_id: u64) -> Vec<RenderedAccessory> {
   if message_id < MIN_SNOWFLAKE {
      return Vec::new();
   }
   let mut drawn = if HEADERS.active() {
      author_of(message_id)
         .and_then(|author| HEADERS.lookup(author))
         .unwrap_or_default()
   } else {
      Vec::new()
   };
   if wasm_in_headers() {
      if message_id == accessories::current_rendering_message_id() {
         set_header(true);
      }
      drawn.extend(accessories::header_items(message_id));
   }
   drawn
}

/// The message at `frame`, and what the header decorations drew for its
/// author, queueing what is unknown.
fn drawn(symbols: &Symbols, site: usize, frame: *const u8) -> (u64, Vec<RenderedAccessory>) {
   let Some(&slot) = symbols.slots.get(site) else {
      return (0, Vec::new());
   };
   // SAFETY: the builder keeps the message id at `[frame+slot]` at the call.
   let message_id = unsafe { frame.add(slot).cast::<u64>().read_unaligned() };
   (message_id, drawn_for_message(message_id))
}

/// Only a clickable header needs a holder around its icons. The holder's
/// fill identifies their bounds when GPUI paints the row.
fn append_icons(
   nodes: &Nodes,
   node: *mut c_void,
   size: f32,
   icons: &[crate::gpui::Icon],
   fill: Option<[f32; 4]>,
   color: Option<u32>,
   press: bool,
) -> *mut c_void {
   // Icons without a color of their own take the drawing's.
   let tinted;
   let icons = if color.is_some() && icons.iter().any(|icon| icon.color.is_none()) {
      tinted = icons
         .iter()
         .map(|icon| {
            crate::gpui::Icon {
               color: icon.color.or(color),
               ..icon.clone()
            }
         })
         .collect::<Vec<_>>();
      &tinted
   } else {
      icons
   };
   // SAFETY: the same live builder and node handles as in `append_text`.
   let holder = unsafe {
      fill.zip(nodes.text.as_ref()).and_then(|(fill, fns)| {
         let getter = fns.node?;
         let holder = (fns.new)();
         if holder.is_null() {
            return None;
         }
         if let Some(style) = Style::of_node(getter, holder) {
            style.mark_icon(fill);
            style.side_by_side();
            if press {
               style.set(style.at.mouse_cursor, crate::gpui::CURSOR_POINTING_HAND);
            }
         }
         Some(holder)
      })
   };
   let mut parent = holder.unwrap_or(node);
   for layers in crate::gpui::layered(icons) {
      // SAFETY: the live builder and node handles, as below.
      parent = unsafe {
         append_layers(nodes, parent, size, layers)
            .unwrap_or_else(|| {
               layers
                  .iter()
                  .fold(parent, |node, icon| push_icon(nodes, node, size, icon))
            })
      };
      if parent.is_null() {
         return if holder.is_some() { node } else { parent };
      }
   }
   if holder.is_some() {
      // SAFETY: the parent returned by push_svg is the live child handle.
      unsafe { (nodes.child_node)(node, parent) }
   } else {
      parent
   }
}

/// Adds `icon` to `node` as Discord's node SVG leaf.
///
/// # Safety
///
/// `node` is a live handle this owns or null, on the thread building nodes.
unsafe fn push_icon(
   nodes: &Nodes,
   node: *mut c_void,
   size: f32,
   icon: &crate::gpui::Icon,
) -> *mut c_void {
   if node.is_null() {
      return node;
   }
   let path = icon.path();
   let mut leaf = [0u64; LEAF_WORDS];
   let leaf = leaf.as_mut_ptr().cast::<u8>();
   // SAFETY: the layout fits LEAF_WORDS. Discord copies the path and moves
   // the leaf into the live parent, returning its replacement handle.
   unsafe {
      (nodes.svg_new)(leaf, path.as_ptr(), path.len(), size);
      if let Some(argb) = icon.color {
         leaf.add(nodes.svg_color).cast::<u32>().write_unaligned(1);
         leaf
            .add(nodes.svg_color + 4)
            .cast::<u32>()
            .write_unaligned(accessories::argb_to_rgba(argb));
      }
      (nodes.push_svg)(node, leaf)
   }
}

/// Adds `layers`, an icon and what draws over it, to `node` as one node under
/// their tooltip. `None` for a lone icon without one, or where a node can't
/// be styled, leaving `node` as it was.
///
/// # Safety
///
/// As for [`push_icon`].
unsafe fn append_layers(
   nodes: &Nodes,
   node: *mut c_void,
   size: f32,
   layers: &[crate::gpui::Icon],
) -> Option<*mut c_void> {
   let tip = layers
      .iter()
      .find_map(|icon| icon.tip.as_ref())
      .filter(|_| crate::names::has_tooltips());
   let (first, over) = layers.split_first()?;
   if over.is_empty() && tip.is_none() {
      return None;
   }
   let fns = nodes.text.as_ref()?;
   let getter = fns.node?;
   // SAFETY: forwarded from the caller: each builder takes a live handle and
   // returns one, and the styles are of nodes made here.
   unsafe {
      let styled = |style: &dyn Fn(&Style)| {
         let made = (fns.new)();
         if !made.is_null()
            && let Some(of) = Style::of_node(getter, made)
         {
            style(&of);
         }
         made
      };
      let mut one = styled(&|style| {
         style.side_by_side();
         style.float(style.at.flex_shrink, 0.0);
      });
      one = push_icon(nodes, one, size, first);
      for icon in over {
         let layer = push_icon(nodes, styled(&Style::cover), size, icon);
         if !one.is_null() && !layer.is_null() {
            one = (nodes.child_node)(one, layer);
         }
      }
      if one.is_null() {
         return None;
      }
      if let Some(tip) = tip {
         one = crate::names::with_tooltip(one, &tip.text);
      }
      Some((nodes.child_node)(node, one))
   }
}

/// Adds `text` to `node` as a node of its own, in the name's typography and
/// `color` or the header's. With `clip`, it is cut where the row runs out
/// of space before the name gets any shorter.
#[expect(clippy::too_many_arguments, reason = "one piece of text and how it is drawn")]
fn append_text(
   node: *mut c_void,
   child_node: ChildNodeFn,
   fns: &TextFns,
   text: &str,
   color: Option<u32>,
   clip: bool,
   fill: Option<[f32; 4]>,
   tip: Option<&crate::gpui::Tip>,
) -> *mut c_void {
   let text = SmolStr::new(text);
   // SAFETY: runs on the render thread inside the header builder, where
   // Discord makes its own nodes; each call takes a live handle and returns
   // one, and `push_text` moves the 24 bytes of a `SmolStr` that owns nothing.
   unsafe {
      let mut piece = (fns.new)();
      if !piece.is_null()
         && let Some(name) = &fns.style
      {
         piece = (name.typography)(piece, name.style);
         if !piece.is_null() {
            piece = (name.line_height)(piece, name.scale.apply(name.height));
         }
      }
      if !piece.is_null()
         && let Some(argb) = color
      {
         piece = (fns.color)(piece, accessories::argb_to_rgba(argb));
      }
      if (clip || fill.is_some())
         && !piece.is_null()
         && let Some(style) = fns.node.and_then(|node| Style::of_node(node, piece))
      {
         if let Some(fill) = fill {
            style.mark_icon(fill);
         } else {
            style.clip_name_suffix();
         }
      }
      if !piece.is_null() {
         piece = (fns.push)(piece, &raw const text);
      }
      if let Some(tip) = tip
         && !piece.is_null()
      {
         piece = crate::names::with_tooltip(piece, &tip.text);
      }
      if piece.is_null() {
         node
      } else {
         child_node(node, piece)
      }
   }
}

/// Adds `text` to `node` as Discord's tag after a bot's name: white on `fill`,
/// or on the brand color, `lead` px after what is before it. `None` where
/// node styles were not found, leaving `node` as it was.
fn append_tag(
   node: *mut c_void,
   child_node: ChildNodeFn,
   fns: &TextFns,
   text: &str,
   fill: Option<u32>,
   lead: f32,
) -> Option<*mut c_void> {
   const WHITE: u32 = 0xFFFF_FFFF;
   let name = fns.style.as_ref()?;
   let refine = name.refine?;
   let text = SmolStr::new(text);
   // SAFETY: as in `append_text`; `refine` takes the handle's address, which
   // it may swap for a fresh clone, and returns the node's own style.
   unsafe {
      let mut tag = (fns.new)();
      if tag.is_null() {
         return None;
      }
      tag = (name.typography)(tag, name.style);
      if tag.is_null() {
         return None;
      }
      tag = (fns.color)(tag, WHITE);
      if tag.is_null() {
         return None;
      }
      let style = refine(&raw mut tag);
      if !crate::gpui::style_tag(style, fill, lead) {
         return None;
      }
      tag = (fns.push)(tag, &raw const text);
      (!tag.is_null()).then(|| child_node(node, tag))
   }
}

/// How large a pill's text is, and how wide it gets before it is cut.
const PILL_TEXT: f32 = 11.52;
const PILL_ROOM: f32 = 120.0;
const PILL_ICON: f32 = 14.0;

/// Whether what is drawn in a message's header can be found again by where it
/// is painted.
pub fn marks() -> bool {
   #[cfg(arm64_desktop)]
   let nodes = arm64::nodes();
   #[cfg(not(arm64_desktop))]
   let nodes = SYMBOLS.get().map(|symbols| &symbols.nodes);
   nodes
      .and_then(|nodes| nodes.text.as_ref())
      .is_some_and(|fns| fns.node.is_some())
}

/// Whether [`append_pill`] can draw.
pub fn draws_pills() -> bool {
   SYMBOLS
      .get()
      .and_then(|symbols| symbols.nodes.text.as_ref())
      .is_some_and(|fns| fns.style.as_ref().is_some_and(|name| name.refine.is_some()))
      && crate::gpui::layout().is_some()
}

/// Adds the icons and text of `item` to `node` in one pill filled with `fill`.
/// `mark` has presses on it found. `None` where node styles were not found,
/// leaving `node` as it was.
fn append_pill(
   nodes: &Nodes,
   node: *mut c_void,
   item: &RenderedAccessory,
   fill: u32,
   mark: Option<[f32; 4]>,
) -> Option<*mut c_void> {
   let fns = nodes.text.as_ref()?;
   let name = fns.style.as_ref()?;
   let refine = name.refine?;
   // SAFETY: as in `append_tag`: live handles on the render thread, each call
   // taking one over and returning one.
   unsafe {
      let mut pill = (fns.new)();
      if pill.is_null() {
         return None;
      }
      let style = refine(&raw mut pill);
      if !crate::gpui::style_pill(style, fill, item.text.is_empty()) {
         return None;
      }
      let color = item.color();
      // The pill has the tooltip, for its icons too.
      let icons = item
         .icons
         .iter()
         .map(|icon| {
            crate::gpui::Icon {
               tip: None,
               ..icon.clone()
            }
         })
         .collect::<Vec<_>>();
      pill = append_icons(nodes, pill, zoom_px(PILL_ICON), &icons, None, color, false);
      if !item.text.is_empty() && !pill.is_null() {
         let text = SmolStr::new(&crate::tab_bar::cut(&item.text, PILL_TEXT, PILL_ROOM));
         let mut label = (fns.new)();
         if !label.is_null() {
            label = (name.typography)(label, name.style);
         }
         if !label.is_null()
            && let Some(argb) = color
         {
            label = (fns.color)(label, accessories::argb_to_rgba(argb));
         }
         if !label.is_null() {
            let style = refine(&raw mut label);
            crate::gpui::style_pill_text(style, PILL_TEXT);
            label = (fns.push)(label, &raw const text);
         }
         if !label.is_null() {
            pill = (nodes.child_node)(pill, label);
         }
      }
      if pill.is_null() {
         return None;
      }
      if let Some(tip) = &item.tip {
         pill = crate::names::with_tooltip(pill, &tip.text);
      }
      // The mark is a fill too, so it goes on a node around the pill.
      if let Some(mark) = mark
         && let Some(getter) = fns.node
         && !pill.is_null()
      {
         let holder = (fns.new)();
         if !holder.is_null() {
            if let Some(style) = Style::of_node(getter, holder) {
               style.mark_icon(mark);
               style.side_by_side();
            }
            pill = (nodes.child_node)(holder, pill);
         }
      }
      (!pill.is_null()).then(|| (nodes.child_node)(node, pill))
   }
}

/// `child_node` with the name, then the server tag where the row adds it from
/// a list, then the decorations' icons, or their text where they drew none, so
/// they come before the APP tag and the timestamp as Electron puts them. The
/// island hands it what the builder's
/// frame slots are addressed from as `frame`, and in `list` whatever that
/// register holds, which is the row's list where [`RowList::Kept`] says so.
unsafe extern "C" fn name_detour<const SITE: usize>(
   node: *mut c_void,
   child: *mut c_void,
   frame: *const u8,
   list: *mut *mut c_void,
) -> *mut c_void {
   let Some(symbols) = SYMBOLS.get() else {
      return node;
   };
   let (message, drawn) = if active() && !node.is_null() && !frame.is_null() {
      std::panic::catch_unwind(|| drawn(symbols, SITE, frame)).unwrap_or_default()
   } else {
      Default::default()
   };
   let (times, drawn): (Vec<_>, Vec<_>) =
      drawn.into_iter().partition(|item| item.after_time);
   let times = after_time(symbols, SITE, (frame, list), times, message);
   let (before, drawn): (Vec<_>, Vec<_>) =
      drawn.into_iter().chain(times).partition(|item| item.before);
   let node = append_before(&symbols.nodes, node, before, message);
   // SAFETY: forwards `child_node`'s own arguments, `node` with what goes
   // before the name in it.
   let node = unsafe { (symbols.nodes.child_node)(node, child) };
   crate::edits::named();
   if message == 0 || node.is_null() {
      return node;
   }
   let node = if drawn.is_empty() {
      node
   } else {
      append_server_tag(symbols, SITE, node, frame)
   };
   append_drawn(
      &symbols.nodes,
      node,
      drawn,
      header_icon_size(&symbols.nodes),
      NameRow::Message(message),
   )
}

/// Puts `times` right after the time of `message` where the row at `site` adds
/// it from a list, and returns what still has to go after the name: all of it
/// in compact mode, whose time comes before the name.
#[cfg(x86_desktop)]
fn after_time(
   symbols: &Symbols,
   site: usize,
   (frame, list): (*const u8, *mut *mut c_void),
   times: Vec<RenderedAccessory>,
   message: u64,
) -> Vec<RenderedAccessory> {
   if times.is_empty() {
      return times;
   }
   // Only text goes there, icons stay after the name.
   let (texts, mut rest): (Vec<_>, Vec<_>) = times
      .into_iter()
      .partition(|item| item.icons.is_empty() && !item.text.trim().is_empty());
   let placed = symbols
      .time
      .as_ref()
      .filter(|time| time.site == site && !texts.is_empty())
      // SAFETY: `frame` and `list` are the row's at the site the locator read
      // them for.
      .map_or(0, |time| unsafe {
         let list = match time.list {
            RowList::Slot(at) => frame.add(at).cast::<*mut *mut c_void>().read_unaligned(),
            RowList::Kept(_) => list,
         };
         time.add(&symbols.nodes, list, &texts, message)
      });
   rest.splice(..0, texts.into_iter().skip(placed));
   let muted = crate::names::color("text-muted");
   rest
      .into_iter()
      .map(|item| {
         RenderedAccessory {
            color: item.color.or(muted),
            ..item
         }
      })
      .collect()
}

#[cfg(not(x86_desktop))]
const fn after_time(
   _: &Symbols,
   _: usize,
   _: (*const u8, *mut *mut c_void),
   times: Vec<RenderedAccessory>,
   _: u64,
) -> Vec<RenderedAccessory> {
   times
}

/// The time in a cozy header row.
#[cfg(x86_desktop)]
struct TimeRow {
   /// Which [`Symbols::slots`] site is the row.
   site:  usize,
   /// The typography of its text.
   style: u32,
   list:  RowList,
   child: usize,
}

#[cfg(x86_desktop)]
impl TimeRow {
   /// The gap the originals leave before what they put after the time, in px.
   const GAP: f32 = 4.0;
   /// The height Discord gives the time, shorter than its line.
   const HEIGHT: f32 = 20.0;

   fn locate(ix: &crate::located::LazyIndex<'_>, sites: &[usize]) -> Option<Self> {
      let found = crate::located::MESSAGE_TIME
         .get(ix)
         .inspect_err(|err| log::warn!("desktop headers: {err}, nothing goes after the time"))
         .ok()?;
      Some(Self {
         site:  sites.iter().position(|&site| site == found.site)?,
         style: found.style,
         list:  found.list,
         child: found.child,
      })
   }

   /// Puts `items` beside the time in its holder and returns how many are
   /// there, none in a row without a time.
   ///
   /// # Safety
   ///
   /// `list` is null or this row's list at the call adding its name, on the
   /// thread that builds nodes.
   unsafe fn add(
      &self,
      nodes: &Nodes,
      list: *mut *mut c_void,
      items: &[RenderedAccessory],
      message: u64,
   ) -> usize {
      const BASELINE: u8 = 5;
      let Some(fns) = nodes.text.as_ref() else {
         return 0;
      };
      let Some(getter) = fns.node else {
         return 0;
      };
      let mut placed = 0;
      // SAFETY: the row reads the list only after this call; it owns the
      // list's optional handles, null when absent. Each builder takes a live handle and returns one.
      unsafe {
         if list.is_null() {
            return 0;
         }
         let slot = list.add(self.child);
         let mut time = slot.read();
         if time.is_null() {
            return 0;
         }
         // The time's holder lines up its children's text already.
         if let Some(style) = Style::of_node(getter, time) {
            style.side_by_side();
            style.set(style.at.align_items, BASELINE);
         }
         for item in items {
            let piece = self.piece(fns, getter, item, message);
            if time.is_null() || piece.is_null() {
               break;
            }
            time = (nodes.child_node)(time, piece);
            placed += 1;
         }
         slot.write(time);
      }
      placed
   }

   /// `item` as Discord draws the time, or null.
   ///
   /// # Safety
   ///
   /// As for [`Self::add`].
   unsafe fn piece(
      &self,
      fns: &TextFns,
      getter: NodeStyleFn,
      item: &RenderedAccessory,
      message: u64,
   ) -> *mut c_void {
      let text = SmolStr::new(item.text.trim());
      // SAFETY: forwarded from the caller, as in `append_text`.
      unsafe {
         let mut piece = (fns.new)();
         if !piece.is_null()
            && let Some(name) = &fns.style
         {
            piece = (name.typography)(piece, self.style);
            if !piece.is_null() {
               piece = (name.line_height)(piece, name.scale.apply(name.height));
            }
         }
         if !piece.is_null()
            && let Some(color) = item.color().or_else(|| {
               ["chat-text-muted", "text-muted"]
                  .into_iter()
                  .find_map(crate::names::color)
            })
         {
            piece = (fns.color)(piece, accessories::argb_to_rgba(color));
         }
         if piece.is_null() {
            return piece;
         }
         if let Some(style) = Style::of_node(getter, piece) {
            style.length(style.at.margin[3], crate::gpui::zoomed(Self::GAP));
            style.length(style.at.size[1], crate::gpui::zoomed(Self::HEIGHT));
            if let Some(fill) = crate::double_click::header_icon_fill(message, item.owner) {
               style.mark_icon(fill);
            }
            item.slant.apply(&style);
         }
         piece = (fns.push)(piece, &raw const text);
         match &item.tip {
            Some(tip) if !piece.is_null() => crate::names::with_tooltip(piece, &tip.text),
            _ => piece,
         }
      }
   }
}

/// Adds `drawn` to `node`, the header row of `message` before its name joins
/// it, with a space between them.
fn append_before(
   nodes: &Nodes,
   mut node: *mut c_void,
   drawn: Vec<RenderedAccessory>,
   message: u64,
) -> *mut c_void {
   let mut any = false;
   for item in drawn {
      if node.is_null() {
         return node;
      }
      let fill = crate::double_click::header_icon_fill(message, item.owner);
      if !item.icons.is_empty() {
         node = append_icons(nodes, node, header_icon_size(nodes), &item.icons, fill, item.color(), false);
      } else if let Some(fns) = nodes.text.as_ref().filter(|_| !item.text.is_empty()) {
         node = append_text(
            node,
            nodes.child_node,
            fns,
            &item.text,
            item.color(),
            false,
            fill,
            item.tip.as_ref(),
         );
      } else {
         continue;
      }
      any = true;
   }
   match &nodes.text {
      Some(fns) if any && !node.is_null() => {
         append_text(node, nodes.child_node, fns, " ", None, false, None, None)
      },
      _ => node,
   }
}

/// Adds the server tag to `node` ahead of the rest of the row's trailing list,
/// taking it out of the list so the row does not add it again.
fn append_server_tag(
   symbols: &Symbols,
   site: usize,
   node: *mut c_void,
   frame: *const u8,
) -> *mut c_void {
   let Some(&Some(slot)) = symbols.trailing.get(site) else {
      return node;
   };
   // SAFETY: the helper keeps its list's address at `[frame+slot]` and reads
   // the list only after this call; it owns the list's optional handles, null
   // when absent, and `child_node` takes one over just as the row would.
   unsafe {
      let list = frame.add(slot).cast::<*mut *mut c_void>().read_unaligned();
      if list.is_null() {
         return node;
      }
      let tag = list.replace(std::ptr::null_mut());
      if tag.is_null() {
         node
      } else {
         (symbols.nodes.child_node)(node, tag)
      }
   }
}

/// The box header icons get: the name's line height, or [`ICON_SIZE`] where
/// that is unknown.
fn header_icon_size(nodes: &Nodes) -> f32 {
   nodes
      .text
      .as_ref()
      .and_then(|fns| fns.style.as_ref())
      .map_or(ICON_SIZE, |style| style.height)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NameRow {
   Message(u64),
   Member,
   #[cfg(x86_desktop)]
   Profile,
}

/// Appends `drawn` to `node` as the member list's name builder hook does, its
/// icons in `icon_size` px boxes, or leaves it as it is before the header
/// hooks are in.
#[cfg(x86_desktop)]
pub fn append_to_node(
   node: *mut c_void,
   drawn: Vec<RenderedAccessory>,
   icon_size: f32,
   row: NameRow,
) -> *mut c_void {
   let Some(symbols) = SYMBOLS.get() else {
      return node;
   };
   if row == NameRow::Profile {
      append_to_name(&symbols.nodes, node, drawn, icon_size)
   } else {
      append_drawn(&symbols.nodes, node, drawn, icon_size, row)
   }
}

/// For a name's row in a profile: the full profile's keeps no gap between its
/// children, so it gets the popout's, or the tags bring their own.
#[cfg(x86_desktop)]
fn append_to_name(
   nodes: &Nodes,
   mut node: *mut c_void,
   drawn: Vec<RenderedAccessory>,
   icon_size: f32,
) -> *mut c_void {
   let refine = nodes
      .text
      .as_ref()
      .and_then(|fns| fns.style.as_ref())
      .and_then(|style| style.refine);
   // SAFETY: `refine` takes the live handle's address, which it may swap for a
   // fresh clone, and returns the node's own style.
   let spaced = refine
      .filter(|_| !node.is_null())
      .is_none_or(|refine| unsafe { crate::gpui::keeps_gap(refine(&raw mut node)) });
   let spaced = spaced
      || (!node.is_null()
         && nodes
            .text
            .as_ref()
            .and_then(|fns| fns.node)
            // SAFETY: the live row, which `refine` made this handle's own.
            .and_then(|getter| unsafe { Style::of_node(getter, node) })
            .map(|style| style.length(style.at.gap[0], crate::gpui::zoomed(TAG_LEAD)))
            .is_some());
   let lead = if spaced { 0.0 } else { TAG_LEAD };
   append_spaced(nodes, node, drawn, icon_size, None, lead)
}

/// Appends the decorations' icons to `node` in `icon_size` px boxes, or their
/// text where they drew none, and returns the node's handle. With
/// [`NameRow::Message`], icons also get a space after them, before text or
/// whatever follows, and the last item does too: what comes next in a header
/// row keeps no gap of its own, so it would otherwise touch the icons. Member rows space
/// their children themselves, so there an empty node before a leading icon
/// doubles the gap, as the margin Electron's icons add to their row's does.
fn append_drawn(
   nodes: &Nodes,
   node: *mut c_void,
   drawn: Vec<RenderedAccessory>,
   icon_size: f32,
   row: NameRow,
) -> *mut c_void {
   let message = if let NameRow::Message(id) = row {
      Some(id)
   } else {
      None
   };
   let lead = if message.is_some() { TAG_LEAD } else { 0.0 };
   append_spaced(nodes, node, drawn, icon_size, message, lead)
}

/// [`append_drawn`] with `lead` px before each tag, in the header of `message`
/// or in another row.
#[allow(clippy::too_many_lines, reason = "one pass over the items and the gaps between them")]
fn append_spaced(
   nodes: &Nodes,
   mut node: *mut c_void,
   drawn: Vec<RenderedAccessory>,
   icon_size: f32,
   message: Option<u64>,
   lead: f32,
) -> *mut c_void {
   let pad_icons = message.is_some();
   // The name keeps its own gap, so only text right after other text needs one.
   // SVG leaves keep none, so header icons right after any text get a space
   // first.
   let mut after_text = false;
   let mut after_icons = false;
   let mut after_tag = false;
   let mut first = true;
   for item in drawn {
      // A tint-only decoration draws nothing here, so it must not change the
      // spacing around the items that do.
      if item.icons.is_empty() && item.text.is_empty() {
         continue;
      }
      if let Some(fns) = &nodes.text
         && pad_icons
         && !item.tag
         && (first || after_text)
         && !item.icons.is_empty()
      {
         node = append_text(node, nodes.child_node, fns, " ", None, false, None, None);
         if node.is_null() {
            return node;
         }
      }
      if let Some(fns) = &nodes.text
         && !pad_icons
         && first
         && !item.icons.is_empty()
      {
         // SAFETY: `new` takes nothing; `child_node` takes over the handle.
         node = unsafe {
            let gap = (fns.new)();
            if gap.is_null() {
               node
            } else {
               (nodes.child_node)(node, gap)
            }
         };
         if node.is_null() {
            return node;
         }
      }
      first = false;
      if item.tag
         && item.icons.is_empty()
         && let Some(fns) = &nodes.text
         && let Some(tagged) = append_tag(node, nodes.child_node, fns, &item.text, item.color(), lead)
      {
         node = tagged;
         after_text = false;
         after_icons = false;
         after_tag = true;
         if node.is_null() {
            return node;
         }
         continue;
      }
      after_tag = false;
      let fill = message.and_then(|id| crate::double_click::header_icon_fill(id, item.owner));
      let fill = fill.or_else(|| {
         let id = message?;
         let press = item.press.is_some();
         crate::double_click::header_name_fill(id, author_of(id)?, item.decorator, press)
      });
      let hovered = item.press.is_some()
         && item.theme.as_deref() == Some("interactive-icon-default")
         && message.is_some_and(|id| crate::double_click::header_name_hovered(id, item.decorator));
      let color = hovered
         .then(|| crate::names::color("interactive-icon-hover"))
         .flatten()
         .or_else(|| item.color());
      if message.is_some()
         && let Some(ground) = item.pill.as_deref().and_then(crate::names::color)
         && let Some(placed) = append_pill(nodes, node, &item, ground, fill)
      {
         node = placed;
         after_text = false;
         after_icons = true;
         continue;
      }
      node = match &nodes.text {
         Some(fns) if item.icons.is_empty() && !item.text.is_empty() => {
            let text = if after_text || (pad_icons && after_icons) {
               format!(" {}", item.text)
            } else {
               item.text
            };
            after_text = true;
            after_icons = false;
            append_text(
               node,
               nodes.child_node,
               fns,
               &text,
               color,
               !pad_icons,
               fill,
               item.tip.as_ref(),
            )
         },
         _ => {
            after_text = false;
            after_icons = !item.icons.is_empty();
            append_icons(nodes, node, icon_size, &item.icons, fill, color, item.press.is_some())
         },
      };
      if node.is_null() {
         return node;
      }
   }
   if pad_icons
      && (after_icons || after_text || after_tag)
      && let Some(fns) = &nodes.text
   {
      node = append_text(node, nodes.child_node, fns, " ", None, false, None, None);
   }
   node
}

/// Message header decorations on arm64
/// ([`phoenix_sigs::locate::header::message_header`]).
#[cfg(arm64_desktop)]
pub mod arm64 {
   use std::{
      cell::Cell,
      ffi::c_void,
      sync::OnceLock,
   };

   use phoenix_hook::image::{
      Image,
      sret_caller,
   };

   use super::{
      ChildNodeFn,
      LEAF_WORDS,
      Nodes,
      PushSvgFn,
      RenderedAccessory,
      SvgNewFn,
      accessories,
      active,
      append_before,
      append_drawn,
      drawn_for_message,
      header_icon_size,
      name_tint,
   };
   #[cfg(target_os = "macos")]
   use super::text_fns;

   type NameProducerFn = unsafe extern "C" fn(
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      f64,
      f64,
      f64,
      f64,
      f64,
      f64,
      f64,
      f64,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
   ) -> *mut c_void;

   struct Symbols {
      orig_name: NameProducerFn,
      /// Builds on the original `child_node`, which is hooked.
      nodes:     Nodes,
      /// Whether the producer's fourth argument is the name's color.
      tints:     bool,
   }

   static SYMBOLS: OnceLock<Symbols> = OnceLock::new();
   static CHILD_NODE_ADDR: std::sync::atomic::AtomicUsize =
      std::sync::atomic::AtomicUsize::new(0);

   /// Discord's node builders, once the header is hooked.
   pub(super) fn nodes() -> Option<&'static Nodes> {
      SYMBOLS.get().map(|symbols| &symbols.nodes)
   }

   /// The `child_node` function this module hooked, or `0` if not installed.
   pub fn child_node_addr() -> usize {
      CHILD_NODE_ADDR.load(std::sync::atomic::Ordering::Acquire)
   }

   std::thread_local! {
      static LAST_NAME_NODE: Cell<usize> = const { Cell::new(0) };
   }

   /// Clears any pending name node so an unmatched row cannot leak its pointer
   /// into a later row's `child_node` call.
   pub fn clear_last_name_node() {
      LAST_NAME_NODE.set(0);
   }

   pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
      let header = match crate::located::HEADER.get(ix) {
         Ok(header) => header,
         Err(err) => {
            log::warn!("desktop headers: {err}, skipping");
            return;
         },
      };
      let Some(name_producer) = header.shared_producer() else {
         log::warn!("desktop headers: no header name calls, skipping");
         return;
      };
      if header.svg.size > LEAF_WORDS * 8 {
         log::warn!(
            "desktop headers: the node SVG leaf is {:#x} bytes, skipping",
            header.svg.size
         );
         return;
      }
      let tints = crate::located::get("header::name_color", || {
         phoenix_sigs::locate::header::name_color(ix, &header)
      })
      .inspect_err(|err| log::warn!("desktop headers: {err}, names keep their color"))
      .is_ok_and(|color| color.producers.contains(&name_producer));
      let Some(svg_new_thunk) = sret_caller(header.svg.new) else {
         log::warn!("desktop headers: no memory for svg_new thunk");
         return;
      };
      // SAFETY: runs from `prepare` before Discord threads execute.
      let Some(orig_name) = (unsafe {
         crate::hook::<NameProducerFn>(
            image,
            name_producer,
            name_producer_detour as *const () as usize,
            "desktop headers: name producer hook failed",
         )
      }) else {
         return;
      };
      // SAFETY: runs from `prepare` before Discord threads execute.
      let Some(orig_child) = (unsafe {
         crate::hook::<ChildNodeFn>(
            image,
            header.child_node,
            child_node_detour as *const () as usize,
            "desktop headers: child_node hook failed",
         )
      }) else {
         return;
      };
      // `header::node_text` finds no `node_new` on Windows arm64, and circus
      // checks it on macOS alone.
      #[cfg(target_os = "macos")]
      let text = text_fns(ix);
      #[cfg(not(target_os = "macos"))]
      let text = None;
      // SAFETY: `sret_caller` thunk and `push_svg` match Discord's signatures.
      let symbols = unsafe {
         Symbols {
            orig_name,
            nodes: Nodes {
               child_node: orig_child,
               svg_new: std::mem::transmute::<usize, SvgNewFn>(svg_new_thunk),
               push_svg: std::mem::transmute::<usize, PushSvgFn>(header.svg.push),
               svg_color: header.svg.color,
               text,
            },
            tints,
         }
      };
      let _ = SYMBOLS.set(symbols);
      crate::names::HEADER_BEFORE.store(true, std::sync::atomic::Ordering::Release);
      CHILD_NODE_ADDR.store(header.child_node, std::sync::atomic::Ordering::Release);
      log::info!(
         "desktop headers: hooked name @ {:#x} and child_node @ {:#x}",
         name_producer,
         header.child_node
      );
   }

   #[allow(clippy::too_many_arguments)]
   unsafe extern "C" fn name_producer_detour(
      a0: usize,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
      a6: usize,
      a7: usize,
      f0: f64,
      f1: f64,
      f2: f64,
      f3: f64,
      f4: f64,
      f5: f64,
      f6: f64,
      f7: f64,
      s0: usize,
      s1: usize,
      s2: usize,
      s3: usize,
      s4: usize,
      s5: usize,
      s6: usize,
      s7: usize,
   ) -> *mut c_void {
      let Some(symbols) = SYMBOLS.get() else {
         return std::ptr::null_mut();
      };
      let tint = symbols
         .tints
         .then(|| std::panic::catch_unwind(name_tint).ok().flatten())
         .flatten();
      let a3 = tint
         .as_ref()
         .map_or(a3, |tint| std::ptr::from_ref(tint).addr());
      // SAFETY: forwards every register and stack word to the original builder,
      // the color swapped for one of the same layout that outlives the call.
      let ret = unsafe {
         (symbols.orig_name)(
            a0, a1, a2, a3, a4, a5, a6, a7, f0, f1, f2, f3, f4, f5, f6, f7, s0, s1, s2, s3, s4, s5,
            s6, s7,
         )
      };
      if active() && !ret.is_null() {
         LAST_NAME_NODE.set(ret as usize);
      }
      ret
   }

   /// Appends `drawn` to `node` as the member list's name add hook does, its
   /// icons in `icon_size` px boxes, or leaves it as it is before the header
   /// hooks are in.
   pub fn append_to_node(
      node: *mut c_void,
      drawn: Vec<RenderedAccessory>,
      icon_size: f32,
   ) -> *mut c_void {
      SYMBOLS.get().map_or(node, |symbols| {
         append_drawn(&symbols.nodes, node, drawn, icon_size, super::NameRow::Member)
      })
   }

   unsafe extern "C" fn child_node_detour(node: *mut c_void, child: *mut c_void) -> *mut c_void {
      let Some(symbols) = SYMBOLS.get() else {
         return node;
      };
      let node = crate::composer::buttons::arm64_before_child_node(node, child);
      let last = LAST_NAME_NODE.get();
      if last == 0 || child as usize != last {
         // SAFETY: forwards `child_node`'s own arguments.
         return unsafe { (symbols.nodes.child_node)(node, child) };
      }
      LAST_NAME_NODE.set(0);
      let message_id = accessories::current_rendering_message_id();
      let mut drawn = if active() && !node.is_null() {
         std::panic::catch_unwind(|| drawn_for_message(message_id)).unwrap_or_default()
      } else {
         Vec::new()
      };
      // The arm64 header only draws icons. Keep their decorator IDs for clicks.
      drawn.retain(|item| !item.icons.is_empty());
      let (before, drawn): (Vec<_>, Vec<_>) = drawn.into_iter().partition(|item| item.before);
      let node = append_before(&symbols.nodes, node, before, message_id);
      // SAFETY: forwards `child_node`'s own arguments, `node` with what goes
      // before the name in it.
      let node = unsafe { (symbols.nodes.child_node)(node, child) };
      if node.is_null() {
         return node;
      }
      append_drawn(
         &symbols.nodes,
         node,
         drawn,
         header_icon_size(&symbols.nodes),
         super::NameRow::Message(message_id),
      )
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[cfg(x86_desktop)]
   #[test]
   fn only_an_aligned_name_of_a_real_length_is_replaced() {
      let plausible = |at, len| HostArc { at, len }.plausible();
      assert!(plausible(0x1000, 0));
      assert!(plausible(0x1008, 32));
      assert!(!plausible(0, 3));
      assert!(!plausible(0x1001, 3));
      assert!(!plausible(0x1000, usize::MAX));
      assert!(!plausible(0x1000, isize::MAX.cast_unsigned()));
   }

   #[test]
   fn smol_str_inlines_short_text_and_borrows_long_text() {
      let short = SmolStr::new("wumpus");
      assert_eq!(short.0[0], 6);
      assert_eq!(&short.0[1..7], b"wumpus");
      assert!(short.0[7..].iter().all(|&byte| byte == 0));

      let text = "a".repeat(SmolStr::INLINE + 1);
      let long = SmolStr::new(&text);
      assert_eq!(long.0[0], SmolStr::STATIC);
      let len = usize::from_ne_bytes(long.0[16..].try_into().unwrap());
      let ptr = usize::from_ne_bytes(long.0[8..16].try_into().unwrap()) as *const u8;
      // SAFETY: the bytes hold an interned `&'static str` of `len` bytes.
      assert_eq!(
         unsafe { std::slice::from_raw_parts(ptr, len) },
         text.as_bytes()
      );

      let cut = SmolStr::new(&"é".repeat(SmolStr::MAX));
      let len = usize::from_ne_bytes(cut.0[16..].try_into().unwrap());
      assert_eq!(len, SmolStr::MAX);
   }
}
