//! Plugin decorations keyed by user id for Desktop Phoenix: the member list
//! and DM list (`phoenix.ui.addMemberDecoration`) and message headers
//! (`phoenix.ui.addMessageHeaderDecoration`, drawn by [`crate::headers`]).
//!
//! In the member list's row renderer, the function formatting `member-{}-{}`
//! found by [`rows::member_row`], the calls adding the member's name to its
//! row are pointed at a detour that adds plugin decorations right after it.

use std::{
   ffi::c_void,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   Decoration,
   Rendered,
};
use phoenix_sigs::locate::{
   Frame,
   rows::{
      self,
      DmRow,
      MemberName,
      MemberRow,
      Recipient,
   },
};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use phoenix_hook::arm64 as member_hook;
#[cfg(x86_desktop)]
use phoenix_hook::x86 as member_hook;
#[cfg(any(x86_desktop, target_os = "macos"))]
use crate::redraw::{self, Target};
use crate::{
   accessories::{
      RenderedAccessory,
      Side,
      render_now,
   },
   cache::{
      BoundedCache,
      batch,
   },
   gpui,
};

/// `Div::child` by value, as the name row adds the name: `(sret, div, &name)`.
type NameChildFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;

/// Decorators share one entry per user, so one of them asking for a redraw
/// must not blank what the others drew: until the new items are in, the row
/// keeps the ones it showed.
#[derive(Debug, PartialEq, Eq)]
enum CacheEntry {
   /// Outdated. The next draw asks again.
   Stale(Vec<RenderedAccessory>),
   /// With the worker. Holds what the row showed before.
   Pending(Vec<RenderedAccessory>),
   /// What JS plugins drew, waiting for the worker to ask wasm decorators.
   Partial {
      js:    Vec<RenderedAccessory>,
      shown: Vec<RenderedAccessory>,
   },
   Ready(Vec<RenderedAccessory>),
}

impl CacheEntry {
   fn shown(&self) -> &[RenderedAccessory] {
      match self {
         Self::Stale(items) | Self::Pending(items) | Self::Ready(items) => items,
         Self::Partial { shown, .. } => shown,
      }
   }

   fn into_shown(self) -> Vec<RenderedAccessory> {
      match self {
         Self::Stale(items) | Self::Pending(items) | Self::Ready(items) => items,
         Self::Partial { shown, .. } => shown,
      }
   }

   /// Marks the entry outdated, keeping what it shows.
   fn expire(&mut self) {
      let old = std::mem::replace(self, Self::Stale(Vec::new()));
      *self = Self::Stale(old.into_shown());
   }

   /// The entry for new JS items `js` over `old`, with wasm decorators still
   /// to ask when `wasm_after`.
   fn with_js(js: Vec<RenderedAccessory>, old: Option<&Self>, wasm_after: bool) -> Self {
      if !wasm_after {
         return Self::Ready(js);
      }
      let shown = match old.map(Self::shown) {
         Some(shown) if !shown.is_empty() => shown.to_vec(),
         _ => js.clone(),
      };
      Self::Partial { js, shown }
   }
}

/// Settles the entry of `id` the worker started from at `revision` with the
/// wasm `items` it drew, or leaves it for the next draw to ask again when a
/// plugin stayed busy (`None`). Tells whether what the row shows changed.
fn settle(
   map: &mut BoundedCache<CacheEntry>,
   id: u64,
   revision: u64,
   items: Option<Vec<RenderedAccessory>>,
) -> bool {
   let Some(entry) = map.get(id) else {
      return false;
   };
   let settled = match (entry, items) {
      (entry, None) => CacheEntry::Stale(entry.shown().to_vec()),
      (entry, Some(items)) => {
         let mut items = match entry {
            CacheEntry::Partial { js, .. } => js.iter().cloned().chain(items).collect(),
            _ => items,
         };
         items.sort_by_key(|item| item.priority);
         keep_tips(&mut items, entry.shown());
         CacheEntry::Ready(items)
      },
   };
   let old = map.replace_at(id, revision, settled);
   old.is_some_and(|old| map.get(id).is_some_and(|new| old.shown() != new.shown()))
}

fn keep_tips(items: &mut [RenderedAccessory], old: &[RenderedAccessory]) {
   if items.len() == old.len() {
      for (item, old) in items.iter_mut().zip(old) {
         item.keep_tips(old);
      }
   }
}

const MAX_CACHE_ENTRIES: usize = 8192;
/// Snowflakes from 2015 on are far above this, so anything below is not an id.
pub const MIN_SNOWFLAKE: u64 = 1 << 40;

/// Where decorations keyed by user id go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
   /// After names in the member list.
   Members,
   /// After authors' names in message headers.
   Headers,
   /// Before channel names in the channel list, keyed by channel id.
   Channels,
   /// Over the member list, keyed by the open channel's id.
   MemberList,
   /// After names under a voice channel.
   VoiceUsers,
   /// In the card over someone in voice.
   VoiceCard,
   /// Beside an incoming call's buttons, keyed by channel id.
   IncomingCall,
}

impl Place {
   pub fn redraw(self) {
      match self {
         Self::Members => {
            #[cfg(x86_desktop)]
            if redraw::rebuild_members() {
               let _ = redraw::invalidate(&[Target::Dms, Target::Profiles]);
               return;
            }
            #[cfg(any(x86_desktop, target_os = "macos"))]
            if redraw::has_target(Target::Members) {
               redraw::invalidate_or_fallback(&[Target::Members, Target::Dms, Target::Profiles]);
            } else {
               let _ = redraw::invalidate(&[Target::Dms, Target::Profiles]);
               // Rows built from nodes are kept until Discord changes them.
               crate::accessories::rebuild_rows();
            }
            #[cfg(not(any(x86_desktop, target_os = "macos")))]
            crate::accessories::invalidate_discord_windows();
         },
         Self::Headers => crate::accessories::redraw(),
         Self::Channels | Self::VoiceUsers => crate::channels::redraw_soon(),
         Self::VoiceCard | Self::IncomingCall => {
            crate::accessories::invalidate_discord_windows();
         },
         Self::MemberList => crate::member_list::redraw(),
      }
   }

   /// The wasm decorations drawn here, and where in the row each goes.
   const fn wasm(self) -> &'static [(Decoration, Side)] {
      match self {
         Self::Members => &[(Decoration::MemberName, Side::Start)],
         Self::Headers => &[(Decoration::AuthorName, Side::Start)],
         Self::Channels => {
            &[(Decoration::ChannelStart, Side::Start), (Decoration::ChannelEnd, Side::End)]
         },
         Self::MemberList => &[(Decoration::MemberListTop, Side::Start)],
         Self::VoiceUsers => &[(Decoration::VoiceUser, Side::Start)],
         Self::VoiceCard => &[(Decoration::VoiceCard, Side::Start)],
         Self::IncomingCall => &[(Decoration::IncomingCall, Side::Start)],
      }
   }

   /// What `rendered` draws here: one item, or one for each piece where they
   /// keep apart, which is over the member list, on a call and beside pictures.
   fn items(self, rendered: &Rendered, side: Side) -> Vec<RenderedAccessory> {
      let pictures = rendered.pieces.iter().any(|piece| !piece.detail.images.is_empty());
      if !matches!(self, Self::MemberList | Self::IncomingCall) && !pictures {
         return vec![RenderedAccessory::from_wasm(rendered, side)];
      }
      rendered
         .pieces
         .iter()
         .map(|piece| {
            let one = Rendered {
               pieces: vec![piece.clone()],
               ..rendered.clone()
            };
            RenderedAccessory::from_wasm(&one, side)
         })
         .collect()
   }

   /// The place wasm decorations at `decoration` draw in.
   pub const fn of(decoration: Decoration) -> Option<Self> {
      match decoration {
         Decoration::MemberName => Some(Self::Members),
         Decoration::AuthorName => Some(Self::Headers),
         Decoration::ChannelStart | Decoration::ChannelEnd => Some(Self::Channels),
         Decoration::MemberListTop => Some(Self::MemberList),
         Decoration::VoiceUser => Some(Self::VoiceUsers),
         Decoration::VoiceCard => Some(Self::VoiceCard),
         Decoration::IncomingCall => Some(Self::IncomingCall),
         Decoration::MessageContent
         | Decoration::MessageContentMarkup
         | Decoration::MessageHeader
         | Decoration::MessageMark
         | Decoration::TimeoutTooltip
         | Decoration::MessageText
         | Decoration::ServerTooltip
         | Decoration::MessageEdits
         | Decoration::MessageRow
         | Decoration::MessageToolbar
         | Decoration::MessageMedia
         | Decoration::ProfileSection
         | Decoration::ComposerCount
         | Decoration::MessageReactions => None,
      }
   }

   pub const fn decorations(self) -> &'static Decorations {
      match self {
         Self::Members => &MEMBERS,
         Self::Headers => &HEADERS,
         Self::Channels => &CHANNELS,
         Self::MemberList => &MEMBER_LIST,
         Self::VoiceUsers => &VOICE_USERS,
         Self::VoiceCard => &VOICE_CARD,
         Self::IncomingCall => &INCOMING_CALL,
      }
   }
}

