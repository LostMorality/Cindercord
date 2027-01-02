//! `ui.decorate`: what wasm plugins draw beside Discord's messages, names,
//! channels and server tooltips, asked for per item by the platforms'
//! drawing workers.

use std::sync::{
   Mutex,
   Weak,
   atomic::{
      AtomicU32,
      AtomicUsize,
      Ordering,
   },
};

use wasmtime::component::Resource;

use crate::{
   Decoration,
   Glyph,
   Piece,
   Rendered,
   WasmDecorator,
   permissions::Permissions,
   wasm::{
      Guest,
      bindings::{
         exports::sunbird::plugin::ui_handler::Event as UiEvent,
         sunbird::plugin::ui,
      },
      imports::refusal,
      lock,
      session::{
         Busy,
         Session,
      },
   },
};

struct Registration {
   decorator: WasmDecorator,
   session:   Weak<Session>,
   tag:       u32,
   /// Set through `decorator.set-pressable`.
   pressable: bool,
   /// Set through `decorator.set-tag`.
   filled:    bool,
   /// Set through `decorator.set-owner-crown`.
   crown:     bool,
}

static REGISTRATIONS: Mutex<Vec<Registration>> = Mutex::new(Vec::new());
/// Registrations per [`Decoration`], read on Discord's render paths without
/// the lock.
static COUNTS: [AtomicUsize; 22] = [const { AtomicUsize::new(0) }; 22];

const fn slot(decoration: Decoration) -> usize {
   match decoration {
      Decoration::MessageContent => 0,
      Decoration::MessageHeader => 1,
      Decoration::MemberName => 2,
      Decoration::AuthorName => 3,
      Decoration::ChannelStart => 4,
      Decoration::ChannelEnd => 5,
      Decoration::VoiceUser => 17,
      Decoration::VoiceCard => 18,
      Decoration::IncomingCall => 20,
      Decoration::ServerTooltip => 6,
      Decoration::ProfileSection => 7,
      Decoration::MessageContentMarkup => 8,
      Decoration::MessageText => 9,
      Decoration::MessageEdits => 10,
      Decoration::MessageRow => 11,
      Decoration::MessageToolbar => 12,
      Decoration::MessageMedia => 13,
      Decoration::MessageMark => 14,
      Decoration::ComposerCount => 15,
      Decoration::TimeoutTooltip => 16,
      Decoration::MemberListTop => 19,
      Decoration::MessageReactions => 21,
   }
}

/// The places `ui.decorate` takes by name. Profile sections come through
/// `add-profile-section` instead.
#[must_use]
pub fn named(name: &str) -> Option<Decoration> {
   Some(match name {
      "message-content" => Decoration::MessageContent,
      "message-content-markup" => Decoration::MessageContentMarkup,
      "message-header" => Decoration::MessageHeader,
      "message-mark" => Decoration::MessageMark,
      "timeout-tooltip" => Decoration::TimeoutTooltip,
      "message-text" => Decoration::MessageText,
      "member-name" => Decoration::MemberName,
      "author-name" => Decoration::AuthorName,
      "channel-start" => Decoration::ChannelStart,
      "channel-end" => Decoration::ChannelEnd,
      "voice-user" => Decoration::VoiceUser,
      "voice-card" => Decoration::VoiceCard,
      "incoming-call" => Decoration::IncomingCall,
      "server-tooltip" => Decoration::ServerTooltip,
      "message-edits" => Decoration::MessageEdits,
      "message-row" => Decoration::MessageRow,
      "message-toolbar" => Decoration::MessageToolbar,
      "message-media" => Decoration::MessageMedia,
      "composer-count" => Decoration::ComposerCount,
      "member-list-top" => Decoration::MemberListTop,
      "message-reactions" => Decoration::MessageReactions,
      _ => return None,
   })
}

/// A plugin's registration, which it takes down when dropped.
pub struct Decorator(WasmDecorator);

impl Drop for Decorator {
   fn drop(&mut self) {
      lock(&REGISTRATIONS).retain(|registration| registration.decorator.id != self.0.id);
      COUNTS[slot(self.0.decoration)].fetch_sub(1, Ordering::AcqRel);
      if let Some(platform) = crate::platform() {
         platform.decorator_removed(&self.0);
      }
   }
}

