//! What a decorator's drawing says past its text, color and icons, the
//! `decorations` area: tooltips on its nodes, and a person's name, its color
//! and Discord's tag after it, in message headers, the member list, the line
//! over a reply and mentions.

use std::{
   collections::HashMap,
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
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

use phoenix_runtime::{
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};

use crate::{
   accessories::RenderedAccessory,
   headers::SmolStr,
   surfaces::unhooked,
};

/// `tooltip(node, &text, placement, delay_secs, delay_nanos) -> node`, moving
/// the text in.
type TooltipFn = unsafe extern "C" fn(*mut c_void, *const SmolStr, u8, u64, u32) -> *mut c_void;

static TOOLTIP: OnceLock<TooltipFn> = OnceLock::new();

/// What was hooked, as `supports` names it.
pub static HEADER_NAME: AtomicBool = AtomicBool::new(false);
pub static HEADER_BEFORE: AtomicBool = AtomicBool::new(false);
pub static HEADER_TIME: AtomicBool = AtomicBool::new(false);
pub static HEADER_COLOR: AtomicBool = AtomicBool::new(false);
pub static MEMBER_NAME: AtomicBool = AtomicBool::new(false);
pub static MEMBER_COLOR: AtomicBool = AtomicBool::new(false);
pub static HEADER_TAG: AtomicBool = AtomicBool::new(false);
static REPLY_NAME: AtomicBool = AtomicBool::new(false);
static MENTION_NAME: AtomicBool = AtomicBool::new(false);

/// What this build does with each part of a drawing's detail.
fn supported() -> Vec<&'static str> {
   let hooked = |flag: &AtomicBool| flag.load(Ordering::Acquire);
   let mut parts = Vec::new();
   if crate::gpui::supports_accessories() {
      parts.extend(["content-pieces", "badge"]);
   }
   if TOOLTIP.get().is_some() {
      parts.extend(["tooltip", "stacked"]);
   }
   for (part, on) in [
      ("panel-tooltip", crate::composer::buttons::has_tooltips()),
      ("before", hooked(&HEADER_BEFORE)),
      ("after-time", hooked(&HEADER_TIME)),
      ("name", hooked(&HEADER_NAME) && hooked(&MEMBER_NAME)),
      ("name-color", hooked(&HEADER_COLOR) && hooked(&MEMBER_COLOR)),
      ("reply-name", hooked(&REPLY_NAME)),
      ("mention-name", hooked(&MENTION_NAME)),
      ("hide-tag", hooked(&HEADER_TAG)),
      ("cards", crate::profile::hooked()),
      ("versions", crate::bodies::draws_versions()),
      ("header-pill", crate::headers::draws_pills()),
      ("header-menu", header_menus()),
      ("row-opacity", crate::gpui::supports_accessories()),
      ("images", crate::channels::hooked() && crate::gpui::draws_images()),
      ("pins", crate::pins::ready()),
      ("boxes", crate::box_trees::ready()),
      #[cfg(all(windows, x86_desktop))]
      ("file-cards", crate::file_cards::ready()),
      #[cfg(all(windows, x86_desktop))]
      ("forward-dialog", crate::forward_dialog::ready()),
      ("pin-menu", crate::pins::ready() && crate::popout::ready()),
      ("menu-sliders", crate::menu_sliders::ready()),
      #[cfg(x86_desktop)]
      ("viewer-menu", crate::context_menu::places::viewer()),
      ("gif-multi-select", crate::gif_picker::takes_several()),
      ("media-blur", crate::elements::blurs()),
      ("text-blur", crate::elements::blurs()),
   ] {
      if on {
         parts.push(part);
      }
   }
   parts
}

pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.op {
      "supports" => serde_json::to_string(&supported()).map_err(|_| SurfaceError::Failed),
      crate::pins::MENU => crate::pins::menu(call.plugin, call.args),
      other => Err(unhooked(call.area, other)),
   }
}

/// The kind of listener that hears right presses on what its plugin draws
/// after a message's author.
const HEADER_MENU: &str = "header-menu";

fn header_menus() -> bool {
   crate::pins::ready() && crate::popout::ready() && crate::headers::marks()
}