/// What a [`Place`]'s decorations drew per user, filled on a worker thread so
/// Discord's render never waits on plugins.
pub struct Decorations {
   place:  Place,
   active: AtomicUsize,
   cache:  LazyLock<RwLock<BoundedCache<CacheEntry>>>,
   worker: OnceLock<mpsc::Sender<u64>>,
   /// Whether renders took too long to run inline.
   slow:   AtomicBool,
   /// The server open when every item was last asked for again.
   guild:  Mutex<Option<String>>,
}

pub static MEMBERS: Decorations = Decorations::new(Place::Members);
pub static HEADERS: Decorations = Decorations::new(Place::Headers);
pub static CHANNELS: Decorations = Decorations::new(Place::Channels);
pub static MEMBER_LIST: Decorations = Decorations::new(Place::MemberList);
pub static VOICE_USERS: Decorations = Decorations::new(Place::VoiceUsers);
pub static VOICE_CARD: Decorations = Decorations::new(Place::VoiceCard);
pub static INCOMING_CALL: Decorations = Decorations::new(Place::IncomingCall);

impl Decorations {
   const fn new(place: Place) -> Self {
      Self {
         place,
         active: AtomicUsize::new(0),
         cache: LazyLock::new(|| RwLock::new(BoundedCache::new(MAX_CACHE_ENTRIES))),
         worker: OnceLock::new(),
         slow: AtomicBool::new(false),
         guild: Mutex::new(None),
      }
   }

   pub fn active(&self) -> bool {
      self.active.load(Ordering::Relaxed) > 0 || self.wasm_active()
   }

   fn wasm_active(&self) -> bool {
      self
         .place
         .wasm()
         .iter()
         .any(|&(decoration, _)| phoenix_runtime::wasm_decorates(decoration))
   }

   /// Asks decorators again for `id`, or for every item. Rows keep what they
   /// show until the answer is in, unless another server was opened: what was
   /// drawn for someone in the last one may not hold there.
   pub fn redecorate(&'static self, id: Option<u64>) {
      if self.active() {
         self.ensure_worker();
      }
      let moved = id.is_none() && self.moved();
      let asked = self.cache.write().is_ok_and(|mut map| {
         match id {
            Some(id) => {
               // A row on screen has asked for its decorations, so without an
               // entry there is none to draw again.
               let Some(shown) = map.get(id).map(|entry| entry.shown().to_vec()) else {
                  return false;
               };
               map.insert(id, CacheEntry::Stale(shown));
            },
            None if moved => map.clear(),
            None => map.update_all(CacheEntry::expire),
         }
         true
      });
      if asked {
         self.place.redraw();
      }
      if id.is_none() {
         // Rows Discord keeps as cached views only build again on a forced
         // redraw, so a decorator's setting change or restart would leave
         // what it drew before on every row that didn't change itself.
         crate::accessories::invalidate_discord_windows();
      }
   }

   /// Whether another server is open than at the last call.
   fn moved(&self) -> bool {
      let guild = phoenix_runtime::platform().and_then(|platform| platform.here().guild);
      let mut last = self.guild.lock().unwrap_or_else(PoisonError::into_inner);
      let moved = *last != guild;
      *last = guild;
      moved
   }

   pub fn set_active_count(&'static self, count: usize) {
      self.active.store(count, Ordering::Release);
      if count > 0 {
         self.ensure_worker();
      }
   }

   pub fn clear_cache(&self) {
      self.slow.store(false, Ordering::Relaxed);
      if let Ok(mut map) = self.cache.write() {
         map.clear();
      }
   }

   /// Stores what the decorations drew for `user_id` (a channel id for
   /// [`Place::Channels`]) and repaints when it changed.
   pub fn set_rendered(&'static self, user_id: u64, items: Vec<RenderedAccessory>) {
      if self.store_js(user_id, items) {
         self.place.redraw();
      }
   }

   /// Caches what JS plugins drew for `user_id`, as `Partial` for the worker
   /// to add wasm decorations to while any are active. Tells whether what the
   /// row shows changed.
   fn store_js(&'static self, user_id: u64, mut items: Vec<RenderedAccessory>) -> bool {
      items.sort_by_key(|a| a.priority);
      let wasm_after = self.wasm_active();
      let changed = self.cache.write().is_ok_and(|mut map| {
         let old = map.get(user_id);
         let entry = CacheEntry::with_js(items, old, wasm_after);
         let same = old.is_some_and(|old| old.shown() == entry.shown());
         map.insert(user_id, entry);
         !same
      });
      if wasm_after {
         let _ = self.ensure_worker().send(user_id);
      }
      changed
   }

