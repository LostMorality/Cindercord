//! The `profile` surface (wave 2, B4) and the wasm `add-profile-section`
//! decorations on desktop.
//!
//! The detour on `ProfileView`'s render, which
//! [`phoenix_sigs::locate::profile::profile`] finds, draws what plugins add
//! under the profile card in the popout, the full profile and the DM sidebar:
//! their `sections` (a heading and lines each), the `nickname-icons` in one
//! row, and a row of buttons, the plugins' `buttons` and one per `tabs` entry.
//! A button press fires `pressed` with `what: "button"`; a tab's button opens
//! the tab's lines in a page. Plugins answer on a worker thread and what they
//! return is kept per user, so the profile never waits on them.
//!
//! Not hooked on this build, so refused as unhooked: the `open` operation,
//! `overflow-rows`, `badge-tooltip`, and the profile's own avatar, banner,
//! badge and role presses.

use std::{
   collections::HashMap,
   ffi::c_void,
   panic::AssertUnwindSafe,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         AtomicIsize,
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   Decoration,
   IconSpec,
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};
use serde::Deserialize;

use crate::{
   accessories::RenderedAccessory,
   cache::{
      BoundedCache,
      batch,
   },
   gpui::{
      self,
      BtnSize,
      BtnVariant,
      Icon,
      Piece,
      RawAnyElement,
      RcFnVtbl,
   },
   members::MIN_SNOWFLAKE,
   surfaces::{
      self,
      unhooked,
   },
};

/// `fn(out: &mut AnyElement, a, b, c) -> out`, one of `a`, `b`, `c` the
/// `&ProfileView`.
type RenderFn = unsafe extern "C" fn(
   *mut RawAnyElement,
   *mut c_void,
   *mut c_void,
   *mut c_void,
) -> *mut RawAnyElement;

const FONT_PX: f32 = 14.0;
const FONT_WEIGHT: f32 = 500.0;
const MAX_CACHE_ENTRIES: usize = 1024;
/// Most of one kind a plugin adds to one profile, so one plugin cannot fill
/// the card.
const MAX_ITEMS: usize = 16;
const MAX_LINES: usize = 32;
const MAX_TEXT: usize = 2000;
/// Presses kept for buttons on screen, the oldest overwritten first.
const PRESS_SLOTS: usize = 512;

/// The kinds this build draws or fires.
const SECTIONS: &str = "sections";
const TABS: &str = "tabs";
const BUTTONS: &str = "buttons";
const NICKNAME_ICONS: &str = "nickname-icons";
const PRESSED: &str = "pressed";
/// Kinds of the contract this build has not hooked.
const UNHOOKED_KINDS: [&str; 2] = ["overflow-rows", "badge-tooltip"];

static ORIGINAL: OnceLock<RenderFn> = OnceLock::new();
/// Which argument after `out` is `&ProfileView`, from 0.
static THIS_ARG: AtomicUsize = AtomicUsize::new(usize::MAX);
/// Where `ProfileView` keeps the shown user's id.
static USER_FIELD: AtomicIsize = AtomicIsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);
/// The last profile drawn, 0 before any.
static SHOWN: AtomicU64 = AtomicU64::new(0);
static CACHE: LazyLock<RwLock<BoundedCache<Entry>>> =
   LazyLock::new(|| RwLock::new(BoundedCache::new(MAX_CACHE_ENTRIES)));
/// Bumped whenever the cache is dropped, so additions rendered before are
/// not kept.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static WORKER: OnceLock<mpsc::Sender<u64>> = OnceLock::new();
static STARTING: Mutex<()> = Mutex::new(());
static WARNED: AtomicBool = AtomicBool::new(false);
static PRESSES: LazyLock<Mutex<Presses>> = LazyLock::new(|| Mutex::new(Presses::default()));

static PRESS_VTBL: RcFnVtbl = RcFnVtbl::for_u64(press_callback as *const c_void);

enum Entry {
   Pending,
   Ready(Additions),
}

/// What every plugin adds to one user's profile.
#[derive(Clone, Default)]
struct Additions {
   /// Rows of pieces: each section's heading, then its lines.
   rows:    Vec<Vec<Piece>>,
   buttons: Vec<Button>,
}