/// Tells the plugin of `decorator` that what it drew in the header of
/// `message`, maybe after the name of `user`, was pressed with the right button at `at`. False when it does not
/// listen.
pub fn header_pressed(
   decorator: u64,
   message: u64,
   user: Option<u64>,
   at: (f32, f32),
) -> bool {
   let Some(plugin) = phoenix_runtime::wasm_decorator_plugin(decorator) else {
      return false;
   };
   let Some(listener) = crate::surfaces::of(phoenix_runtime::Surface::Decorations, HEADER_MENU)
      .into_iter()
      .find(|listener| listener.plugin == plugin)
   else {
      return false;
   };
   let mut payload = serde_json::json!({ "message": message.to_string() });
   if let Some(user) = user {
      payload["user"] = user.to_string().into();
   }
   crate::pins::asks(&listener, payload, at);
   true
}

pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if listener.kind == HEADER_MENU {
      if !header_menus() {
         return Err(unhooked(listener.area, HEADER_MENU));
      }
      crate::double_click::set_header_menus(true);
      return Ok(());
   }
   if listener.kind == crate::pins::KIND {
      return crate::pins::listened(listener);
   }
   if listener.kind == crate::box_trees::KIND {
      return crate::box_trees::listened(listener);
   }
   #[cfg(all(windows, x86_desktop))]
   if listener.kind == crate::forward_dialog::KIND && crate::forward_dialog::ready() {
      return Ok(());
   }
   Err(unhooked(listener.area, &listener.kind))
}

pub fn unlistened(listener: &SurfaceListener) {
   if listener.kind == HEADER_MENU {
      let left = crate::surfaces::of(phoenix_runtime::Surface::Decorations, HEADER_MENU)
         .iter()
         .any(|other| other.id != listener.id);
      crate::double_click::set_header_menus(left);
   }
   crate::pins::unlistened(listener);
   crate::box_trees::unlistened(listener);
}

type Known = HashMap<String, (Instant, Option<u32>)>;

/// The theme colors [`color`] read last.
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

/// Has [`color`] read all again, as the theme changed.
pub fn forget_colors() {
   *KNOWN.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// `theme` as [`color`] has it, or `argb` where that names nothing.
pub fn themed(theme: Option<&str>, argb: Option<u32>) -> Option<u32> {
   theme.and_then(color).or(argb)
}

/// The color plugins name `name`, as ARGB: `#rrggbb`, or a color of Discord's
/// theme, read again at most once a second since a read copies its table.
pub fn color(name: &str) -> Option<u32> {
   const FRESH: Duration = Duration::from_secs(1);
   /// Names kept before all are read anew.
   const MOST: usize = 256;
   if let Some(hex) = name.strip_prefix('#') {
      return hex_color(hex);
   }
   let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
   let fresh = known()
      .as_ref()
      .and_then(|known| known.get(name))
      .filter(|(at, _)| at.elapsed() < FRESH)
      .map(|(_, color)| *color);
   if let Some(color) = fresh {
      return color;
   }
   let palette = crate::mana_theme::sunbird_palette();
   let read = crate::mana_theme::read_token(name).or(match name {
      "text-default" | "text-normal" => Some(palette.text),
      "text-muted" => Some(palette.text_muted),
      _ => None,
   });
   let color = read.map(crate::mana_theme::color_to_argb);
   let mut held = known();
   let kept = held.get_or_insert_with(HashMap::new);
   if kept.len() >= MOST {
      kept.clear();
   }
   kept.insert(name.to_owned(), (Instant::now(), color));
   drop(held);
   color
}

fn hex_color(hex: &str) -> Option<u32> {
   (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
      .then(|| u32::from_str_radix(hex, 16).ok())
      .flatten()
      .map(|rgb| 0xFF00_0000 | rgb)
}

/// The first of what `items`, by priority, have for one part of a name.
pub fn first<'a>(
   items: &'a [RenderedAccessory],
   part: impl Fn(&'a crate::accessories::Names) -> Option<&'a String>,
) -> Option<&'a str> {
   items
      .iter()
      .filter_map(|item| item.names.as_deref())
      .find_map(part)
      .map(String::as_str)
}

/// Finds what draws tooltips and hooks replies, mentions and Discord's tag.
pub fn install(
   #[cfg_attr(
      not(x86_desktop),
      expect(unused_variables, reason = "nothing hooked there")
   )]
   image: &phoenix_hook::image::Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
) {
   locate(ix);
   #[cfg(x86_desktop)]
   x86::install(image, ix);
}