impl Guest {
   pub(crate) fn add_decorator(
      &mut self,
      tag: u32,
      decoration: Decoration,
      priority: i32,
      title: String,
   ) -> Result<Resource<Decorator>, ui::UiError> {
      static NEXT: AtomicU32 = AtomicU32::new(1);
      if let Some(platform) = crate::platform() {
         platform.supports_decoration(decoration).map_err(refusal)?;
      }
      // GPUI packs the registration and piece into a single listener pointer.
      let id = NEXT
         .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
         .map_err(|_| ui::UiError::Failed)?;
      let id = u64::from(id);
      let decorator = WasmDecorator {
         id,
         plugin: self.plugin.name.clone(),
         decoration,
         priority,
         title,
      };
      let resource = self
         .table
         .push(Decorator(decorator.clone()))
         .map_err(|_| ui::UiError::Failed)?;
      COUNTS[slot(decorator.decoration)].fetch_add(1, Ordering::AcqRel);
      lock(&REGISTRATIONS).push(Registration {
         decorator: decorator.clone(),
         session: self.session.clone(),
         tag,
         pressable: false,
         filled: false,
         crown: false,
      });
      if let Some(platform) = crate::platform() {
         platform.decorator_added(&decorator);
      }
      Ok(resource)
   }
}

impl ui::HostDecorator for Guest {
   fn invalidate(&mut self, decorator: Resource<Decorator>, id: Option<u64>) {
      if let Ok(decorator) = self.table.get(&decorator)
         && let Some(platform) = crate::platform()
      {
         platform.redecorate(&decorator.0, id);
      }
   }

   fn set_pressable(
      &mut self,
      decorator: Resource<Decorator>,
      on: bool,
   ) -> Result<(), ui::UiError> {
      let decorator = self
         .table
         .get(&decorator)
         .map_err(|_| ui::UiError::Failed)?
         .0
         .clone();
      if on
         && !(matches!(
            decorator.decoration,
            Decoration::ChannelStart
               | Decoration::ChannelEnd
               | Decoration::IncomingCall
               | Decoration::AuthorName
         ) && crate::platform().is_some_and(|platform| {
               platform.pressable_decorations(decorator.decoration)
            }))
      {
         return Err(ui::UiError::NotOnThisPlatform);
      }
      let changed = lock(&REGISTRATIONS)
         .iter_mut()
         .find(|registration| registration.decorator.id == decorator.id)
         .is_some_and(|registration| std::mem::replace(&mut registration.pressable, on) != on);
      if changed && let Some(platform) = crate::platform() {
         platform.redecorate(&decorator, None);
      }
      Ok(())
   }

   fn set_tag(&mut self, decorator: Resource<Decorator>, on: bool) -> Result<(), ui::UiError> {
      let decorator = self
         .table
         .get(&decorator)
         .map_err(|_| ui::UiError::Failed)?
         .0
         .clone();
      if on
         && (cfg!(any(target_os = "android", target_os = "ios"))
            || !matches!(
               decorator.decoration,
               Decoration::MemberName | Decoration::AuthorName | Decoration::MessageHeader
            ))
      {
         return Err(ui::UiError::NotOnThisPlatform);
      }
      let changed = lock(&REGISTRATIONS)
         .iter_mut()
         .find(|registration| registration.decorator.id == decorator.id)
         .is_some_and(|registration| std::mem::replace(&mut registration.filled, on) != on);
      if changed && let Some(platform) = crate::platform() {
         platform.redecorate(&decorator, None);
      }
      Ok(())
   }

   fn set_owner_crown(
      &mut self,
      decorator: Resource<Decorator>,
      on: bool,
   ) -> Result<(), ui::UiError> {
      let decorator = self
         .table
         .get(&decorator)
         .map_err(|_| ui::UiError::Failed)?
         .0
         .clone();
      if on && decorator.decoration != Decoration::MemberName {
         return Err(ui::UiError::NotOnThisPlatform);
      }
      let changed = lock(&REGISTRATIONS)
         .iter_mut()
         .find(|registration| registration.decorator.id == decorator.id)
         .is_some_and(|registration| std::mem::replace(&mut registration.crown, on) != on);
      if changed && let Some(platform) = crate::platform() {
         platform.redecorate(&decorator, None);
      }
      Ok(())
   }