   fn ensure_worker(&'static self) -> &'static mpsc::Sender<u64> {
      self.worker.get_or_init(|| {
         let (tx, rx) = mpsc::channel::<u64>();
         let name = match self.place {
            Place::Members => "sunbird-members",
            Place::Headers => "sunbird-headers",
            Place::Channels => "sunbird-channels",
            Place::MemberList => "cindercord-list-top",
            Place::VoiceUsers => "cindercord-voice-users",
            Place::VoiceCard => "cindercord-voice-card",
            Place::IncomingCall => "cindercord-incoming-call",
         };
         let _ = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
               while let Ok(id) = rx.recv() {
                  const FLUSH_EVERY: usize = 16;
                  let mut drawn_since_flush = 0usize;
                  for uid in batch(id, &rx) {
                     if !self.active() {
                        break;
                     }
                     let Some((revision, partial)) = self.cache.read().ok().and_then(|map| {
                        let partial = match map.get(uid)? {
                           CacheEntry::Pending(_) => false,
                           CacheEntry::Partial { .. } => true,
                           CacheEntry::Stale(_) | CacheEntry::Ready(_) => return None,
                        };
                        Some((map.revision(uid)?, partial))
                     }) else {
                        continue;
                     };
                     let mut items = if partial {
                        Vec::new()
                     } else {
                        phoenix_runtime::engine().map_or_default(|engine| {
                           crate::js::ui::render_decorations(&engine, self.place, uid)
                        })
                     };
                     let mut busy = false;
                     for &(decoration, side) in self.place.wasm() {
                        let Ok(drawn) = phoenix_runtime::wasm_decorate_or_busy(decoration, uid)
                        else {
                           busy = true;
                           break;
                        };
                        items.extend(
                           drawn
                              .iter()
                              .flat_map(|rendered| self.place.items(rendered, side)),
                        );
                     }
                     let items = (!busy).then_some(items);
                     let changed = self
                        .cache
                        .write()
                        .is_ok_and(|mut map| settle(&mut map, uid, revision, items));
                     if changed {
                        drawn_since_flush += 1;
                        if drawn_since_flush >= FLUSH_EVERY {
                           drawn_since_flush = 0;
                           self.place.redraw();
                        }
                     }
                  }
                  if drawn_since_flush > 0 {
                     self.place.redraw();
                  }
               }
            });
         tx
      })
   }

   /// What the decorations last drew for `user_id`.
   fn cached(&self, user_id: u64) -> Option<Vec<RenderedAccessory>> {
      let items = self.cache.read().ok()?.get(user_id)?.shown().to_vec();
      (!items.is_empty()).then_some(items)
   }

   /// Marks an unknown or outdated `user_id` as asked for. Whether it was
   /// either, so the caller has it drawn.
   fn claim(&self, user_id: u64) -> bool {
      let settled = |entry: Option<&CacheEntry>| {
         entry.is_some_and(|entry| !matches!(entry, CacheEntry::Stale(_)))
      };
      if self
         .cache
         .read()
         .is_ok_and(|map| settled(map.get(user_id)))
      {
         return false;
      }
      self.cache.write().is_ok_and(|mut map| {
         let entry = map.get(user_id);
         if settled(entry) {
            return false;
         }
         let shown = entry.map_or_else(Vec::new, |entry| entry.shown().to_vec());
         map.insert(user_id, CacheEntry::Pending(shown));
         true
      })
   }

   /// [`Self::lookup`] that leaves all drawing to the worker, for where Discord
   /// may hold its stores, which plugins read while they draw.
   #[cfg(x86_desktop)]
   pub fn lookup_later(&'static self, user_id: u64) -> Option<Vec<RenderedAccessory>> {
      if self.claim(user_id) {
         let _ = self.ensure_worker().send(user_id);
      }
      self.cached(user_id)
   }

   /// What the decorations drew for `user_id`, queueing them when unknown.
   pub fn lookup(&'static self, user_id: u64) -> Option<Vec<RenderedAccessory>> {
      let some = |items: Vec<RenderedAccessory>| (!items.is_empty()).then_some(items);
      let cached = || self.cached(user_id);
      if !self.claim(user_id) {
         return cached();
      }
      let mut items = if self.active.load(Ordering::Relaxed) > 0 {
         let Some(items) = render_now(&self.slow, |engine| {
            crate::js::ui::render_decorations(engine, self.place, user_id)
         }) else {
            let _ = self.ensure_worker().send(user_id);
            return cached();
         };
         items
      } else {
         Vec::new()
      };
      if self.wasm_active() && !self.slow.load(Ordering::Relaxed) {
         let started = std::time::Instant::now();
         let mut wasm_items = Vec::new();
         let mut complete = true;
         for &(decoration, side) in self.place.wasm() {
            let Some(rendered) = phoenix_runtime::wasm_try_decorate(decoration, user_id) else {
               complete = false;
               break;
            };
            wasm_items.extend(
               rendered
                  .iter()
                  .flat_map(|rendered| self.place.items(rendered, side)),
            );
         }
         if started.elapsed() > crate::accessories::INLINE_BUDGET
            && !self.slow.swap(true, Ordering::Relaxed)
         {
            log::warn!(
               "desktop decorations: inline wasm render took {:?}, moving to worker",
               started.elapsed()
            );
         }
         if complete {
            items.extend(wasm_items);
            items.sort_by_key(|a| a.priority);
            if let Ok(mut map) = self.cache.write() {
               if let Some(old) = map.get(user_id) {
                  keep_tips(&mut items, old.shown());
               }
               map.insert(user_id, CacheEntry::Ready(items.clone()));
            }
            return some(items);
         }
      }
      self.store_js(user_id, items);
      cached()
   }
}

static ORIG_NAME_CHILD: OnceLock<NameChildFn> = OnceLock::new();
/// Where the name detour finds the closure's environment: `[frame+slot]`, or
/// the frame itself with [`ENV_IS_FRAME`].
static CLOSURE_SLOT: AtomicUsize = AtomicUsize::new(ENV_IS_FRAME);
const ENV_IS_FRAME: usize = usize::MAX;
static ENV_USER_ID: AtomicUsize = AtomicUsize::new(0);

/// Locates the store node rows are drawn from, so decorations can redraw them.
#[cfg(x86_desktop)]
fn install_store(ix: &crate::located::LazyIndex<'_>, row: &MemberRow) {
   if !matches!(row.name, MemberName::Builder { .. }) {
      return;
   }
   match crate::located::get("rows::roles_store", || rows::roles_store(ix)) {
      Ok(vtable) => redraw::set_member_store(vtable),
      Err(err) => log::warn!("desktop members: {err}, the list redraws with its window"),
   }
}

/// Locates the member row and hooks the calls adding its name, from
/// `DllMain`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let member = crate::located::get("rows::member_row", || rows::member_row(ix));
   // Node rows draw through the header hooks' node primitives, not GPUI's.
   #[cfg(arm64_desktop)]
   if let Ok(MemberRow {
      func,
      name: MemberName::Builder {
         stack_args, adds, ..
      },
      ..
   }) = &member
   {
      arm64::install_builder(image, *func, *stack_args, adds);
   }
   // Before the builder's calls are redirected, since the crown is located by
   // them.
   #[cfg(x86_desktop)]
   if let Ok(row) = &member {
      install_owner_crown(image, ix, row);
      install_store(ix, row);
   }
   #[cfg(x86_desktop)]
   if let Ok(MemberRow {
      func,
      name: MemberName::Builder {
         copies,
         sites,
         stack_args,
         adds,
      },
      ..
   }) = &member
   {
      let builders = std::iter::once(func).chain(copies).copied().collect::<Vec<_>>();
      if install_builder(image, &builders, sites, *stack_args, adds) {
         match crate::located::MEMBER_ARGS.get(ix) {
            Ok(args) => {
               crate::names::MEMBER_NAME.store(args.name, Ordering::Release);
               crate::names::MEMBER_COLOR.store(args.color, Ordering::Release);
            },
            Err(err) => log::warn!("desktop members: {err}, names stay as they are"),
         }
         plain_names::install(ix, &builders);
      }
   }
   if !gpui::supports_accessories() {
      log::warn!("desktop members: GPUI text/push primitives unavailable, skipping");
      return;
   }
   // Without it, decorations show their text instead of icons.
   gpui::locate_svg(ix);
   let dm = crate::located::DM_ROW.get(ix);
   #[cfg(any(x86_desktop, target_os = "macos"))]
   if redraw::available()
      && let Ok(row) = &member
      && let Some(window) = row.window
   {
      install_member_capture(image, row.func, window);
   }
   #[cfg(x86_desktop)]
   if let Ok(MemberRow {
      func,
      name: MemberName::Calls { .. },
      ..
   }) = &member
   {
      match crate::located::get("rows::node_row", || rows::node_row(ix, *func)) {
         Ok(row) => install_node_row(image, row),
         Err(err) => log::warn!("desktop members: {err}, skipping plain rows"),
      }
   }
   match member {
      Ok(MemberRow {
         name:
            MemberName::Calls {
               sites,
               frame,
               closure_slot,
               env,
            },
         ..
      }) => install_name(image, &sites, frame, closure_slot, env),
      #[cfg(arm64_desktop)]
      Ok(MemberRow {
         name: MemberName::Closure { closure, env },
         ..
      }) => arm64::install_member(image, closure, env),
      Ok(MemberRow {
         name: MemberName::Builder { .. },
         ..
      }) => {},
      #[cfg(not(arm64_desktop))]
      Ok(_) => log::warn!("desktop members: the member row hooks no name calls, skipping"),
      Err(err) => log::warn!("desktop members: {err}, skipping"),
   }
   install_dm_row(image, dm);
}

fn install_dm_row(image: &Image<'static>, dm: Result<DmRow, String>) {
   match dm {
      Ok(DmRow {
         site,
         some,
         user,
         recipient: Recipient::Frame(frame),
         window,
         ..
      }) => install_dm(image, site, frame, some, user, window),
      #[cfg(arm64_desktop)]
      Ok(
         row @ DmRow {
            recipient: Recipient::Props { child },
            ..
         },
      ) => arm64::install_dm(image, &row, child),
      #[cfg(not(arm64_desktop))]
      Ok(_) => log::warn!("desktop members: the DM row hooks no name call, skipping the DM list"),
      Err(err) => log::warn!("desktop members: {err}, skipping the DM list"),
   }
}