fn locate(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::NODE_TOOLTIP.get(ix) {
      // SAFETY: decoded from Discord's own calls with this signature: the
      // node, the text's address, a byte and the delay.
      Ok(tooltip) => {
         let _ = TOOLTIP.set(unsafe { std::mem::transmute::<usize, TooltipFn>(tooltip) });
      },
      Err(err) => log::warn!("names: {err}, icons after names have no tooltips"),
   }
}

/// Whether nodes take tooltips.
pub fn has_tooltips() -> bool {
   TOOLTIP.get().is_some()
}

/// Gives `node` the tooltip `text`, shown at once like the one on the owner's
/// crown.
///
/// # Safety
///
/// `node` is a live handle this owns, on the thread that builds nodes.
pub unsafe fn with_tooltip(node: *mut c_void, text: &str) -> *mut c_void {
   let Some(tooltip) = TOOLTIP.get().filter(|_| !node.is_null()) else {
      return node;
   };
   let text = SmolStr::shared(text);
   // SAFETY: forwarded from the caller; the text's 24 bytes move in.
   unsafe { tooltip(node, &raw const text, 0, 0, 0) }
}

#[cfg(x86_desktop)]
mod x86 {
   use std::{
      ffi::c_void,
      sync::{
         OnceLock,
         atomic::Ordering,
      },
   };

   use phoenix_hook::image::Image;
   use phoenix_sigs::locate::names::{
      HeaderTag,
      ReplyName,
   };

   use super::{
      HEADER_TAG,
      MENTION_NAME,
      REPLY_NAME,
      color,
      first,
   };
   use crate::members::{
      HEADERS,
      MIN_SNOWFLAKE,
   };