impl Additions {
   fn is_empty(&self) -> bool {
      self.rows.is_empty() && self.buttons.is_empty()
   }

   /// Whether both draw the same. Buttons compare by label alone, since each
   /// gathering gives them new press ids.
   fn same(&self, other: &Self) -> bool {
      self.rows.len() == other.rows.len()
         && self.rows.iter().zip(&other.rows).all(|(a, b)| {
            a.len() == b.len()
               && a
                  .iter()
                  .zip(b)
                  .all(|(a, b)| a.text == b.text && a.color == b.color && a.icons == b.icons)
         })
         && self.buttons.len() == other.buttons.len()
         && self
            .buttons
            .iter()
            .zip(&other.buttons)
            .all(|(a, b)| a.label == b.label && a.tab == b.tab)
   }
}

#[derive(Clone)]
struct Button {
   label:  String,
   /// The press table slot id the button's closure carries.
   action: u64,
   /// Plugin buttons draw as primary, tabs as secondary.
   tab:    bool,
}

/// What a press does.
#[derive(Clone)]
enum Press {
   /// Fires `pressed` with `what: "button"`.
   Button { id: String, user: u64 },
   /// Opens a tab's lines in a page.
   Tab { title: String, lines: Vec<String> },
}

#[derive(Default)]
struct Presses {
   next:  u64,
   slots: HashMap<usize, (u64, Press)>,
}

impl Presses {
   /// Keeps `press` and returns the id its button carries, never 0.
   fn add(&mut self, press: Press) -> u64 {
      self.next += 1;
      let id = self.next;
      self.slots.insert(slot_of(id), (id, press));
      id
   }

   fn get(&self, id: u64) -> Option<Press> {
      match self.slots.get(&slot_of(id)) {
         Some((kept, press)) if *kept == id => Some(press.clone()),
         _ => None,
      }
   }
}

fn slot_of(id: u64) -> usize {
   usize::try_from(id % PRESS_SLOTS as u64).unwrap_or(0)
}

/// Hooks `ProfileView`'s render, before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !gpui::supports_accessories() {
      log::warn!("profile: GPUI text/push primitives unavailable, skipping");
      return;
   }
   gpui::locate_svg(ix);
   let found = match crate::located::get("profile::profile", || {
      phoenix_sigs::locate::profile::profile(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile: {err}");
         return;
      },
   };
   THIS_ARG.store(found.this, Ordering::Release);
   USER_FIELD.store(found.user, Ordering::Release);
   // SAFETY: runs before Discord's threads, and the detour has the render's
   // ABI.
   if let Some(original) = unsafe {
      crate::hook_sret::<RenderFn>(image, found.render, render as *const () as usize, "profile")
   } {
      let _ = ORIGINAL.set(original);
      HOOKED.store(true, Ordering::Release);
      log::info!(
         "profile: hooked @ {:#x}, self is argument {}, user id at self+{:#x}",
         found.render,
         found.this,
         found.user
      );
   }
}

/// Runs a `profile` operation. Never fires listeners: a JS caller holds the
/// engine.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.op {
      "refresh" => {
         if !HOOKED.load(Ordering::Acquire) {
            return Err(unhooked(Surface::Profile, call.op));
         }
         let args = parse_refresh(call.args)?;
         redecorate(args);
         Ok("null".to_owned())
      },
      "open" => {
         parse_user_args(call.args)?;
         Err(unhooked(Surface::Profile, call.op))
      },
      _ => Err(SurfaceError::Invalid),
   }
}

/// Takes a listener for a kind this build draws, refusing the rest.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   let kind = listener.kind.as_str();
   if UNHOOKED_KINDS.contains(&kind) {
      return Err(unhooked(Surface::Profile, kind));
   }
   if ![SECTIONS, TABS, BUTTONS, NICKNAME_ICONS, PRESSED].contains(&kind) {
      return Err(SurfaceError::Invalid);
   }
   if !HOOKED.load(Ordering::Acquire) {
      return Err(unhooked(Surface::Profile, kind));
   }
   if kind != PRESSED {
      let _ = worker();
      clear_cache();
   }
   Ok(())
}

pub fn unlistened(listener: &SurfaceListener) {
   if listener.kind != PRESSED && HOOKED.load(Ordering::Acquire) {
      clear_cache();
   }
}