#[cfg(any(x86_desktop, target_os = "macos"))]
fn install_member_capture(image: &Image<'static>, func: usize, window: usize) {
   static HOOK: OnceLock<phoenix_hook::Observed> = OnceLock::new();
   // SAFETY: the locator identifies the outer member renderer's entry and the
   // Window it uses. The observer stub preserves the whole native call.
   match unsafe { member_hook::observe(image, func, capture_member, window) } {
      Ok(hook) => {
         let _ = HOOK.set(hook);
      },
      Err(err) => log::warn!("desktop members: member view capture failed: {err}"),
   }
}

#[cfg(any(x86_desktop, target_os = "macos"))]
extern "C" fn capture_member(slot: usize, regs: &member_hook::Regs) {
   // SAFETY: the locator verified this incoming argument slot.
   #[cfg(x86_desktop)]
   let window = unsafe { entry_arg(regs, slot) };
   #[cfg(target_arch = "aarch64")]
   let Some(window) = regs.x.get(slot).copied() else { return };
   let Ok(window) = usize::try_from(window) else { return };
   // SAFETY: the locator traced this incoming Window to current_view in the
   // member render, whose live arguments the stub passes through.
   unsafe {
      redraw::capture(Target::Members, std::ptr::with_exposed_provenance_mut(window));
   }
}

/// Integer argument `slot` of the call an observer sees.
///
/// # Safety
///
/// `regs` are the observer's own, and the observed function takes `slot`.
#[cfg(x86_desktop)]
pub unsafe fn entry_arg(regs: &member_hook::Regs, slot: usize) -> u64 {
   #[cfg(windows)]
   let (args, first_stack) = (regs.args(), 0x28);
   #[cfg(not(windows))]
   let (args, first_stack) = (
      [regs.rdi, regs.rsi, regs.rdx, regs.rcx, regs.r8, regs.r9],
      8,
   );
   args.get(slot).copied().unwrap_or_else(|| {
      let offset = first_stack + (slot - args.len()) * size_of::<u64>();
      let entry = std::ptr::from_ref(regs)
         .cast::<u8>()
         .wrapping_add(std::mem::offset_of!(member_hook::Regs, ret));
      // SAFETY: the observer saves its registers immediately below the
      // original stack, which holds the caller's argument.
      unsafe { entry.wrapping_add(offset).cast::<u64>().read_unaligned() }
   })
}

/// Integer argument `slot` of the call an observer sees, out of the eight in
/// registers.
///
/// # Safety
///
/// `regs` are the observer's own, and the observed function takes `slot`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub unsafe fn entry_arg(regs: &member_hook::Regs, slot: usize) -> u64 {
   regs.x.get(slot).copied().unwrap_or(0)
}

/// The callee of the call at `site`, before it is hooked: `call rel32`, or
/// through a pointer slot in ELF builds.
pub fn callee_at(image: &Image<'_>, site: usize) -> Option<usize> {
   let code = image.read(site, 6).or_else(|| image.read(site, 5))?;
   phoenix_hook::x86::call_target(image, code, site).map(|(_, callee)| callee)
}

static ORIG_DM_CHILD: OnceLock<NameChildFn> = OnceLock::new();
static DM_SOME: AtomicUsize = AtomicUsize::new(0);
static DM_USER: AtomicUsize = AtomicUsize::new(0);
#[cfg(x86_desktop)]
static DM_WINDOW: OnceLock<usize> = OnceLock::new();

/// Points the call adding the recipient's name to a DM row at
/// [`dm_child_detour`], so member decorations follow the name there too, as
/// Vencord's member list setting covers the DM list.
fn install_dm(
   image: &Image<'static>,
   site: usize,
   frame: Frame,
   some: usize,
   user: usize,
   window: Option<usize>,
) {
   let Some(target) = callee_at(image, site) else {
      return;
   };
   DM_SOME.store(some, Ordering::Release);
   DM_USER.store(user, Ordering::Release);
   #[cfg(x86_desktop)]
   if let Some(window) = window {
      let _ = DM_WINDOW.set(window);
   }
   #[cfg(not(x86_desktop))]
   let _ = window;
   // SAFETY: `target` is the call's own `Div::child`, stored before the call
   // can reach the detour.
   let _ = ORIG_DM_CHILD.set(unsafe { std::mem::transmute::<usize, NameChildFn>(target) });
   let island = frame.island(phoenix_hook::x86::Abi::of(image).arg(3));
   // SAFETY: as in `install_name`.
   match unsafe { image.hook_call(site, &island, dm_child_detour as *const () as usize) } {
      Ok(_) => log::info!("desktop members: hooked the DM name @ {site:#x}"),
      Err(err) => log::warn!("desktop members: DM name hook failed: {err}"),
   }
}

unsafe extern "C" fn dm_child_detour(
   out: *mut c_void,
   div: *mut c_void,
   child: *mut c_void,
   frame: *const u8,
) -> *mut c_void {
   let Some(orig) = ORIG_DM_CHILD.get().copied() else {
      return out;
   };
   // SAFETY: forwards `Div::child`'s own arguments.
   let row = unsafe { orig(out, div, child) };
   #[cfg(x86_desktop)]
   if let Some(&slot) = DM_WINDOW.get()
      && !frame.is_null()
   {
      // SAFETY: the island supplies the live row frame, and the locator
      // verifies the Window spill still holds the incoming argument here.
      unsafe {
         let window = frame.add(slot).cast::<*mut c_void>().read_unaligned();
         redraw::capture(Target::Dms, window);
      }
   }
   if !MEMBERS.active() || row.is_null() || frame.is_null() {
      return row;
   }
   // SAFETY: `frame` is what the DM row's decoded slots are addressed from,
   // and they hold the recipient's `Option<UserId>`, unset for group DMs.
   let user_id = unsafe {
      let slot = |at: &AtomicUsize| {
         frame
            .add(at.load(Ordering::Relaxed))
            .cast::<u64>()
            .read_unaligned()
      };
      if slot(&DM_SOME) == 0 {
         return row;
      }
      slot(&DM_USER)
   };
   decorate(row, user_id, DM_LEAD);
   row
}

/// The box member rows built from nodes give each icon, in px: the size
/// `PlatformIndicators` list icons have in Electron. A 24 px box drew a
/// full-height glyph 18 px tall next to a 12 px name on 100825.
const ICON_SIZE: f32 = 17.0;

/// The member row spaces its children 4 px apart and the DM row's name box
/// does not, so DM decorations add that space themselves.
const DM_LEAD: f32 = 4.0;

/// Points the calls adding the member's name to its row at
/// [`name_child_detour`], so decorations follow the name inside that row. The
/// islands hand the detour the row function's frame or the closure's
/// environment, which leads to the user id.
fn install_name(
   image: &Image<'static>,
   sites: &[usize],
   frame: Frame,
   closure_slot: Option<usize>,
   env: usize,
) {
   CLOSURE_SLOT.store(closure_slot.unwrap_or(ENV_IS_FRAME), Ordering::Release);
   ENV_USER_ID.store(env, Ordering::Release);
   let island = frame.island(phoenix_hook::x86::Abi::of(image).arg(3));
   for &site in sites {
      let Some(target) = callee_at(image, site) else {
         continue;
      };
      // SAFETY: `target` is the call's own `Div::child`, stored before a call
      // can reach the detour. ELF builds call identical copies of it, which
      // `member_row` checks.
      let _ = ORIG_NAME_CHILD.set(unsafe { std::mem::transmute::<usize, NameChildFn>(target) });
      // SAFETY: runs from `prepare` before Discord threads execute; the island
      // only sets the fourth argument register, which the three-argument
      // `Div::child` does not read.
      match unsafe { image.hook_call(site, &island, name_child_detour as *const () as usize) } {
         Ok(_) => log::info!("desktop members: hooked the member name @ {site:#x}"),
         Err(err) => log::warn!("desktop members: member name hook failed: {err}"),
      }
   }
}

/// The member name builder, `(user id, ..) -> node`, with as many stack
/// arguments as both ABIs leave room for after their registers.
#[cfg(x86_desktop)]
type BuilderFn =
   unsafe extern "C" fn(u64, usize, usize, usize, usize, usize, usize, usize) -> *mut c_void;