   fn drop(&mut self, decorator: Resource<Decorator>) -> wasmtime::Result<()> {
      self.table.delete(decorator)?;
      Ok(())
   }
}

/// Asks again for what plugin `plugin` draws, once its `init` has returned.
/// Items drawn while it was starting were asked while its store was held,
/// so they came back empty and stayed cached that way.
pub(crate) fn started(plugin: &str) {
   let decorators = lock(&REGISTRATIONS)
      .iter()
      .filter(|registration| registration.decorator.plugin == plugin)
      .map(|registration| registration.decorator.clone())
      .collect::<Vec<_>>();
   if let Some(platform) = crate::platform() {
      for decorator in &decorators {
         platform.redecorate(decorator, None);
      }
   }
}

#[must_use]
pub fn active(decoration: Decoration) -> bool {
   COUNTS[slot(decoration)].load(Ordering::Acquire) > 0
}

/// Whether a decorator at `decoration` was made pressable.
#[must_use]
pub fn pressable(decoration: Decoration) -> bool {
   lock(&REGISTRATIONS)
      .iter()
      .any(|registration| registration.pressable && registration.decorator.decoration == decoration)
}

/// How often [`render`] asks a decorator whose plugin was busy, each ask
/// waiting on the plugin as long as a blocking hook does.
const BUSY_TRIES: usize = 8;

/// What `ask` gives for each of `decorators`. One that is busy is asked again
/// once the others were, [`BUSY_TRIES`] times at most, since what a row
/// draws is kept and a decorator that was skipped would stay undrawn on it.
/// What they give keeps the order of `decorators`, whichever was busy.
fn settle<T>(decorators: Vec<u64>, mut ask: impl FnMut(u64) -> Result<Option<T>, Busy>) -> Vec<T> {
   let mut answers = decorators
      .into_iter()
      .map(|decorator| (decorator, Err(Busy)))
      .collect::<Vec<_>>();
   for _ in 0..BUSY_TRIES {
      let mut busy = false;
      for (decorator, answer) in &mut answers {
         if answer.is_err() {
            *answer = ask(*decorator);
            busy |= answer.is_err();
         }
      }
      if !busy {
         break;
      }
   }
   answers
      .into_iter()
      .filter_map(|(_, answer)| answer.ok().flatten())
      .collect()
}

/// What each plugin decorating at `decoration` draws for `id`, by priority.
/// Blocks on each plugin, and on a busy one more than once.
#[must_use]
pub fn render(decoration: Decoration, id: u64) -> Vec<Rendered> {
   // Plugins may register or drop decorators, so the lock goes before calling them.
   let decorators = lock(&REGISTRATIONS)
      .iter()
      .filter(|registration| registration.decorator.decoration == decoration)
      .map(|registration| registration.decorator.id)
      .collect::<Vec<_>>();
   let mut drawn = settle(decorators, |decorator| render_one(decorator, id));
   drawn.sort_by_key(|rendered| rendered.priority);
   drawn
}

/// The session and plugin tag of `decorator`, while it is registered.
pub(crate) fn owner(decorator: u64) -> Option<(Weak<Session>, u32)> {
   lock(&REGISTRATIONS)
      .iter()
      .find(|registration| registration.decorator.id == decorator)
      .map(|registration| (registration.session.clone(), registration.tag))
}

/// The plugin that registered `decorator`, while it is registered.
#[must_use]
pub fn plugin_of(decorator: u64) -> Option<String> {
   lock(&REGISTRATIONS)
      .iter()
      .find(|registration| registration.decorator.id == decorator)
      .map(|registration| registration.decorator.plugin.clone())
}

/// Non-blocking variant of [`render`]: returns `None` if any active decorator's
/// plugin store is currently busy so the caller can fall back to a worker.
#[must_use]
pub fn try_render(decoration: Decoration, id: u64) -> Option<Vec<Rendered>> {
   render_all(decoration, id, false).ok()
}