/// Asks the plugins again for `user`, or for every user.
pub fn redecorate(user: Option<u64>) {
   if !HOOKED.load(Ordering::Acquire) {
      return;
   }
   if active() {
      let _ = worker();
   }
   match user {
      Some(user) => {
         if let Ok(mut cache) = CACHE.write() {
            cache.remove(user);
         }
         if shown() == Some(user) {
            invalidate();
         }
      },
      None => clear_cache(),
   }
}

/// Whether a plugin adds anything to profiles.
fn active() -> bool {
   [SECTIONS, TABS, BUTTONS, NICKNAME_ICONS]
      .iter()
      .any(|kind| surfaces::any(Surface::Profile, kind))
      || phoenix_runtime::wasm_decorates(Decoration::ProfileSection)
}

fn clear_cache() {
   if let Ok(mut cache) = CACHE.write() {
      GENERATION.fetch_add(1, Ordering::AcqRel);
      cache.clear();
   }
   if shown().is_some() {
      invalidate();
   }
}

fn shown() -> Option<u64> {
   let user = SHOWN.load(Ordering::Acquire);
   (user != 0).then_some(user)
}

fn invalidate() {
   crate::accessories::invalidate_discord_windows();
}

#[derive(Deserialize)]
struct UserArgs {
   user: Snowflake,
}

#[derive(Deserialize)]
struct RefreshArgs {
   #[serde(default)]
   user: Option<Snowflake>,
}

/// A snowflake sent as a decimal string, or as a number by JS callers.
#[derive(Deserialize)]
#[serde(untagged)]
enum Snowflake {
   Text(String),
   Number(u64),
}

impl Snowflake {
   fn id(&self) -> Option<u64> {
      let id = match self {
         Self::Text(text) => text.parse().ok()?,
         Self::Number(id) => *id,
      };
      (id >= MIN_SNOWFLAKE).then_some(id)
   }
}

fn parse_user_args(args: &str) -> Result<u64, SurfaceError> {
   serde_json::from_str::<UserArgs>(args)
      .ok()
      .and_then(|args| args.user.id())
      .ok_or(SurfaceError::Invalid)
}

fn parse_refresh(args: &str) -> Result<Option<u64>, SurfaceError> {
   let trimmed = args.trim();
   if trimmed.is_empty() || trimmed == "null" {
      return Ok(None);
   }
   let args = serde_json::from_str::<RefreshArgs>(trimmed).map_err(|_| SurfaceError::Invalid)?;
   match args.user {
      None => Ok(None),
      Some(user) => user.id().map(Some).ok_or(SurfaceError::Invalid),
   }
}

#[derive(Deserialize)]
struct Section {
   title: String,
   #[serde(default)]
   lines: Vec<String>,
}

#[derive(Deserialize)]
struct Tab {
   id:    String,
   title: String,
   #[serde(default)]
   lines: Vec<String>,
}

#[derive(Deserialize)]
struct ButtonAnswer {
   id:    String,
   label: String,
}

#[derive(Deserialize)]
struct NicknameIcon {
   icon:    String,
   #[serde(default)]
   tooltip: Option<String>,
   /// 0xRRGGBB, else the icon takes the row's muted colour.
   #[serde(default)]
   color:   Option<u32>,
}

/// A filter answer of `T`s, at most [`MAX_ITEMS`], `None` when it is not
/// one.
fn parse_list<T: for<'de> Deserialize<'de>>(answer: &str) -> Option<Vec<T>> {
   let mut items = serde_json::from_str::<Vec<T>>(answer).ok()?;
   items.truncate(MAX_ITEMS);
   Some(items)
}

/// `text` cut to [`MAX_TEXT`] bytes on a char boundary.
fn clip(text: &str) -> &str {
   if text.len() <= MAX_TEXT {
      return text;
   }
   let mut end = MAX_TEXT;
   while !text.is_char_boundary(end) {
      end -= 1;
   }
   &text[..end]
}