/// The builder and the copies newer builds compile of it.
#[cfg(x86_desktop)]
const BUILDERS: usize = 3;
#[cfg(x86_desktop)]
static ORIG_BUILDERS: [OnceLock<BuilderFn>; BUILDERS] = [const { OnceLock::new() }; BUILDERS];
/// `(row, &parts) -> row`, adding the built name to the row.
#[cfg(x86_desktop)]
type AddNameFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
/// One detour per call adding a built name, as each may call its own copy.
#[cfg(x86_desktop)]
const ADDS: usize = 4;
#[cfg(x86_desktop)]
static ORIG_ADDS: [OnceLock<AddNameFn>; ADDS] = [const { OnceLock::new() }; ADDS];

#[cfg(x86_desktop)]
std::thread_local! {
   /// The user id the member name builder last took on this thread, until
   /// the row adds that name.
   static BUILT_FOR: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Points every call to the member name builder at [`builder_detour`], which
/// notes the user id, and the calls adding its node to the row at
/// [`add_name_detour`], which appends decorations after it. Whether all the
/// builder's calls were.
#[cfg(x86_desktop)]
fn install_builder(
   image: &Image<'static>,
   builders: &[usize],
   sites: &[usize],
   stack_args: usize,
   adds: &[usize],
) -> bool {
   let registers = phoenix_hook::x86::Abi::of(image).arg_regs().len();
   if registers + stack_args > 8 {
      log::warn!(
         "desktop members: the member name builder reads {stack_args} stack arguments, skipping"
      );
      return false;
   }
   if adds.len() > ADDS {
      log::warn!("desktop members: {} member name adds, skipping", adds.len());
      return false;
   }
   if builders.len() > BUILDERS {
      log::warn!("desktop members: {} member name builders, skipping", builders.len());
      return false;
   }
   for (&builder, orig) in builders.iter().zip(&ORIG_BUILDERS) {
      // SAFETY: `builder` returns a node handle and reads at most the eight
      // arguments `BuilderFn` forwards, checked above.
      let _ = orig.set(unsafe { std::mem::transmute::<usize, BuilderFn>(builder) });
   }
   let detours: [usize; BUILDERS] = [
      builder_detour::<0> as *const () as usize,
      builder_detour::<1> as *const () as usize,
      builder_detour::<2> as *const () as usize,
   ];
   let mut hooked = 0;
   for &site in sites {
      let called = callee_at(image, site);
      let Some((&builder, detour)) = builders
         .iter()
         .zip(detours)
         .find(|(builder, _)| Some(**builder) == called)
      else {
         log::warn!("desktop members: {site:#x} calls {called:x?}, not a name builder");
         continue;
      };
      // SAFETY: runs from `prepare` before Discord threads execute, with no
      // island code; the detour takes and forwards the builder's arguments.
      match unsafe { image.hook_call(site, &[], detour) } {
         Ok(target) if target == builder => {
            hooked += 1;
            log::info!("desktop members: hooked the member name builder @ {site:#x}");
         },
         Ok(target) => log::warn!("desktop members: {site:#x} called {target:#x}"),
         Err(err) => log::warn!("desktop members: member name builder hook failed: {err}"),
      }
   }
   let detours: [usize; ADDS] = [
      add_name_detour::<0> as *const () as usize,
      add_name_detour::<1> as *const () as usize,
      add_name_detour::<2> as *const () as usize,
      add_name_detour::<3> as *const () as usize,
   ];
   for ((&site, detour), orig) in adds.iter().zip(detours).zip(&ORIG_ADDS) {
      let Some(target) = callee_at(image, site) else {
         continue;
      };
      // SAFETY: `target` is the call's own two-argument add, stored before
      // the call can reach the detour.
      let _ = orig.set(unsafe { std::mem::transmute::<usize, AddNameFn>(target) });
      // SAFETY: runs from `prepare` before Discord threads execute, with no
      // island code; the detour forwards both arguments.
      match unsafe { image.hook_call(site, &[], detour) } {
         Ok(_) => log::info!("desktop members: hooked the member name add @ {site:#x}"),
         Err(err) => log::warn!("desktop members: member name add hook failed: {err}"),
      }
   }
   hooked > 0 && hooked == sites.len()
}

/// The located rows, set once every one of them is observed.
#[cfg(x86_desktop)]
static OWNER_CROWN: OnceLock<Vec<rows::CrownRow>> = OnceLock::new();

/// Observes every member row's entry with [`row_entered`], which has Discord
/// draw its own crown for a member a plugin crowned.
#[cfg(x86_desktop)]
fn install_owner_crown(
   image: &Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
   row: &MemberRow,
) {
   static HOOKS: Mutex<Vec<phoenix_hook::Observed>> = Mutex::new(Vec::new());
   if !matches!(row.name, MemberName::Builder { .. }) {
      return;
   }
   let crown = match crate::located::get("rows::owner_crown", || rows::owner_crown(ix, row)) {
      Ok(crown) => crown,
      Err(err) => {
         log::warn!("desktop members: {err}, plugins draw the owner's crown");
         return;
      },
   };
   let mut hooks = HOOKS.lock().unwrap_or_else(PoisonError::into_inner);
   for (at, row) in crown.rows.iter().enumerate() {
      // SAFETY: the locator identified each member row function's entry. The
      // observer stub preserves the whole native call.
      match unsafe { member_hook::observe(image, row.func, row_entered, at) } {
         Ok(hook) => hooks.push(hook),
         Err(err) => {
            log::warn!("desktop members: member row hook failed: {err}");
            return;
         },
      }
   }
   let _ = OWNER_CROWN.set(crown.rows);
}

/// Sets the owner flag in a row's props for a member a plugin crowned.
#[cfg(x86_desktop)]
extern "C" fn row_entered(at: usize, regs: &member_hook::Regs) {
   let args = regs.args();
   let (Some(&rows::CrownRow { flag, user, .. }), Ok(props)) = (
      OWNER_CROWN.get().and_then(|rows| rows.get(at)),
      usize::try_from(args[1]),
   ) else {
      return;
   };
   if props == 0 || !MEMBERS.active() {
      return;
   }
   let props = std::ptr::with_exposed_provenance_mut::<u8>(props);
   // SAFETY: the locator found every row reading its member's id here in the
   // props its second argument points at.
   let user_id = unsafe { props.add(user).cast::<u64>().read_unaligned() };
   if user_id < MIN_SNOWFLAKE {
      return;
   }
   if let Ok(Some(drawn)) = std::panic::catch_unwind(|| MEMBERS.lookup(user_id))
      && drawn.iter().any(|item| item.crown)
   {
      // SAFETY: as above, for the owner flag. The caller built the props for
      // this call, and the row reads the flag only after this returns.
      unsafe { props.add(flag).write(1) };
   }
}

/// `(row, name) -> row`, adding a plain member row's name node.
#[cfg(x86_desktop)]
static ORIG_NODE_ADD: OnceLock<AddNameFn> = OnceLock::new();
/// Where [`node_add_detour`] reads the user id, `[frame+id]`.
#[cfg(x86_desktop)]
static NODE_USER_ID: AtomicUsize = AtomicUsize::new(0);

/// Points the call adding a plain member row's name at [`node_add_detour`].
#[cfg(x86_desktop)]
fn install_node_row(image: &Image<'static>, row: rows::NodeRow) {
   let Some(target) = callee_at(image, row.add) else {
      return;
   };
   NODE_USER_ID.store(row.id, Ordering::Release);
   // SAFETY: `target` is the call's own two-argument add, stored before the
   // call can reach the detour.
   let _ = ORIG_NODE_ADD.set(unsafe { std::mem::transmute::<usize, AddNameFn>(target) });
   let island = row.frame.island(phoenix_hook::x86::Abi::of(image).arg(2));
   // SAFETY: runs from `prepare` before Discord threads execute; the island
   // only sets the third argument register, which the add does not read.
   match unsafe { image.hook_call(row.add, &island, node_add_detour as *const () as usize) } {
      Ok(_) => log::info!("desktop members: hooked the plain member name add @ {:#x}", row.add),
      Err(err) => log::warn!("desktop members: plain member name hook failed: {err}"),
   }
}

/// Adds a plain row's name, then the decorations for the user id at
/// `[frame+id]`.
#[cfg(x86_desktop)]
unsafe extern "C" fn node_add_detour(
   row: *mut c_void,
   name: *mut c_void,
   frame: *const u8,
) -> *mut c_void {
   let Some(orig) = ORIG_NODE_ADD.get() else {
      return row;
   };
   // SAFETY: forwards the add's own arguments.
   let row = unsafe { orig(row, name) };
   if row.is_null() || frame.is_null() || !MEMBERS.active() {
      return row;
   }
   // SAFETY: the locator found the row keeping the member's user id in this
   // frame slot at the call.
   let user_id = unsafe {
      frame
         .add(NODE_USER_ID.load(Ordering::Relaxed))
         .cast::<u64>()
         .read_unaligned()
   };
   if user_id < MIN_SNOWFLAKE {
      return row;
   }
   match std::panic::catch_unwind(|| MEMBERS.lookup(user_id)) {
      Ok(Some(drawn)) => {
         crate::headers::append_to_node(row, drawn, ICON_SIZE, crate::headers::NameRow::Member)
      },
      _ => row,
   }
}

/// Adds the built name to the row, then the decorations for the user id the
/// builder took.
#[cfg(x86_desktop)]
unsafe extern "C" fn add_name_detour<const SITE: usize>(
   row: *mut c_void,
   parts: *mut c_void,
) -> *mut c_void {
   let Some(orig) = ORIG_ADDS[SITE].get() else {
      return row;
   };
   // SAFETY: forwards the add's own arguments.
   let row = unsafe { orig(row, parts) };
   let user_id = BUILT_FOR.replace(0);
   if user_id < MIN_SNOWFLAKE || row.is_null() || !MEMBERS.active() {
      return row;
   }
   match std::panic::catch_unwind(|| MEMBERS.lookup(user_id)) {
      Ok(Some(mut drawn)) => {
         if OWNER_CROWN.get().is_some() {
            drawn.retain(|item| !item.crown);
         }
         crate::headers::append_to_node(row, drawn, ICON_SIZE, crate::headers::NameRow::Member)
      },
      _ => row,
   }
}

/// Member names without their fonts, effects and gradients, for the
/// `plain-member-names` tweak.
#[cfg(x86_desktop)]
pub mod plain_names {
   use std::sync::{
      OnceLock,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   };

   use phoenix_sigs::locate::names::{
      self,
      MemberStyle,
      NO_EFFECT,
      NO_FONT,
      NO_GRADIENT,
   };

   /// Room for the style's fields, which end with the font's.
   const WORDS: usize = 64;

   /// A style with nothing to it.
   static PLAIN: OnceLock<[u64; WORDS]> = OnceLock::new();
   /// Plugins that want names plain.
   static HOLDERS: AtomicUsize = AtomicUsize::new(0);

   pub(super) fn install(ix: &crate::located::LazyIndex<'_>, builders: &[usize]) {
      let found = crate::located::get("names::member_style", || {
         let mut styles = builders.iter().map(|&func| names::member_style(ix, func));
         let first = styles.next().ok_or("no member name builder")??;
         for style in styles {
            if style? != first {
               return Err("member name builders take different styles".to_owned());
            }
         }
         Ok(first)
      });
      match found.and_then(|style| plain(style).ok_or_else(|| format!("{style:?} is too long"))) {
         Ok(style) => {
            let _ = PLAIN.set(style);
         },
         Err(err) => log::warn!("desktop members: {err}, names keep their styles"),
      }
   }

   fn plain(style: MemberStyle) -> Option<[u64; WORDS]> {
      let mut words = [0; WORDS];
      words[0] = NO_GRADIENT;
      for (at, byte) in [(style.effect, NO_EFFECT), (style.font, NO_FONT)] {
         let word = words.get_mut(at / 8)?;
         *word |= u64::from(byte) << (at % 8 * 8);
      }
      Some(words)
   }

   /// The style a name builder takes in place of `style`.
   pub(super) fn of(style: usize) -> usize {
      if HOLDERS.load(Ordering::Relaxed) == 0 {
         return style;
      }
      PLAIN.get().map_or(style, |plain| plain.as_ptr().addr())
   }

   pub fn acquire() -> bool {
      if PLAIN.get().is_none() {
         return false;
      }
      if HOLDERS.fetch_add(1, Ordering::Relaxed) == 0 {
         crate::redraw::rebuild_members();
      }
      true
   }

   pub fn release() {
      if HOLDERS.fetch_sub(1, Ordering::Relaxed) == 1 {
         crate::redraw::rebuild_members();
      }
   }

   #[cfg(test)]
   mod tests {
      use super::*;

      #[test]
      fn a_plain_style_says_so_where_the_builder_asks() {
         let words = plain(MemberStyle {
            effect: 0x70,
            font:   0x183,
         })
         .unwrap();
         let bytes = words.map(u64::to_le_bytes).concat();
         assert_eq!(bytes[..8], [0xFF; 8]);
         assert_eq!((bytes[0x70], bytes[0x183]), (2, 0xFF));
         assert_eq!(bytes.iter().filter(|&&byte| byte != 0).count(), 10);
         assert_eq!(
            plain(MemberStyle {
               effect: 0x70,
               font:   0x200,
            }),
            None
         );
      }
   }
}

#[cfg(not(x86_desktop))]
pub mod plain_names {
   pub const fn acquire() -> bool {
      false
   }

   pub const fn release() {}
}

/// What plugins draw in place of a member's name and its color, as the name
/// builder takes them.
#[cfg(x86_desktop)]
fn renamed(user_id: u64) -> (Option<crate::headers::SmolStr>, Option<crate::headers::NameColor>) {
   use crate::names::{
      MEMBER_COLOR,
      MEMBER_NAME,
      first,
   };
   if user_id < MIN_SNOWFLAKE || !MEMBERS.active() {
      return (None, None);
   }
   let Some(items) = MEMBERS.lookup_later(user_id) else {
      return (None, None);
   };
   let name = first(&items, |names| names.name.as_ref())
      .filter(|_| MEMBER_NAME.load(Ordering::Acquire));
   let color =
      first(&items, |names| names.color.as_ref()).filter(|_| MEMBER_COLOR.load(Ordering::Acquire));
   (
      name.map(crate::headers::SmolStr::shared),
      color
         .and_then(crate::names::color)
         .map(crate::headers::NameColor::of),
   )
}

/// Notes the user id the member name builder takes for [`add_name_detour`].
/// Arguments past the builder's own are the caller's stack, read and passed
/// back untouched.
#[cfg(x86_desktop)]
unsafe extern "C" fn builder_detour<const COPY: usize>(
   user_id: u64,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
) -> *mut c_void {
   let Some(orig) = ORIG_BUILDERS[COPY].get() else {
      return std::ptr::null_mut();
   };
   BUILT_FOR.set(user_id);
   let (name, color) = std::panic::catch_unwind(|| renamed(user_id)).unwrap_or_default();
   let a1 = name.as_ref().map_or(a1, |name| (&raw const *name).addr());
   let a2 = plain_names::of(a2);
   let a3 = color.as_ref().map_or(a3, |color| (&raw const *color).addr());
   // SAFETY: forwards the builder's own arguments, the name, style and color
   // swapped for ones of the same layout that outlive the call, which only
   // reads them.
   let node = unsafe { orig(user_id, a1, a2, a3, a4, a5, a6, a7) };
   if let Some(name) = name {
      name.release();
   }
   node
}

unsafe extern "C" fn name_child_detour(
   out: *mut c_void,
   div: *mut c_void,
   child: *mut c_void,
   frame: *const u8,
) -> *mut c_void {
   let Some(orig) = ORIG_NAME_CHILD.get().copied() else {
      return out;
   };
   // SAFETY: forwards `Div::child`'s own arguments.
   let row = unsafe { orig(out, div, child) };
   if !MEMBERS.active() || row.is_null() || frame.is_null() {
      return row;
   }
   // SAFETY: `frame` is the closure's environment, or what its decoded slot
   // holding the environment is addressed from; the environment holds a
   // pointer to the member's user id.
   let user_id = unsafe {
      let env = match CLOSURE_SLOT.load(Ordering::Relaxed) {
         ENV_IS_FRAME => frame,
         slot => frame.add(slot).cast::<*const u8>().read_unaligned(),
      };
      if env.is_null() {
         return row;
      }
      let id = env
         .add(ENV_USER_ID.load(Ordering::Relaxed))
         .cast::<*const u64>()
         .read_unaligned();
      if id.is_null() {
         return row;
      }
      id.read_unaligned()
   };
   decorate(row, user_id, 0.0);
   row
}

/// Appends what the member decorations drew for `user_id` to `row`, `lead`
/// pixels after the name.
pub fn decorate(row: *mut c_void, user_id: u64, lead: f32) {
   if user_id < MIN_SNOWFLAKE {
      return;
   }
   if let Some(lines) = lines_for(user_id) {
      let _ = std::panic::catch_unwind(|| gpui::append_pieces(row, &lines, Some(lead)));
   }
}

/// The text decorations drew for `user_id`, queueing them when unknown.
fn lines_for(user_id: u64) -> Option<Vec<gpui::Piece>> {
   let lines = MEMBERS
      .lookup(user_id)?
      .iter()
      .filter(|item| !item.text.is_empty() || !item.icons.is_empty())
      .map(RenderedAccessory::piece)
      .collect::<Vec<_>>();
   (!lines.is_empty()).then_some(lines)
}

#[cfg(arm64_desktop)]
mod arm64 {
   use std::cell::Cell;

   use super::{
      AtomicUsize,
      DM_LEAD,
      DmRow,
      Image,
      MEMBERS,
      MIN_SNOWFLAKE,
      NameChildFn,
      OnceLock,
      Ordering,
      c_void,
      decorate,
   };

   type DmRowFn = unsafe extern "C" fn(
      *mut c_void,
      *mut c_void,
      *const u8,
      *mut c_void,
      *mut c_void,
   ) -> *mut c_void;

   static ORIG_MEMBER_NAME: OnceLock<NameChildFn> = OnceLock::new();
   static MEMBER_ENV_USER_ID: AtomicUsize = AtomicUsize::new(0);

   static ORIG_DM_ROW: OnceLock<DmRowFn> = OnceLock::new();
   static ORIG_DIV_CHILD_ANY: OnceLock<NameChildFn> = OnceLock::new();
   static DM_NAME_RETURN: AtomicUsize = AtomicUsize::new(0);
   static DM_PROPS_SOME: AtomicUsize = AtomicUsize::new(0);
   static DM_PROPS_USER: AtomicUsize = AtomicUsize::new(0);

   thread_local! {
      static ACTIVE_DM_USER: Cell<u64> = const { Cell::new(0) };
      /// The user id the member name builder last took on this thread, until
      /// the row adds that name.
      static BUILT_FOR: Cell<u64> = const { Cell::new(0) };
   }

   /// The member name builder, `(user id, ..) -> node`, with every argument
   /// register forwarded.
   type BuilderFn = unsafe extern "C" fn(
      u64,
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
   ) -> *mut c_void;
   /// `(row, &parts) -> row`, adding the built name to the row.
   type AddNameFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
   /// One detour per function adding a built name, as rows call their own
   /// copies.
   const ADDS: usize = 4;

   static ORIG_BUILDER: OnceLock<BuilderFn> = OnceLock::new();
   static ORIG_ADDS: [OnceLock<AddNameFn>; ADDS] = [const { OnceLock::new() }; ADDS];

   /// Hooks the member name builder's entry, noting the user id, and the
   /// entries of the functions its rows add the name with, which append the
   /// decorations' icons after it.
   pub fn install_builder(
      image: &Image<'static>,
      builder: usize,
      stack_args: usize,
      adds: &[usize],
   ) {
      if stack_args > 0 {
         log::warn!(
            "desktop members: the member name builder reads {stack_args} stack arguments, skipping"
         );
         return;
      }
      let mut targets = adds
         .iter()
         .filter_map(|&site| {
            let word = u32::from_le_bytes(image.read(site, 4)?.try_into().ok()?);
            match phoenix_hook::arm64::decode(word, site) {
               phoenix_hook::arm64::Insn::Bl { target } => Some(target),
               _ => None,
            }
         })
         .collect::<Vec<_>>();
      targets.sort_unstable();
      targets.dedup();
      if targets.is_empty() || targets.len() > ADDS {
         log::warn!(
            "desktop members: {} member name add targets, skipping",
            targets.len()
         );
         return;
      }
      // SAFETY: called from `prepare` before Discord threads run; the builder
      // returns its node in x0 and reads no stack argument, checked above.
      let Some(orig) = (unsafe {
         crate::hook::<BuilderFn>(
            image,
            builder,
            builder_detour as *const () as usize,
            "desktop members: member name builder hook failed",
         )
      }) else {
         return;
      };
      let _ = ORIG_BUILDER.set(orig);
      log::info!("desktop members: hooked the member name builder @ {builder:#x}");
      let detours: [usize; ADDS] = [
         add_name_detour::<0> as *const () as usize,
         add_name_detour::<1> as *const () as usize,
         add_name_detour::<2> as *const () as usize,
         add_name_detour::<3> as *const () as usize,
      ];
      for ((target, detour), slot) in targets.into_iter().zip(detours).zip(&ORIG_ADDS) {
         // SAFETY: called from `prepare` before Discord threads run; each add
         // takes the row and the parts' address and returns the row in x0.
         if let Some(orig) = unsafe {
            crate::hook::<AddNameFn>(
               image,
               target,
               detour,
               "desktop members: member name add hook failed",
            )
         } {
            let _ = slot.set(orig);
            log::info!("desktop members: hooked the member name add @ {target:#x}");
         }
      }
   }

   #[allow(clippy::too_many_arguments)]
   unsafe extern "C" fn builder_detour(
      user_id: u64,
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
   ) -> *mut c_void {
      let Some(orig) = ORIG_BUILDER.get() else {
         return std::ptr::null_mut();
      };
      BUILT_FOR.set(user_id);
      // SAFETY: forwards the builder's own argument registers.
      unsafe {
         orig(
            user_id, a1, a2, a3, a4, a5, a6, a7, f0, f1, f2, f3, f4, f5, f6, f7,
         )
      }
   }

   unsafe extern "C" fn add_name_detour<const SITE: usize>(
      row: *mut c_void,
      parts: *mut c_void,
   ) -> *mut c_void {
      let Some(orig) = ORIG_ADDS[SITE].get() else {
         return row;
      };
      // SAFETY: forwards the add's own arguments.
      let row = unsafe { orig(row, parts) };
      let user_id = BUILT_FOR.replace(0);
      if user_id < MIN_SNOWFLAKE || row.is_null() || !MEMBERS.active() {
         return row;
      }
      match std::panic::catch_unwind(|| MEMBERS.lookup(user_id)) {
         Ok(Some(drawn)) => crate::headers::arm64::append_to_node(row, drawn, super::ICON_SIZE),
         _ => row,
      }
   }

   /// Hooks the member name closure, `(sret, row, env) -> Div`, reading the
   /// user id behind `[env+env_user_id]`.
   pub fn install_member(image: &Image<'static>, closure: usize, env_user_id: usize) {
      MEMBER_ENV_USER_ID.store(env_user_id, Ordering::Release);
      // SAFETY: called from `prepare` before Discord threads run;
      // `member_name_detour` matches the closure's x86-style sret ABI.
      if let Some(orig) = unsafe {
         crate::hook_sret::<NameChildFn>(
            image,
            closure,
            member_name_detour as *const () as usize,
            "desktop members: member name hook failed",
         )
      } {
         let _ = ORIG_MEMBER_NAME.set(orig);
         log::info!(
            "desktop members: hooked member name closure @ {closure:#x} (env +{env_user_id:#x})"
         );
      }
   }

   /// Hooks the DM row and its `Div::child::<AnyElement>` (`child`), which
   /// decorates only the call adding the name box.
   pub fn install_dm(image: &Image<'static>, row: &DmRow, child: usize) {
      DM_PROPS_SOME.store(row.some, Ordering::Release);
      DM_PROPS_USER.store(row.user, Ordering::Release);
      DM_NAME_RETURN.store(row.site + 4, Ordering::Release);
      // SAFETY: called from `prepare` before Discord threads run; each detour
      // matches its target's x86-style sret ABI, `div_child_any_detour` with
      // the return address after `Div::child`'s two arguments.
      let hooked = unsafe {
         let Some(orig_row) = crate::hook_sret::<DmRowFn>(
            image,
            row.func,
            dm_row_detour as *const () as usize,
            "desktop members: DM row hook failed",
         ) else {
            return;
         };
         let _ = ORIG_DM_ROW.set(orig_row);
         match image.hook_sret_entry(child, div_child_any_detour as *const () as usize, Some(3)) {
            Ok(orig) => {
               let _ = ORIG_DIV_CHILD_ANY.set(std::mem::transmute::<usize, NameChildFn>(orig));
               true
            },
            Err(err) => {
               log::warn!("desktop members: DM child hook failed: {err}");
               false
            },
         }
      };
      if hooked {
         log::info!(
            "desktop members: hooked DM row @ {:#x} (name @ {:#x}, child {child:#x})",
            row.func,
            row.site
         );
      }
   }

   unsafe extern "C" fn member_name_detour(
      out: *mut c_void,
      row: *mut c_void,
      env: *mut c_void,
   ) -> *mut c_void {
      let Some(orig) = ORIG_MEMBER_NAME.get().copied() else {
         return out;
      };
      // SAFETY: forwards `member_name`'s own arguments.
      let result = unsafe { orig(out, row, env) };
      if !MEMBERS.active() || result.is_null() || env.is_null() {
         return result;
      }
      // SAFETY: `env` holds a pointer to the member's `u64` user id at the
      // decoded offset.
      let user_id = unsafe {
         let id_ptr = env
            .cast::<u8>()
            .add(MEMBER_ENV_USER_ID.load(Ordering::Relaxed))
            .cast::<*const u64>()
            .read_unaligned();
         if id_ptr.is_null() {
            return result;
         }
         id_ptr.read_unaligned()
      };
      decorate(result, user_id, 0.0);
      result
   }

   unsafe extern "C" fn dm_row_detour(
      out: *mut c_void,
      a0: *mut c_void,
      props: *const u8,
      a2: *mut c_void,
      a3: *mut c_void,
   ) -> *mut c_void {
      let Some(orig) = ORIG_DM_ROW.get().copied() else {
         return out;
      };
      #[cfg(target_os = "macos")]
      if !a3.is_null() && crate::redraw::available() {
         // SAFETY: this UI-thread DM render passes its live Window in x2
         // and a Context in x3 that starts with the App pointer.
         unsafe {
            let app = a3.cast::<*mut c_void>().read();
            crate::redraw::observe_app(app);
            crate::redraw::capture(crate::redraw::Target::Dms, a2);
         }
      }
      let user_id = if MEMBERS.active() && !props.is_null() {
         // SAFETY: `props` holds the recipient's `Option<UserId>` at the
         // decoded offsets; `some == 0` for group DMs.
         unsafe {
            let some = props
               .add(DM_PROPS_SOME.load(Ordering::Relaxed))
               .cast::<u64>()
               .read_unaligned();
            if some != 0 {
               props
                  .add(DM_PROPS_USER.load(Ordering::Relaxed))
                  .cast::<u64>()
                  .read_unaligned()
            } else {
               0
            }
         }
      } else {
         0
      };
      let prev_user = ACTIVE_DM_USER.replace(user_id);
      // SAFETY: forwards `dm_row`'s own arguments.
      let res = unsafe { orig(out, a0, props, a2, a3) };
      ACTIVE_DM_USER.set(prev_user);
      res
   }

   unsafe extern "C" fn div_child_any_detour(
      out: *mut c_void,
      div: *mut c_void,
      child: *mut c_void,
      ret: usize,
   ) -> *mut c_void {
      let Some(orig) = ORIG_DIV_CHILD_ANY.get().copied() else {
         return out;
      };
      // SAFETY: forwards `Div::child`'s own arguments.
      let row = unsafe { orig(out, div, child) };
      let user_id = ACTIVE_DM_USER.get();
      if ret == DM_NAME_RETURN.load(Ordering::Relaxed) && user_id != 0 && !row.is_null() {
         decorate(row, user_id, DM_LEAD);
      }
      row
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn item(text: &str, priority: i32) -> RenderedAccessory {
      RenderedAccessory {
         text: text.to_owned(),
         priority,
         ..RenderedAccessory::default()
      }
   }

   fn cache(entry: CacheEntry) -> (BoundedCache<CacheEntry>, u64) {
      let mut map = BoundedCache::new(4);
      map.insert(1, entry);
      let revision = map.revision(1).unwrap();
      (map, revision)
   }

   #[test]
   fn expiring_keeps_what_a_row_shows() {
      let owner = vec![item("OWNER", 0)];
      for mut entry in [
         CacheEntry::Ready(owner.clone()),
         CacheEntry::Pending(owner.clone()),
         CacheEntry::Partial {
            js:    Vec::new(),
            shown: owner.clone(),
         },
      ] {
         entry.expire();
         assert_eq!(entry, CacheEntry::Stale(owner.clone()));
      }
   }

   #[test]
   fn js_results_wait_for_wasm_behind_what_shows() {
      let js = vec![item("js", 1)];
      let old = CacheEntry::Ready(vec![item("OWNER", 0), item("js", 1)]);
      let entry = CacheEntry::with_js(js.clone(), Some(&old), true);
      assert_eq!(entry.shown(), old.shown());
      assert_eq!(CacheEntry::with_js(js.clone(), None, true).shown(), js);
      assert_eq!(CacheEntry::with_js(js.clone(), Some(&old), false), CacheEntry::Ready(js));
   }

   #[test]
   fn settling_tells_only_visible_changes() {
      let owner = vec![item("OWNER", 0)];
      let (mut map, revision) = cache(CacheEntry::Pending(owner.clone()));
      assert!(!settle(&mut map, 1, revision, Some(owner.clone())));
      let (mut map, revision) = cache(CacheEntry::Pending(owner));
      assert!(settle(&mut map, 1, revision, Some(Vec::new())));
      assert_eq!(map.get(1), Some(&CacheEntry::Ready(Vec::new())));
   }

   #[test]
   fn a_tooltip_stays_up_while_its_text_changes() {
      let tipped = |text| {
         vec![RenderedAccessory {
            tip: gpui::Tip::new(text),
            ..item("timer", 0)
         }]
      };
      let id = |items: &[RenderedAccessory]| items[0].tip.as_ref().map(gpui::Tip::id);
      let old = tipped("00:01");
      let was = id(&old);
      let (mut map, revision) = cache(CacheEntry::Pending(old));
      assert!(settle(&mut map, 1, revision, Some(tipped("00:02"))));
      assert_eq!(map.get(1).and_then(|entry| id(entry.shown())), was);
   }

   #[test]
   fn settling_joins_js_items_by_priority() {
      let (mut map, revision) = cache(CacheEntry::Partial {
         js:    vec![item("js", 1)],
         shown: Vec::new(),
      });
      assert!(settle(&mut map, 1, revision, Some(vec![item("OWNER", 0)])));
      assert_eq!(
         map.get(1),
         Some(&CacheEntry::Ready(vec![item("OWNER", 0), item("js", 1)]))
      );
   }

   #[test]
   fn busy_or_outdated_renders_keep_the_row() {
      let owner = vec![item("OWNER", 0)];
      let (mut map, revision) = cache(CacheEntry::Pending(owner.clone()));
      assert!(!settle(&mut map, 1, revision, None));
      assert_eq!(map.get(1), Some(&CacheEntry::Stale(owner.clone())));
      map.insert(1, CacheEntry::Pending(owner.clone()));
      assert!(!settle(&mut map, 1, revision, Some(Vec::new())));
      assert_eq!(map.get(1), Some(&CacheEntry::Pending(owner)));
   }
}