/// Like [`render`], or [`Busy`] when a decorator's plugin stayed busy.
pub fn render_or_busy(decoration: Decoration, id: u64) -> Result<Vec<Rendered>, Busy> {
   render_all(decoration, id, true)
}

fn render_all(decoration: Decoration, id: u64, wait: bool) -> Result<Vec<Rendered>, Busy> {
   if !active(decoration) {
      return Ok(Vec::new());
   }
   let decorators = lock(&REGISTRATIONS)
      .iter()
      .filter(|registration| registration.decorator.decoration == decoration)
      .map(|registration| registration.decorator.id)
      .collect::<Vec<_>>();
   let mut drawn = Vec::new();
   for decorator in decorators {
      if let Some(rendered) = render_one_with(decorator, id, wait)? {
         drawn.push(rendered);
      }
   }
   drawn.sort_by_key(|rendered| rendered.priority);
   Ok(drawn)
}

/// What `decorator` draws for `id`, or [`Busy`] when another step held its
/// store too long.
///
/// `None` when it draws nothing or its plugin is gone, stopped or trapped.
/// Plugins may register or drop decorators, so the lock goes before calling
/// them.
pub fn render_one(decorator: u64, id: u64) -> Result<Option<Rendered>, Busy> {
   render_one_with(decorator, id, true)
}

fn render_one_with(decorator: u64, id: u64, wait: bool) -> Result<Option<Rendered>, Busy> {
   let Some((session, tag, priority, decoration, pressable, filled, crown)) = lock(&REGISTRATIONS)
      .iter()
      .find(|registration| registration.decorator.id == decorator)
      .map(|registration| {
         (
            registration.session.clone(),
            registration.tag,
            registration.decorator.priority,
            registration.decorator.decoration,
            registration.pressable,
            registration.filled,
            registration.crown,
         )
      })
   else {
      return Ok(None);
   };
   let Some(session) = session.upgrade() else {
      return Ok(None);
   };
   let call = async |accessor: &wasmtime::component::Accessor<crate::wasm::Guest>,
                     exports: &crate::wasm::Exports| {
      let Some(handler) = exports.ui.as_ref() else {
         return Ok(None);
      };
      accessor.with(|mut access| access.get().detail = None);
      let rendered = handler.call_render(accessor, tag, id).await?;
      let detail = accessor.with(|mut access| access.get().detail.take());
      Ok(rendered.map(|rendered| (rendered, detail.unwrap_or_default())))
   };
   let Some(Some((rendered, mut detail))) =
      session.blocking_or_busy(wait, format_args!("render {decoration:?}"), call)?
   else {
      return Ok(None);
   };
   let mut details = std::mem::take(&mut detail.pieces).into_iter();
   let pieces = rendered
      .pieces
      .into_iter()
      .zip(0_u32..)
      .map(|(piece, index)| {
         Piece {
            index,
            detail: details.next().unwrap_or_default(),
            text:  piece.text,
            color: piece.color,
            icons: piece
               .icons
               .into_iter()
               .map(|icon| glyph(icon, &session.shared.permissions))
               .collect(),
         }
      })
      .filter(|piece| {
         !piece.text.is_empty()
            || !piece.icons.is_empty()
            || !piece.detail.images.is_empty()
            || (decoration == Decoration::MessageText && piece.color.is_some())
      })
      .collect::<Vec<_>>();
   // Answering at all is what hides a toolbar's buttons and grays or
   // blurs pictures.
   let draws = !pieces.is_empty()
      || detail.draws()
      || rendered.tint.is_some()
      || matches!(
         decoration,
         Decoration::MessageToolbar | Decoration::MessageMedia
      );
   Ok(draws.then_some(Rendered {
      priority,
      pieces,
      tint: rendered.tint,
      press: pressable.then_some(decorator),
      tag: filled,
      crown,
      detail,
      decorator,
   }))
}