/// Markup drawn as its text: emphasis, code and spoiler marks dropped and
/// links shown as their label.
fn plain(markup: &str) -> String {
   let mut out = String::with_capacity(markup.len());
   let mut rest = clip(markup);
   while let Some(ch) = rest.chars().next() {
      if let Some(after) = ["**", "__", "~~", "||"]
         .iter()
         .find_map(|mark| rest.strip_prefix(mark))
      {
         rest = after;
         continue;
      }
      if ch == '`' || ch == '*' {
         rest = &rest[1..];
         continue;
      }
      if ch == '['
         && let Some(close) = rest.find("](")
         && let Some(end) = rest[close..].find(')')
      {
         out.push_str(&rest[1..close]);
         rest = &rest[close + end + 1..];
         continue;
      }
      out.push(ch);
      rest = &rest[ch.len_utf8()..];
   }
   out
}

/// What `icon` names: SVG source, a URL, or a Mana icon.
fn icon_spec(icon: &str) -> IconSpec {
   let icon = icon.trim();
   if icon.starts_with("<svg") || icon.starts_with("<?xml") {
      IconSpec::Svg(icon.to_owned())
   } else if icon.starts_with("https://") || icon.starts_with("http://") {
      IconSpec::Url(icon.to_owned())
   } else {
      IconSpec::Mana(icon.to_owned())
   }
}

/// A nickname icon as a piece: the icon where the build draws it, else its
/// tooltip.
fn icon_piece(icon: &NicknameIcon) -> Option<Piece> {
   let drawn = crate::icons::path(&icon_spec(&icon.icon)).map(|path| {
      Icon {
         frames:   std::sync::Arc::from([path]),
         frame_ms: 1000,
         color:    icon.color.map(|rgb| 0xFF00_0000 | (rgb & 0x00FF_FFFF)),
         uri:      None,
         radius:   0,
      }
   });
   let text = match (&drawn, &icon.tooltip) {
      (Some(_), _) => String::new(),
      (None, Some(tooltip)) => plain(tooltip),
      (None, None) => return None,
   };
   Some(Piece {
      text,
      color: None,
      icons: drawn.into_iter().collect(),
      press: None,
   })
}

/// A section's heading, in capitals as Discord heads the profile's own.
fn heading(title: &str) -> Vec<Piece> {
   line(&plain(title).to_uppercase())
}

fn line(text: &str) -> Vec<Piece> {
   vec![Piece {
      text:  plain(text),
      color: None,
      icons: Vec::new(),
      press: None,
   }]
}

/// The `{user}` payload every profile filter gets.
fn payload(user: u64) -> String {
   serde_json::json!({ "user": user.to_string() }).to_string()
}

/// Every listener's answer to `kind` for `payload`, oldest listener first.
fn answers(kind: &str, payload: &str) -> Vec<String> {
   surfaces::of(Surface::Profile, kind)
      .iter()
      .filter_map(|listener| surfaces::fire_filter(listener, payload))
      .collect()
}

/// Asks every plugin what it adds to `user`'s profile. Blocks on them.
fn gather(user: u64) -> Additions {
   let payload = payload(user);
   let mut additions = Additions::default();

   let icons = answers(NICKNAME_ICONS, &payload)
      .iter()
      .filter_map(|answer| parse_list::<NicknameIcon>(answer))
      .flatten()
      .filter_map(|icon| icon_piece(&icon))
      .take(MAX_ITEMS)
      .collect::<Vec<_>>();
   if !icons.is_empty() {
      additions.rows.push(icons);
   }

   for section in answers(SECTIONS, &payload)
      .iter()
      .filter_map(|answer| parse_list::<Section>(answer))
      .flatten()
   {
      if !section.title.is_empty() {
         additions.rows.push(heading(&section.title));
      }
      additions
         .rows
         .extend(section.lines.iter().take(MAX_LINES).map(|text| line(text)));
   }
   additions.rows.extend(
      phoenix_runtime::wasm_decorate(Decoration::ProfileSection, user)
         .into_iter()
         .map(|rendered| {
            rendered
               .pieces
               .iter()
               .map(RenderedAccessory::piece_of)
               .collect()
         }),
   );

   // The signed-in user's own card is also the account popout's, which lays
   // `ProfileView` out in a box the row cannot be anchored in: it spilled
   // under the popout, across the window. Their own profile gets no buttons;
   // plugins offer theirs for yourself elsewhere (a menu row or a setting).
   if phoenix_runtime::account::current_user() == Some(user) {
      return additions;
   }
   let mut presses = PRESSES.lock().unwrap_or_else(PoisonError::into_inner);
   for button in answers(BUTTONS, &payload)
      .iter()
      .filter_map(|answer| parse_list::<ButtonAnswer>(answer))
      .flatten()
      .take(MAX_ITEMS)
   {
      let action = presses.add(Press::Button {
         id: button.id,
         user,
      });
      additions.buttons.push(Button {
         label: plain(&button.label),
         action,
         tab: false,
      });
   }
   for tab in answers(TABS, &payload)
      .iter()
      .filter_map(|answer| parse_list::<Tab>(answer))
      .flatten()
      .take(MAX_ITEMS)
   {
      let label = plain(&tab.title);
      let action = presses.add(Press::Tab {
         title: if label.is_empty() {
            tab.id
         } else {
            label.clone()
         },
         lines: tab
            .lines
            .iter()
            .take(MAX_LINES)
            .map(|text| clip(text).to_owned())
            .collect(),
      });
      additions.buttons.push(Button {
         label,
         action,
         tab: true,
      });
   }
   drop(presses);
   additions
}

