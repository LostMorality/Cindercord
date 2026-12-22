//! Keeps the message box's autocomplete popup readable under a theme.
//!
//! A theme's surfaces can be see-through, and the popup (slash commands,
//! mentions, channels, emoji) floats over the chat, so the messages behind it
//! showed through its rows. While a theme shows, the popup's own fill is laid
//! over the theme's opaque floor before Discord paints it
//! ([`phoenix_sigs::locate::autocomplete_surface`]).

use std::sync::OnceLock;

use phoenix_hook::image::Image;
use phoenix_sigs::locate::autocomplete_surface::MOST_CHAT;
use phoenix_themes::Color;

/// `fn(surface, color) -> surface`.
type NamedFn = unsafe extern "C" fn(*mut u8, u32) -> *mut u8;
/// `fn(out, div, color) -> out`.
type ChatFn = unsafe extern "C" fn(*mut u8, *mut u8, u32) -> *mut u8;

static NAMED: OnceLock<NamedFn> = OnceLock::new();
/// The fill each of the chat's calls made, by its place in `Fills::chat`.
static CHAT: [OnceLock<ChatFn>; MOST_CHAT] = [const { OnceLock::new() }; MOST_CHAT];

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let fills = match crate::located::AUTOCOMPLETE_FILLS.get(ix) {
      Ok(fills) => fills,
      Err(err) => {
         log::warn!("autocomplete floor: {err}");
         return;
      },
   };
   let named = named_detour as *const () as usize;
   for site in fills.named {
      // SAFETY: runs before Discord's threads; the detour has the fill's ABI,
      // and every site calls the same fill.
      if let Some(fill) =
         unsafe { crate::hook_call::<NamedFn>(image, site, named, "autocomplete floor") }
      {
         let _ = NAMED.set(fill);
      }
   }
   let detours: [ChatFn; MOST_CHAT] = [
      chat_detour::<0>,
      chat_detour::<1>,
      chat_detour::<2>,
      chat_detour::<3>,
      chat_detour::<4>,
      chat_detour::<5>,
   ];
   for ((site, detour), real) in fills.chat.into_iter().zip(detours).zip(&CHAT) {
      let detour = detour as *const () as usize;
      // SAFETY: as above, for the chat's fill; each call has its own detour.
      if let Some(fill) =
         unsafe { crate::hook_call::<ChatFn>(image, site, detour, "autocomplete floor") }
      {
         let _ = real.set(fill);
      }
   }
}

/// `color` over the theme's floor, or `color` itself without a theme.
fn floored(color: u32) -> u32 {
   crate::mana_theme::floored(Color::from_rgba_u32(color)).to_rgba_u32()
}

unsafe extern "C" fn named_detour(surface: *mut u8, color: u32) -> *mut u8 {
   // SAFETY: forwards Discord's own call, only the color changed.
   unsafe { NAMED.wait()(surface, floored(color)) }
}

unsafe extern "C" fn chat_detour<const CALL: usize>(
   out: *mut u8,
   div: *mut u8,
   color: u32,
) -> *mut u8 {
   // SAFETY: forwards Discord's own call, only the color changed.
   unsafe { CHAT[CALL].wait()(out, div, floored(color)) }
}