   /// Hooks the line over a reply, the mentions in chat text and the tag
   /// after an author's name.
   pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
      match crate::located::REPLY_NAME.get(ix) {
         Ok(found) => install_reply(image, found),
         Err(err) => log::warn!("names: {err}, replies keep Discord's names"),
      }
      match crate::located::MENTION_STYLE.get(ix) {
         Ok(found) => install_mentions(image, found.push, found.user),
         Err(err) => log::warn!("names: {err}, mentions keep Discord's names"),
      }
      match crate::located::HEADER_TAG.get(ix) {
         Ok(found) => hook_header_tag(image, &found),
         Err(err) => log::warn!("names: {err}, Discord's tag stays"),
      }
   }

   /// The builder's own nine arguments and the caller's stack after them, all
   /// whole registers or stack words. Returns the row's node.
   type ReplyFn = unsafe extern "C" fn(
      usize,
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
      usize,
   ) -> *mut c_void;

   static REPLY: OnceLock<(ReplyName, ReplyFn)> = OnceLock::new();

   fn install_reply(image: &Image<'static>, found: ReplyName) {
      // SAFETY: runs from `prepare` before Discord's threads; the detour
      // forwards every argument the builder takes.
      let orig = unsafe {
         crate::hook::<ReplyFn>(
            image,
            found.func,
            reply_detour as *const () as usize,
            "names: reply hook failed",
         )
      };
      if let Some(orig) = orig {
         let _ = REPLY.set((found, orig));
         REPLY_NAME.store(true, Ordering::Release);
         log::info!("names: hooked replies @ {:#x}", found.func);
      }
   }

   /// The words of an `Option<String>`, its capacity first.
   type Name = [usize; 3];
   /// Bytes of an `Option<Hsla>`.
   const COLOR: usize = 20;

   /// Discord keeps the props for as long as the message is on screen and only
   /// lends them to the builder, which copies what it draws. So they say
   /// another name for the length of the call and are put back after it.
   unsafe extern "C" fn reply_detour(
      a0: usize,
      props: *mut u8,
      a2: usize,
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
      let (found, orig) = REPLY.wait();
      // SAFETY: the builder's own props, live for its call.
      let (name, color) = std::panic::catch_unwind(|| unsafe { reply_for(found, props) })
         .ok()
         .flatten()
         .unwrap_or_default();
      // SAFETY: the locator found both fields in the builder's own reads of
      // these props, `name` outlives the call, and the old bytes go back
      // before anything can drop them.
      unsafe {
         let old = name
            .as_deref()
            .and_then(|name| swap_name(props.add(found.name).cast(), name));
         let tint = color.map(|argb| {
            let slot = props.add(found.color).cast::<[u8; COLOR]>();
            let old = slot.read();
            slot.write(tint_bytes(argb));
            (slot, old)
         });
         let node = orig(a0, props, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11);
         if let Some(old) = old {
            props.add(found.name).cast::<Name>().write_unaligned(old);
         }
         if let Some((slot, old)) = tint {
            slot.write(old);
         }
         node
      }
   }

   /// The name and color plugins draw for who the reply in `props` answers.
   ///
   /// # Safety
   ///
   /// `props` is null or the reply builder's live props.
   unsafe fn reply_for(
      found: &ReplyName,
      props: *const u8,
   ) -> Option<(Option<String>, Option<u32>)> {
      if props.is_null() || !HEADERS.active() {
         return None;
      }
      // SAFETY: the locator found the id behind its tag there.
      let user = unsafe {
         if props.add(found.user).read() != 1 {
            return None;
         }
         props.add(found.user + 8).cast::<u64>().read_unaligned()
      };
      if user < MIN_SNOWFLAKE {
         return None;
      }
      let items = HEADERS.lookup_later(user)?;
      Some((
         first(&items, |names| names.reply.as_ref()).map(ToOwned::to_owned),
         first(&items, |names| names.color.as_ref()).and_then(color),
      ))
   }

   /// Has the `Option<String>` at `slot` lend out `name`, and returns the bytes
   /// it held. A `None` stays one.
   ///
   /// # Safety
   ///
   /// `slot` is a live `Option<String>`, and gets its bytes back before `name`
   /// goes or anything drops it.
   pub(super) unsafe fn swap_name(slot: *mut Name, name: &str) -> Option<Name> {
      // SAFETY: forwarded from the caller.
      unsafe {
         let old = slot.read_unaligned();
         // No capacity goes past `isize::MAX`; `None` is one that does.
         if old[0] > isize::MAX.cast_unsigned() {
            return None;
         }
         slot.write_unaligned([name.len(), name.as_ptr().expose_provenance(), name.len()]);
         Some(old)
      }
   }

   /// `Some(Hsla)` of `argb`: a `u32` tag, then four `f32`s.
   fn tint_bytes(argb: u32) -> [u8; COLOR] {
      let mut bytes = [0; COLOR];
      bytes[..4].copy_from_slice(&1u32.to_ne_bytes());
      for (at, part) in crate::gpui::argb_to_hsla(argb).into_iter().enumerate() {
         bytes[4 + at * 4..][..4].copy_from_slice(&part.to_ne_bytes());
      }
      bytes
   }

   /// `push(&mut markup, text ptr, text len, &style, &link)`, with a word more
   /// than it takes.
   type PushFn = unsafe extern "C" fn(
      *mut c_void,
      *const u8,
      usize,
      *const c_void,
      *const [u64; 2],
      usize,
   ) -> usize;

   static PUSH: OnceLock<(PushFn, u64)> = OnceLock::new();

   fn install_mentions(image: &Image<'static>, push: usize, user: u64) {
      // SAFETY: runs from `prepare` before Discord's threads; the detour has
      // the push's arguments.
      let orig = unsafe {
         crate::hook::<PushFn>(
            image,
            push,
            push_detour as *const () as usize,
            "names: mention hook failed",
         )
      };
      if let Some(orig) = orig {
         let _ = PUSH.set((orig, user));
         MENTION_NAME.store(true, Ordering::Release);
         log::info!("names: hooked mentions @ {push:#x}");
      }
   }

   /// `ours` in place of a person's name in text, which Discord writes without
   /// an `@` where it doesn't mention them, as in "Ann pinned a message".
   pub(super) fn in_place_of<'a>(theirs: &[u8], ours: &'a str) -> &'a str {
      if theirs.starts_with(b"@") {
         ours
      } else {
         ours.strip_prefix('@').unwrap_or(ours)
      }
   }

   unsafe extern "C" fn push_detour(
      markup: *mut c_void,
      text: *const u8,
      len: usize,
      style: *const c_void,
      link: *const [u64; 2],
      spare: usize,
   ) -> usize {
      let (orig, user) = PUSH.wait();
      let name = std::panic::catch_unwind(|| {
         if link.is_null() || text.is_null() || !HEADERS.active() {
            return None;
         }
         // SAFETY: the link is live for the call, and opens with its kind and
         // what the kind carries.
         let [kind, id] = unsafe { link.read_unaligned() };
         if kind != *user || id < MIN_SNOWFLAKE {
            return None;
         }
         let items = HEADERS.lookup_later(id)?;
         // SAFETY: the caller's text, live for the call.
         let theirs = unsafe { std::slice::from_raw_parts(text, len) };
         first(&items, |names| names.mention.as_ref())
            .map(|ours| in_place_of(theirs, ours).to_owned())
      })
      .ok()
      .flatten();
      let (text, len) = name
         .as_ref()
         .map_or((text, len), |name| (name.as_ptr(), name.len()));
      // SAFETY: the caller's own arguments, the text one that outlives the
      // call, which copies it.
      unsafe { orig(markup, text, len, style, link, spare) }
   }

   /// `tag(kind, verified, &theme) -> node`, its other registers passed on.
   type TagFn = unsafe extern "C" fn(usize, usize, usize, usize) -> *mut c_void;

   static TAG: OnceLock<TagFn> = OnceLock::new();

   /// Points the calls making the APP tag in message headers at a detour that
   /// makes an empty node in its place where a plugin hides it.
   fn hook_header_tag(image: &Image<'static>, found: &HeaderTag) {
      // SAFETY: the calls' own target, stored before one can reach the detour.
      let _ = TAG.set(unsafe { std::mem::transmute::<usize, TagFn>(found.tag) });
      let mut hooked = 0;
      for &site in &found.sites {
         // SAFETY: runs from `prepare` before Discord's threads; the detour
         // takes the call's own arguments.
         match unsafe { image.hook_call(site, &[], tag_detour as *const () as usize) } {
            Ok(target) if target == found.tag => {
               hooked += 1;
               log::info!("names: hooked the app tag @ {site:#x}");
            },
            Ok(target) => log::warn!("names: {site:#x} called {target:#x}"),
            Err(err) => log::warn!("names: app tag hook failed: {err}"),
         }
      }
      HEADER_TAG.store(
         hooked > 0 && hooked == found.sites.len(),
         Ordering::Release,
      );
   }

   unsafe extern "C" fn tag_detour(
      kind: usize,
      verified: usize,
      theme: usize,
      spare: usize,
   ) -> *mut c_void {
      let hidden = std::panic::catch_unwind(crate::headers::hides_tag).unwrap_or(false);
      if hidden && let Some(empty) = crate::headers::empty_node() {
         return empty;
      }
      // SAFETY: the call's own arguments.
      unsafe { TAG.wait()(kind, verified, theme, spare) }
   }
}