/// The thread plugins answer on, started the first time it is needed.
fn worker() -> Option<&'static mpsc::Sender<u64>> {
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let _starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let (tx, rx) = mpsc::channel::<u64>();
   match std::thread::Builder::new()
      .name("sunbird-profile".to_owned())
      .spawn(move || render_requests(&rx))
   {
      Ok(_) => Some(WORKER.get_or_init(|| tx)),
      Err(err) => {
         if !WARNED.swap(true, Ordering::Relaxed) {
            log::warn!("profile: no thread to ask plugins on: {err}");
         }
         None
      },
   }
}

fn render_requests(rx: &mpsc::Receiver<u64>) {
   while let Ok(user) = rx.recv() {
      for user in batch(user, rx) {
         if !active() {
            break;
         }
         let generation = GENERATION.load(Ordering::Acquire);
         let Some(seen) = CACHE.read().ok().and_then(|cache| cache.revision(user)) else {
            continue;
         };
         let additions =
            std::panic::catch_unwind(|| gather(user)).unwrap_or_else(|_| Additions::default());
         store(user, additions, generation, seen);
      }
   }
}

/// Keeps what the plugins added for `user`, unless the cache was dropped or
/// the entry changed since it was asked for, and repaints when it changed the
/// profile on screen.
fn store(user: u64, additions: Additions, generation: u64, seen: u64) {
   let changed = CACHE.write().is_ok_and(|mut cache| {
      if GENERATION.load(Ordering::Acquire) != generation || cache.revision(user) != Some(seen) {
         return false;
      }
      let same = matches!(cache.get(user), Some(Entry::Ready(old)) if old.same(&additions));
      cache.insert(user, Entry::Ready(additions));
      !same
   });
   if changed && shown() == Some(user) {
      invalidate();
   }
}

/// What the plugins added for `user`, asking them when unknown.
fn lookup(user: u64) -> Option<Additions> {
   if let Ok(cache) = CACHE.read()
      && let Some(entry) = cache.get(user)
   {
      return match entry {
         Entry::Ready(additions) if !additions.is_empty() => Some(additions.clone()),
         _ => None,
      };
   }
   let ask = CACHE.write().is_ok_and(|mut cache| {
      if cache.contains_key(user) {
         return false;
      }
      cache.insert(user, Entry::Pending);
      true
   });
   if ask
      && worker().is_none_or(|tx| tx.send(user).is_err())
      && let Ok(mut cache) = CACHE.write()
      && matches!(cache.get(user), Some(Entry::Pending))
   {
      cache.remove(user);
   }
   None
}

extern "C" fn render(
   out: *mut RawAnyElement,
   a: *mut c_void,
   b: *mut c_void,
   c: *mut c_void,
) -> *mut RawAnyElement {
   // The jump is written just before `ORIGINAL` is set, all before Discord
   // runs.
   let original = *ORIGINAL.wait();
   // SAFETY: the trampoline runs the original with Discord's arguments.
   let returned = unsafe { original(out, a, b, c) };
   let _ = std::panic::catch_unwind(AssertUnwindSafe(|| decorate(out, [a, b, c])));
   returned
}