/// Sends `press` to the tag of pressable `decorator`, with the item `id` it
/// drew on as the place's channel. Call it off Discord's UI thread.
pub fn press(decorator: u64, id: u64) {
   let Some((session, tag)) = lock(&REGISTRATIONS)
      .iter()
      .find(|registration| registration.decorator.id == decorator && registration.pressable)
      .and_then(|registration| Some((registration.session.upgrade()?, registration.tag)))
   else {
      return;
   };
   let mut place = crate::wasm::imports::place_here();
   place.channel = Some(id);
   session.run(Box::new(move |accessor, exports| {
      Box::pin(async move {
         match exports.ui.as_ref() {
            Some(handler) => handler.call_on_event(accessor, tag, UiEvent::Press, place).await,
            None => Ok(()),
         }
      })
   }));
}

/// `icon` for the platform, without a `uri` the plugin has no grant for.
fn glyph(icon: ui::Glyph, permissions: &Permissions) -> Glyph {
   let (frames, frame_ms) = match icon.art {
      ui::GlyphArt::Svg(svg) => (vec![svg], 100),
      ui::GlyphArt::Frames(frames) => (frames.svgs, frames.frame_ms),
   };
   Glyph {
      frames,
      frame_ms,
      color: icon.color,
      uri: icon.uri.filter(|uri| permissions.image(uri)),
   }
}

#[cfg(test)]
mod tests {
   use std::collections::BTreeSet;

   use super::*;
   use crate::permissions::Permission;

   #[test]
   fn an_icon_loads_only_what_its_plugin_has_a_grant_for() {
      let uri = |uri: &str, permissions: &Permissions| {
         let icon = ui::Glyph {
            art:   ui::GlyphArt::Svg("<svg/>".to_owned()),
            color: None,
            uri:   Some(uri.to_owned()),
         };
         let drawn = glyph(icon, permissions);
         assert_eq!(drawn.frames, ["<svg/>"], "the shape stays");
         drawn.uri
      };
      let none = Permissions::Declared(BTreeSet::new());
      let http = Permissions::Declared(BTreeSet::from([Permission::Http]));
      let foreign = "https://example.org/icon.png";

      assert_eq!(uri(foreign, &none), None);
      assert_eq!(uri(foreign, &http).as_deref(), Some(foreign));
      let relative = "//example.org/icon.png";
      assert_eq!(uri(relative, &none), None);
      assert_eq!(uri(relative, &http).as_deref(), Some(relative));
      for own in [
         "//cdn.discordapp.com/emojis/1.webp",
         "res://ic_mana_check",
         "data:image/png;base64,AAAA",
         "https://cdn.discordapp.com/emojis/1.webp",
      ] {
         assert_eq!(uri(own, &none).as_deref(), Some(own));
      }
   }

   #[test]
   fn a_busy_decorator_is_asked_again() {
      let mut asks = Vec::new();
      let drawn = settle(vec![1, 2, 3], |decorator| {
         asks.push(decorator);
         let asked = asks.iter().filter(|asked| **asked == decorator).count();
         match decorator {
            // Busy for its first two asks.
            1 if asked < 3 => Err(Busy),
            // Draws nothing.
            2 => Ok(None),
            _ => Ok(Some(decorator)),
         }
      });
      assert_eq!(drawn, [1, 3], "the busy one draws in its place once its plugin is free");
      assert_eq!(asks, [1, 2, 3, 1, 1], "only the busy one is asked again");
   }

   #[test]
   fn drawings_keep_the_order_of_their_decorators() {
      // How many asks each decorator is busy for.
      for busy in [[0, 0, 0], [2, 1, 0], [1, 0, 2], [0, 3, 1]] {
         let mut left = busy;
         let drawn = settle(vec![0, 1, 2], |decorator| {
            let left = &mut left[usize::try_from(decorator).expect("an index")];
            if *left > 0 {
               *left -= 1;
               return Err(Busy);
            }
            Ok(Some(decorator))
         });
         assert_eq!(drawn, [0, 1, 2], "busy for {busy:?}");
      }
   }

   #[test]
   fn a_decorator_that_stays_busy_is_given_up() {
      let mut asks = 0;
      let drawn = settle(vec![1, 2], |decorator| {
         if decorator == 1 {
            asks += 1;
            return Err(Busy);
         }
         Ok(Some(decorator))
      });
      assert_eq!(drawn, [2]);
      assert_eq!(asks, BUSY_TRIES);
   }
}