#[cfg(test)]
mod tests {
   #[test]
   fn hex_colors_need_all_six_digits() {
      assert_eq!(super::color("#5865F2"), Some(0xFF58_65F2));
      for wrong in ["#fff", "#5865F2AA", "#+12345", "#"] {
         assert_eq!(super::color(wrong), None, "{wrong}");
      }
   }

   #[cfg(x86_desktop)]
   #[test]
   fn a_lent_name_goes_back_and_none_stays_none() {
      let mut held = Some("Ann".to_owned());
      // SAFETY: a live `Option<String>` that gets its bytes back below.
      unsafe {
         let slot = (&raw mut held).cast::<[usize; 3]>();
         let old = super::x86::swap_name(slot, "Annette").expect("it holds a name");
         assert_eq!((*slot.cast::<Option<String>>()).as_deref(), Some("Annette"));
         slot.write(old);
         assert_eq!(held.as_deref(), Some("Ann"));
         let mut none = None::<String>;
         assert!(super::x86::swap_name((&raw mut none).cast(), "Ann").is_none());
         assert_eq!(none, None);
      }
   }

   #[cfg(x86_desktop)]
   #[test]
   fn a_name_that_is_no_mention_gets_no_at_sign() {
      use super::x86::in_place_of;
      assert_eq!(in_place_of(b"@Ann", "@Annette"), "@Annette");
      assert_eq!(in_place_of(b"@Ann", "Annette"), "Annette");
      assert_eq!(in_place_of(b"Ann", "@Annette"), "Annette");
   }
}