/// Draws the plugins' additions under the profile `out` holds.
fn decorate(out: *mut RawAnyElement, args: [*mut c_void; 3]) {
   let Some(this) = args.get(THIS_ARG.load(Ordering::Acquire)).copied() else {
      return;
   };
   if this.is_null() {
      return;
   }
   // SAFETY: `ProfileView` keeps the shown user's id at the decoded field.
   let user = unsafe {
      this
         .cast::<u8>()
         .offset(USER_FIELD.load(Ordering::Acquire))
         .cast::<u64>()
         .read_unaligned()
   };
   if user < MIN_SNOWFLAKE {
      return;
   }
   SHOWN.store(user, Ordering::Release);
   if !active() {
      return;
   }
   let Some(additions) = lookup(user) else {
      return;
   };
   // An element's first word is a pointer, so 0 is no element.
   // SAFETY: the original filled what `out` points to.
   let mut drawn = unsafe { out.cast::<usize>().read_unaligned() } != 0;
   if !additions.rows.is_empty() {
      drawn |= gpui::wrap_with_rows(out, drawn, &additions.rows, FONT_PX, Some(FONT_WEIGHT));
   }
   if !additions.buttons.is_empty() {
      wrap_with_buttons(out, drawn, user, &additions.buttons);
   }
}

/// Puts a row of `buttons` under the element `out` holds, or alone without
/// `drawn`.
fn wrap_with_buttons(out: *mut RawAnyElement, drawn: bool, user: u64, buttons: &[Button]) {
   let Some(mut row) = gpui::h_wrap(8.0) else {
      return;
   };
   for (index, button) in buttons.iter().enumerate() {
      let variant = if button.tab {
         BtnVariant::Secondary
      } else {
         BtnVariant::Primary
      };
      if let Some(built) = gpui::build_raw_button(
         &format!("sunbird-profile-{user}-{index}"),
         &button.label,
         variant,
         BtnSize::Small,
         &raw const PRESS_VTBL,
         button.action,
      ) {
         row = gpui::push_raw_button(row, built);
      }
   }
   let Some(mut outer) = gpui::v_stack(8.0) else {
      return;
   };
   if drawn {
      // SAFETY: takes the rendered element out of `out`; it or the new stack
      // holding it goes back before returning.
      let mut orig = unsafe { std::ptr::read(out) };
      if !gpui::push_any(&mut outer, &mut orig) {
         // SAFETY: puts the element back where it was taken from.
         unsafe { std::ptr::write(out, orig) };
         return;
      }
   }
   gpui::write_any(gpui::push_div(outer, row), out);
}

/// Mana `Button::on_click` calls `Fn::call(&self, event, window, app)`.
unsafe extern "C" fn press_callback(
   self_ptr: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if self_ptr.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to the `u64` in the button's `RcInner`.
      let action = unsafe { *self_ptr };
      let press = PRESSES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(action);
      // Off the render thread: JS listeners run on the engine, and the page
      // opens through the modal queue.
      match press {
         Some(Press::Button { id, user }) => {
            let payload = pressed_payload("button", &id, user);
            std::thread::spawn(move || surfaces::emit(Surface::Profile, PRESSED, &payload));
         },
         Some(Press::Tab { title, lines }) => {
            std::thread::spawn(move || {
               crate::modal::open_page(crate::modal::PageModalSpec {
                  title,
                  sections: vec![crate::modal::ModalSection::Text {
                     title: None,
                     text:  lines.join("\n"),
                  }],
               });
            });
         },
         None => {},
      }
   });
}

/// The `pressed` event's payload.
fn pressed_payload(what: &str, id: &str, user: u64) -> String {
   serde_json::json!({ "what": what, "id": id, "user": user.to_string() }).to_string()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn refresh_takes_nothing_or_a_user() {
      assert_eq!(parse_refresh("null").ok(), Some(None));
      assert_eq!(parse_refresh("").ok(), Some(None));
      assert_eq!(parse_refresh("{}").ok(), Some(None));
      assert_eq!(
         parse_refresh(r#"{"user":"80351110224678912"}"#).ok(),
         Some(Some(80_351_110_224_678_912))
      );
      assert_eq!(
         parse_refresh(r#"{"user":80351110224678912}"#).ok(),
         Some(Some(80_351_110_224_678_912))
      );
      assert!(parse_refresh(r#"{"user":"12"}"#).is_err());
      assert!(parse_refresh(r#"{"user":"abc"}"#).is_err());
      assert!(parse_refresh("[").is_err());
   }

   #[test]
   fn open_needs_a_user() {
      assert_eq!(
         parse_user_args(r#"{"user":"80351110224678912","guild":"1"}"#).ok(),
         Some(80_351_110_224_678_912)
      );
      assert!(parse_user_args("{}").is_err());
      assert!(parse_user_args("null").is_err());
   }

   #[test]
   fn answers_parse_to_their_kinds() {
      let sections = parse_list::<Section>(r#"[{"title":"Since","lines":["a","b"]}]"#).unwrap();
      assert_eq!(sections[0].title, "Since");
      assert_eq!(sections[0].lines, ["a", "b"]);
      let tabs = parse_list::<Tab>(r#"[{"id":"t","title":"Notes","lines":[]}]"#).unwrap();
      assert_eq!(
         (tabs[0].id.as_str(), tabs[0].title.as_str()),
         ("t", "Notes")
      );
      let buttons =
         parse_list::<ButtonAnswer>(r#"[{"id":"b","label":"Wave","icon":"x"}]"#).unwrap();
      assert_eq!(
         (buttons[0].id.as_str(), buttons[0].label.as_str()),
         ("b", "Wave")
      );
      let icons = parse_list::<NicknameIcon>(r#"[{"icon":"Star","tooltip":"Friend"}]"#).unwrap();
      assert_eq!(icons[0].tooltip.as_deref(), Some("Friend"));
      assert!(parse_list::<Section>(r#"{"title":"x"}"#).is_none());
      let many = format!("[{}]", vec![r#"{"title":"x"}"#; 40].join(","));
      assert_eq!(parse_list::<Section>(&many).unwrap().len(), MAX_ITEMS);
   }

   #[test]
   fn markup_draws_as_its_text() {
      assert_eq!(plain("**bold** and __under__"), "bold and under");
      assert_eq!(plain("`code` ||secret|| ~~gone~~"), "code secret gone");
      assert_eq!(
         plain("see [the docs](https://example.com) now"),
         "see the docs now"
      );
      assert_eq!(plain("a [b] c"), "a [b] c");
      assert_eq!(plain("héllo *wörld*"), "héllo wörld");
      assert!(clip(&"é".repeat(MAX_TEXT)).len() <= MAX_TEXT);
   }

   #[test]
   fn icons_name_their_source() {
      assert!(matches!(
         icon_spec("<svg viewBox='0 0 1 1'/>"),
         IconSpec::Svg(_)
      ));
      assert!(matches!(
         icon_spec("https://cdn.example/a.png"),
         IconSpec::Url(_)
      ));
      assert!(matches!(icon_spec("StarIcon"), IconSpec::Mana(_)));
   }

   #[test]
   fn payloads_carry_ids_as_strings() {
      let value: serde_json::Value =
         serde_json::from_str(&payload(80_351_110_224_678_912)).unwrap();
      assert_eq!(value["user"], "80351110224678912");
      let pressed: serde_json::Value =
         serde_json::from_str(&pressed_payload("button", "wave", 80_351_110_224_678_912)).unwrap();
      assert_eq!(pressed["what"], "button");
      assert_eq!(pressed["id"], "wave");
      assert_eq!(pressed["user"], "80351110224678912");
      assert!(pressed.get("guild").is_none());
   }

   #[test]
   fn presses_keep_the_newest_per_slot() {
      let mut presses = Presses::default();
      let first = presses.add(Press::Tab {
         title: "a".to_owned(),
         lines: Vec::new(),
      });
      assert!(presses.get(first).is_some());
      for _ in 0..PRESS_SLOTS {
         presses.add(Press::Tab {
            title: "b".to_owned(),
            lines: Vec::new(),
         });
      }
      assert!(presses.get(first).is_none());
      assert!(presses.get(0).is_none());
   }
}
