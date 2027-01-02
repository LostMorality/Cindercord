//! The `profile` surface (wave 2, B4) and the wasm `add-profile-section`
//! decorations on desktop.
//!
//! The detour on `ProfileView`'s render, which
//! [`phoenix_sigs::locate::profile::profile`] finds, draws what plugins add
//! under the profile card in the popout and the DM sidebar (not the full
//! profile, whose card is the modal itself and lists Discord's own sections):
//! their `sections` (a heading and lines each), the `nickname-icons` in one
//! row, and a row of buttons, the plugins' `buttons` and one per `tabs` entry.
//! A button with `place: "banner"` draws as a small pill over the banner's
//! corner instead, and one with `place: "actions"` as a square icon button in
//! the profile's action row, before Discord's More button. Both also draw on
//! the signed-in user's own profile, which gets no row of buttons. One with
//! `place: "name"` is a bare icon of its own `size` in a wrapping row under
//! the name, `gap` pixels apart, on the banner where that can't be hooked. One
//! with
//! `place: "roles"` is a small icon button after the role pills, see
//! [`crate::role_rows`], and the `popout` operation opens
//! [`crate::popout`] beside it or beside the role last pressed.
//! A button press fires `pressed` with `what: "button"` and `mouse: "left"` or
//! `"right"`; a tab's button opens the tab's lines in a page. A tab with
//! `items` is one of the full profile's own instead, see `profile_tabs`, and
//! `server-rows` is `mutual_rows`'. Plugins answer on a worker thread and what
//! they return is kept per user, so the profile never waits on them.
//!
//! `overflow-rows` go in the More menu, see [`crate::context_menu::profile`],
//! and a press on one arrives as `pressed` with `what: "overflow"`. A press on
//! a badge does as `"badge"`, see `profile_badges`.
//!
//! Not hooked on this build, so refused as unhooked: the `open` operation,
//! `badge-tooltip`, and the profile's own avatar and banner presses.

use std::{
   cell::Cell,
   collections::HashMap,
   ffi::c_void,
   panic::AssertUnwindSafe,
   sync::{
      Arc,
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
   popout::{
      Mark,
      Tip,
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

/// The builder of the More button: it fills its first argument with the button,
/// or with none.
type MoreFn = unsafe extern "C" fn(
   *mut RawAnyElement,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
) -> *mut RawAnyElement;
/// The banner builder, `fn(out: &mut Div, &ProfileView, ..) -> out`; the
/// trailing stack arguments are forwarded whether it reads them or not.
type BannerFn = unsafe extern "C" fn(
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
   *mut u8,
) -> *mut u8;

const FONT_PX: f32 = 14.0;
const FONT_WEIGHT: f32 = 500.0;
const MAX_CACHE_ENTRIES: usize = 1024;
/// Most of one kind a plugin adds to one profile, so one plugin cannot fill
/// the card.
const MAX_ITEMS: usize = 48;
/// The most rows in a plugin's own tab.
const MAX_TAB_ITEMS: usize = 100;
const MAX_LINES: usize = 32;
const MAX_TEXT: usize = 2000;
/// Presses kept for buttons on screen, the oldest overwritten first.
const PRESS_SLOTS: usize = 512;
/// Longest pill or action label drawn, in chars.
const MAX_LABEL: usize = 21;
/// Banner pills: inset from the card's top and side, and the right side's
/// room for Discord's own corner buttons (More, the sidebar's two icons, the
/// full profile's close button).
const PILL_TOP: f32 = 10.0;
const PILL_SIDE: f32 = 10.0;
/// Clears Discord's own buttons in the banner's top right corner (More and
/// the close or edit button), which sit within 50 px of the edge.
const PILL_RIGHT: f32 = 60.0;
/// The same beside two of them, the friend button and More, which the popout
/// and the sidebar show for everyone but the user.
const PILL_RIGHT_PAIR: f32 = 86.0;
/// Tooltips are wider than labels but still one line.
const MAX_TOOLTIP: usize = 120;
const PILL_HEIGHT: f32 = 22.0;
const PILL_PAD: f32 = 9.0;
const PILL_GAP: f32 = 6.0;
const PILL_FONT: f32 = 10.0;
const PILL_ICON: f32 = 12.0;
/// A bottom right pill's distances from the banner's edges.
const PILL_LOW: f32 = 4.0;
const PILL_LOW_SIDE: f32 = 16.0;
/// Over the row of icons under the name.
#[cfg(x86_desktop)]
const UNDER_TOP: f32 = 8.0;
const SWATCH: f32 = 10.0;
/// Action row squares, Discord's small secondary icon buttons.
const SQUARE: f32 = 32.0;
const SQUARE_ICON: f32 = 16.0;
const SQUARE_RADIUS: f32 = 8.0;
/// Between two buttons of the row.
const SQUARE_GAP: f32 = 8.0;
/// `MouseDownEvent::button`'s byte and its values.
pub const MOUSE_BUTTON: usize = 0x10;
pub const MOUSE_LEFT: u8 = 2;
const MOUSE_RIGHT: u8 = 3;

/// The kinds this build draws or fires.
const SECTIONS: &str = "sections";
const TABS: &str = "tabs";
const BUTTONS: &str = "buttons";
const NICKNAME_ICONS: &str = "nickname-icons";
pub const PRESSED: &str = "pressed";
/// Before the ids of the menus of these buttons, for [`row_pressed`].
pub const MENU_ID: &str = "profile:";
const MAX_MENU_ROWS: usize = 24;
/// Rows of the More menu.
const OVERFLOW_ROWS: &str = "overflow-rows";
/// A line under each mutual server, see `mutual_rows`.
pub const SERVER_ROWS: &str = "server-rows";
/// Kinds of the contract this build has not hooked.
const UNHOOKED_KINDS: [&str; 2] = ["badge-tooltip", "badge-shown"];

static ORIGINAL: OnceLock<RenderFn> = OnceLock::new();
/// Which argument after `out` is `&ProfileView`, from 0.
static THIS_ARG: AtomicUsize = AtomicUsize::new(usize::MAX);
/// Where `ProfileView` keeps the shown user's id.
static USER_FIELD: AtomicIsize = AtomicIsize::new(0);
/// Where `ProfileView` keeps which profile it draws.
static VIEW_FIELD: AtomicIsize = AtomicIsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);
/// The last profile drawn, 0 before any.
static SHOWN: AtomicU64 = AtomicU64::new(0);
/// The channel on screen when the cached additions were asked for. Plugins
/// answer for the place they are in (a Roles button only inside a server), so
/// a profile opened in a DM must not keep its answer in a server.
static PLACE: AtomicU64 = AtomicU64::new(0);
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
static CHIP_VTBL: RcFnVtbl = RcFnVtbl::zst(chip_press as *const c_void);
#[cfg(x86_desktop)]
static CHIP_MOVE_VTBL: RcFnVtbl = RcFnVtbl::zst(chip_move as *const c_void);
static ROLE_CHIP_VTBL: RcFnVtbl = RcFnVtbl::zst(role_chip_press as *const c_void);
/// The builder of the action row's More button, when its calls are hooked.
static MORE: OnceLock<MoreFn> = OnceLock::new();
/// The banner builder's call, when hooked.
static BANNER: OnceLock<BannerFn> = OnceLock::new();
/// The name block's builder call, when hooked, and where its profile argument
/// keeps the user's id.
static IDENTITY: OnceLock<(BannerFn, usize)> = OnceLock::new();
/// Where `ProfileView` keeps which card it is, or -1 when not located.
static VARIANT_FIELD: AtomicIsize = AtomicIsize::new(-1);
/// The last card variant logged, so a new one is logged once.
static LOGGED_VARIANT: AtomicIsize = AtomicIsize::new(-1);

thread_local! {
   /// The user whose profile is rendering on this thread, 0 outside a render.
   static RENDERING: Cell<u64> = const { Cell::new(0) };
   /// Whether this render built an action row with a More button.
   static ACTION_ROW: Cell<bool> = const { Cell::new(false) };
   /// Which card the render on this thread draws, see [`Surface`].
   static CARD: Cell<Card> = const { Cell::new(Card::Unknown) };
   /// The render on this thread drew its pills in the banner.
   static IN_BANNER: Cell<bool> = const { Cell::new(false) };
}

#[expect(clippy::large_enum_variant, reason = "almost every entry is ready")]
enum Entry {
   Pending,
   Ready(Additions),
}

impl Entry {
   /// Whether it puts rows in the More menu.
   const fn in_menu(&self) -> bool {
      matches!(self, Self::Ready(additions) if !additions.overflow.is_empty())
   }
}

/// What every plugin adds to one user's profile.
#[derive(Clone, Default)]
struct Additions {
   /// Beside the display name, where that can be hooked.
   icons:   Vec<RenderedAccessory>,
   /// Rows of pieces: each section's heading, then its lines.
   rows:    Vec<Vec<Piece>>,
   /// The cards a row's piece shows on, by row and place in it, where it does
   /// not show on all.
   limits:  Vec<(usize, usize, Vec<Card>)>,
   buttons: Vec<Button>,
   /// Pills over the banner's corner.
   pills:   Vec<Chip>,
   /// Squares in the action row after Discord's More button.
   actions: Vec<Chip>,
   /// Small squares after the role pills.
   roles:   Vec<Chip>,
   /// Bare icons in a row under the name.
   under:   Vec<Chip>,
   /// The full profile's own tab, see `profile_tabs`.
   tab:     Option<Arc<ListTab>>,
   /// Rows of the More menu.
   overflow: Vec<OverflowRow>,
   /// Cards as wide as the profile's, under the buttons.
   cards:   Vec<WideCard>,
}

/// A card of a title and round pictures, or a note where it has none.
#[derive(Clone, Debug)]
struct WideCard {
   title:    String,
   pictures: Vec<String>,
   /// Over the last picture, which is dimmed.
   more:     Option<String>,
   note:     Option<String>,
   disabled: bool,
   /// The press table slot id its listener carries.
   action:   u64,
}

impl WideCard {
   /// The most pictures one shows.
   const PICTURES: usize = 8;

   fn new(answer: &ButtonAnswer, action: u64) -> Self {
      let short = |text: &String| plain(text).chars().take(MAX_LABEL).collect::<String>();
      let pictures = answer
         .images
         .iter()
         .filter(|url| url.starts_with("https://"))
         .take(Self::PICTURES)
         .cloned()
         .collect::<Vec<_>>();
      Self {
         title: short(&answer.label),
         more: answer.more.as_ref().filter(|_| !pictures.is_empty()).map(short),
         note: answer.note.as_ref().filter(|_| pictures.is_empty()).map(short),
         pictures,
         disabled: answer.disabled,
         action,
      }
   }

   fn same(&self, other: &Self) -> bool {
      self.title == other.title
         && self.pictures == other.pictures
         && self.more == other.more
         && self.note == other.note
         && self.disabled == other.disabled
   }
}

/// A row in the More menu.
#[derive(Clone, Debug)]
pub struct OverflowRow {
   pub label:  String,
   pub danger: bool,
   /// As [`crate::menus::Row::icon`].
   pub icon:   Option<String>,
   /// As [`crate::menus::Row::color`].
   pub color:  Option<u32>,
   /// The press table slot id the row's id carries.
   pub press:  u64,
}

/// A tab of rows in the full profile.
#[derive(Debug, PartialEq, Eq)]
pub struct ListTab {
   pub title: String,
   /// Shown without any items.
   pub empty: String,
   pub items: Vec<TabItem>,
}

impl Additions {
   /// Whether nothing goes on the card itself. The icons beside the name are
   /// drawn apart from it, by [`name_icons`], and so are the full profile's tab
   /// and the More menu's rows.
   const fn is_empty(&self) -> bool {
      self.rows.is_empty() && self.buttons.is_empty() && self.pills.is_empty() && self.actions.is_empty()
         && self.roles.is_empty() && self.under.is_empty() && self.cards.is_empty()
   }

   /// Whether both draw the same. Buttons compare by label alone, since each
   /// gathering gives them new press ids.
   fn same(&self, other: &Self) -> bool {
      self.icons == other.icons
         && self.rows.len() == other.rows.len()
         && self.limits == other.limits
         && self.rows.iter().zip(&other.rows).all(|(a, b)| {
            a.len() == b.len()
               && a
                  .iter()
                  .zip(b)
                  .all(|(a, b)| a.text == b.text && a.slant == b.slant && a.color == b.color && a.theme == b.theme && a.icons == b.icons)
         })
         && self.buttons.len() == other.buttons.len()
         && self
            .buttons
            .iter()
            .zip(&other.buttons)
            .all(|(a, b)| a.label == b.label && a.tab == b.tab)
         && Chip::same_list(&self.pills, &other.pills)
         && Chip::same_list(&self.actions, &other.actions)
         && Chip::same_list(&self.roles, &other.roles)
         && Chip::same_list(&self.under, &other.under)
         && self.tab == other.tab
         && self.cards.len() == other.cards.len()
         && self.cards.iter().zip(&other.cards).all(|(a, b)| a.same(b))
         && self.overflow.len() == other.overflow.len()
         && self
            .overflow
            .iter()
            .zip(&other.overflow)
            .all(|(a, b)| {
               a.label == b.label && a.danger == b.danger && a.icon == b.icon && a.color == b.color
            })
   }
}

/// A banner pill or an action row square.
#[derive(Clone)]
struct Chip {
   label:  String,
   icon:   Option<&'static str>,
   /// 0xRRGGBB.
   swatch: Option<u32>,
   /// The pill sits in the banner's left corner.
   left:   bool,
   /// The pill sits in the banner's bottom right corner.
   low:    bool,
   /// How large an icon under the name is, and how far from the next, in
   /// pixels.
   size:   f32,
   gap:    f32,
   /// The press table slot id the chip's listener carries.
   action: u64,
   /// Shown above the chip on hover.
   tooltip: Option<String>,
   /// The tooltip of an icon under the name, where it has pictures.
   tip: Option<Arc<Tip>>,
   /// Discord's own picture on a dark and a light theme.
   picture: Option<[&'static str; 2]>,
   /// The cards a pill shows on, all when `None`.
   cards: Option<Vec<Card>>,
   slant: gpui::Slant,
}

impl Chip {
   fn same_list(a: &[Self], b: &[Self]) -> bool {
      a.len() == b.len()
         && a.iter().zip(b).all(|(a, b)| {
            a.label == b.label
               && a.icon == b.icon
               && a.swatch == b.swatch
               && a.left == b.left
               && a.low == b.low
               && a.size.to_bits() == b.size.to_bits()
               && a.gap.to_bits() == b.gap.to_bits()
               && a.tooltip == b.tooltip
               && a.tip == b.tip
               && a.picture == b.picture
               && a.cards == b.cards
               && a.slant == b.slant
         })
   }

   fn shows_on(&self, card: Card) -> bool {
      self.cards.as_ref().is_none_or(|cards| cards.contains(&card))
   }
}

/// Which profile card a render draws, from `ProfileView`'s variant byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Card {
   Popout,
   Modal,
   Sidebar,
   Unknown,
}

impl Card {
   const fn from_variant(variant: u8) -> Self {
      match variant {
         0 => Self::Popout,
         1 => Self::Modal,
         2 => Self::Sidebar,
         _ => Self::Unknown,
      }
   }

   fn list(names: &[String]) -> Vec<Self> {
      names.iter().filter_map(|name| Self::parse(name)).collect()
   }

   fn parse(name: &str) -> Option<Self> {
      match name {
         "popout" => Some(Self::Popout),
         "modal" => Some(Self::Modal),
         "sidebar" => Some(Self::Sidebar),
         _ => None,
      }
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
   /// Fires `pressed` with `what: "overflow"`.
   Overflow { id: String, user: u64 },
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
   VIEW_FIELD.store(found.view, Ordering::Release);
   // SAFETY: runs before Discord's threads, and the detour has the render's
   // ABI.
   if let Some(original) = unsafe {
      crate::hook_sret::<RenderFn>(image, found.render, render as *const () as usize, "profile")
   } {
      let _ = ORIGINAL.set(original);
      HOOKED.store(true, Ordering::Release);
      log::info!(
         "profile: hooked @ {:#x}, self is argument {}, user id at self+{:#x}, view at self+{:#x}",
         found.render,
         found.this,
         found.user,
         found.view
      );
      install_actions(image, ix);
      install_banner(image, ix);
      #[cfg(x86_desktop)]
      install_identity(image, ix);
   }
   crate::hover_bar::install_tooltips(ix);
   crate::popout::install(ix);
   crate::role_rows::install(image, ix);
   #[cfg(all(windows, x86_desktop))]
   {
      crate::profile_tabs::install(image, ix);
      crate::mutual_rows::install(image, ix);
   }
}

/// Hooks the body's banner build, so pills sit on the banner itself in
/// every card, and reads which card each render draws.
fn install_banner(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("profile::banner", || {
      phoenix_sigs::locate::profile::banner(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile: banner: {err}, pills float over the card");
         return;
      },
   };
   VARIANT_FIELD.store(found.variant, Ordering::Release);
   if !crate::modal::can_listen() || gpui::layout().is_none() {
      return;
   }
   // SAFETY: runs before Discord's threads, and the detour has the call's
   // ABI.
   if let Some(original) = unsafe {
      crate::hook_call::<BannerFn>(image, found.site, banner as *const () as usize, "profile banner")
   } {
      let _ = BANNER.set(original);
      log::info!(
         "profile: banner {:#x} hooked at {:#x}, card variant at self+{:#x}",
         found.builder,
         found.site,
         found.variant
      );
   }
}

/// Hooks the action row's calls that build its More button, so `place:
/// "actions"` buttons go in front of it.
fn install_actions(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !crate::modal::can_listen() {
      log::warn!("profile: no mouse listeners, action row buttons draw as pills");
      return;
   }
   let found = match crate::located::get("profile::more", || {
      phoenix_sigs::locate::profile::actions(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile: action row: {err}");
         return;
      },
   };
   for &site in &found.sites {
      // SAFETY: runs before Discord's threads, and the detour has the
      // builder's ABI.
      if let Some(original) = unsafe {
         crate::hook_call::<MoreFn>(image, site, more_button as *const () as usize, "profile actions")
      } {
         let _ = MORE.set(original);
      }
   }
   log::info!(
      "profile: action row's More button {:#x} hooked at {:#x?}",
      found.more,
      found.sites
   );
}

/// Runs a `profile` operation. Never fires listeners: a JS caller holds the
/// engine.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.op {
      "refresh" => {
         if !draws() {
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
      "places" => {
         let mut places = vec!["row", "banner", "actions", "roles"];
         if under_name() {
            places.push("name");
         }
         serde_json::to_string(&places).map_err(|_| SurfaceError::Failed)
      },
      #[cfg(x86_desktop)]
      "show-badge-tier" => crate::badge_window::call(call.args),
      #[cfg(not(x86_desktop))]
      "show-badge-tier" => Err(unhooked(Surface::Profile, call.op)),
      "popout" => crate::popout::call(call.args),
      "menu" => open_menu(call.plugin, call.args),
      op @ ("picture" | "read-picture" | "forget-picture") => {
         if !crate::badges::hooked() {
            return Err(unhooked(Surface::Profile, op));
         }
         crate::pictures::call(op, call.args)
      },
      "details" => crate::role_details::call(call.args),
      _ => Err(SurfaceError::Invalid),
   }
}

#[derive(Deserialize)]
struct MenuArgs {
   rows: Vec<crate::server_button::Row>,
}

/// The pill or square last pressed, and where.
struct Asked {
   button: String,
   user:   u64,
   at:     (f32, f32),
}

static ASKED: Mutex<Option<Asked>> = Mutex::new(None);

/// Runs the `menu` operation for `plugin`: its menu where a pill or square was
/// last pressed, or new rows for the one already open.
fn open_menu(plugin: &str, args: &str) -> Result<String, SurfaceError> {
   let mut args = serde_json::from_str::<MenuArgs>(args).map_err(|_| SurfaceError::Invalid)?;
   if !crate::popout::ready() {
      return Err(unhooked(Surface::Profile, "menu"));
   }
   args.rows.truncate(MAX_MENU_ROWS);
   if args.rows.is_empty() {
      return Err(SurfaceError::Invalid);
   }
   let (at, id) = ASKED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .map(|asked| (asked.at, menu_id(asked.user, &asked.button)))
      .ok_or(SurfaceError::Invalid)?;
   crate::popout::open_rows(at, plugin, &id, args.rows);
   Ok("null".to_owned())
}

fn menu_id(user: u64, button: &str) -> String {
   format!("{MENU_ID}{user}:{button}")
}

/// Tells `plugin` a row of its menu `id` was pressed. False when the menu is
/// not a profile button's.
pub fn row_pressed(plugin: &str, id: &str, row: &str) -> bool {
   let Some((user, button)) = id.strip_prefix(MENU_ID).and_then(|id| id.split_once(':')) else {
      return false;
   };
   let payload = serde_json::json!({
      "what": "menu", "id": button, "user": user, "row": row, "mouse": "left",
   })
   .to_string();
   let plugin = plugin.to_owned();
   std::thread::spawn(move || {
      for listener in surfaces::of(Surface::Profile, PRESSED) {
         if listener.plugin == plugin {
            surfaces::fire_event(&listener, &payload);
         }
      }
   });
   true
}

/// Takes a listener for a kind this build draws, refusing the rest.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   let kind = listener.kind.as_str();
   #[cfg(x86_desktop)]
   if kind == crate::badge_window::SHOWN {
      return crate::badge_window::listened();
   }
   if UNHOOKED_KINDS.contains(&kind) {
      return Err(unhooked(Surface::Profile, kind));
   }
   if kind == SERVER_ROWS {
      #[cfg(all(windows, x86_desktop))]
      if crate::mutual_rows::hooked() {
         crate::mutual_rows::stale(None);
         invalidate();
         return Ok(());
      }
      return Err(unhooked(Surface::Profile, kind));
   }
   if ![SECTIONS, TABS, BUTTONS, NICKNAME_ICONS, OVERFLOW_ROWS, PRESSED].contains(&kind) {
      return Err(SurfaceError::Invalid);
   }
   let card = HOOKED.load(Ordering::Acquire);
   let menu = crate::context_menu::profile::hooked();
   let hooked = match kind {
      OVERFLOW_ROWS => menu,
      PRESSED => card || menu || badges_reported(),
      _ => card,
   };
   if !hooked || (kind == PRESSED && !badges_reported() && names_badges(&listener.options)) {
      return Err(unhooked(Surface::Profile, kind));
   }
   if kind != PRESSED {
      if wants_banner(&listener.options) && !READS_BANNER.swap(true, Ordering::AcqRel) {
         crate::mana_theme::request_apply();
      }
      let _ = worker();
      clear_cache();
   } else if badges_reported() {
      // Badges drawn while nobody listened are not watched.
      invalidate();
   }
   Ok(())
}

pub fn unlistened(listener: &SurfaceListener) {
   #[cfg(x86_desktop)]
   if listener.kind == crate::badge_window::SHOWN {
      return crate::badge_window::unlistened();
   }
   #[cfg(all(windows, x86_desktop))]
   if listener.kind == SERVER_ROWS {
      crate::mutual_rows::stale(None);
      invalidate();
      return;
   }
   if listener.kind == BUTTONS {
      follow_banner();
   }
   if listener.kind != PRESSED && draws() {
      clear_cache();
   }
}

/// Asks the plugins again for `user`, or for every user.
pub fn redecorate(user: Option<u64>) {
   if !draws() {
      return;
   }
   #[cfg(all(windows, x86_desktop))]
   if crate::surfaces::any(Surface::Profile, SERVER_ROWS) {
      crate::mutual_rows::stale(user);
      invalidate();
   }
   if active() {
      let _ = worker();
   }
   match user {
      // The old answer stays up until the new one is in, so nothing blinks.
      Some(user) => {
         let known = CACHE.read().is_ok_and(|cache| cache.contains_key(user));
         if known && worker().is_none_or(|tx| tx.send(user).is_err()) {
            if let Ok(mut cache) = CACHE.write() {
               cache.remove(user);
            }
            invalidate();
         }
      },
      None => clear_cache(),
   }
}

/// Whether presses on badges are reported on this build.
#[cfg(x86_desktop)]
fn badges_reported() -> bool {
   crate::profile_badges::hooked()
}

#[cfg(not(x86_desktop))]
const fn badges_reported() -> bool {
   false
}

/// Whether `options` names badges to take the presses of.
fn names_badges(options: &str) -> bool {
   serde_json::from_str::<serde_json::Value>(options).is_ok_and(|options| {
      options["badges"]
         .as_array()
         .is_some_and(|badges| !badges.is_empty())
   })
}

/// Whether the profile card is hooked, which tells the cards apart.
pub fn hooked() -> bool {
   HOOKED.load(Ordering::Acquire)
}

/// Whether this build draws anything of the plugins' on a profile.
fn draws() -> bool {
   HOOKED.load(Ordering::Acquire) || crate::context_menu::profile::hooked()
}

/// Whether a profile of `user` may be on screen, which only the card's own
/// render tells.
fn maybe_shown(user: Option<u64>) -> bool {
   if !HOOKED.load(Ordering::Acquire) {
      return true;
   }
   shown().is_some_and(|shown| user.is_none_or(|user| user == shown))
}

/// Whether a plugin adds anything to profiles.
fn active() -> bool {
   [SECTIONS, TABS, BUTTONS, NICKNAME_ICONS, OVERFLOW_ROWS]
      .iter()
      .any(|kind| surfaces::any(Surface::Profile, kind))
      || phoenix_runtime::wasm_decorates(Decoration::ProfileSection)
}

fn clear_cache() {
   // As in `store`, the More menu may be open without the card.
   let mut menu = false;
   if let Ok(mut cache) = CACHE.write() {
      GENERATION.fetch_add(1, Ordering::AcqRel);
      menu = cache.values().any(Entry::in_menu);
      cache.clear();
   }
   if menu || maybe_shown(None) {
      invalidate();
   }
}

/// Drops every cached answer when the channel on screen changed since they
/// were asked for.
fn follow_place() {
   #[cfg(any(x86_desktop, arm64_desktop))]
   let place = crate::composer::input::drawn_channel().unwrap_or(0);
   #[cfg(not(any(x86_desktop, arm64_desktop)))]
   let place = 0_u64;
   if PLACE.swap(place, Ordering::AcqRel) != place {
      clear_cache();
   }
}

pub fn shown() -> Option<u64> {
   let user = SHOWN.load(Ordering::Acquire);
   (user != 0).then_some(user)
}

pub fn invalidate() {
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
   args.user.map_or(Ok(None), |user| user.id().map(Some).ok_or(SurfaceError::Invalid))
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
   /// Rows, which make it one of the full profile's own tabs.
   #[serde(default)]
   items: Option<Vec<TabItem>>,
   /// Shown when `items` is empty.
   #[serde(default)]
   empty: String,
}

/// A row of a plugin's own tab.
#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct TabItem {
   pub id:       String,
   pub title:    String,
   #[serde(default)]
   pub subtitle: String,
   /// An image's URL, drawn round.
   #[serde(default)]
   pub icon:     Option<String>,
}

#[derive(Deserialize)]
struct OverflowAnswer {
   id:     String,
   label:  String,
   #[serde(default)]
   danger: bool,
   #[serde(default)]
   icon:   Option<String>,
   #[serde(default)]
   color:  Option<u32>,
}

#[derive(Deserialize)]
struct ButtonAnswer {
   id:     String,
   label:  String,
   /// `"row"` (the default), `"banner"`, `"actions"`, `"roles"`, `"name"` or
   /// `"card"`.
   #[serde(default)]
   place:  Option<String>,
   /// SVG source, a URL or a Mana icon name, drawn before the label.
   #[serde(default)]
   icon:   Option<String>,
   /// 0xRRGGBB, a round colour swatch drawn before the label.
   #[serde(default)]
   swatch: Option<u32>,
   /// `"left"`, `"right"` (the default) or `"bottom-right"`: the banner corner
   /// a pill sits in.
   #[serde(default)]
   corner: Option<String>,
   /// Pixels, for an icon under the name.
   #[serde(default)]
   size: Option<u16>,
   #[serde(default)]
   gap: Option<u16>,
   /// Shown above a pill or square on hover.
   #[serde(default)]
   tooltip: Option<String>,
   /// The tooltip of an icon under the name, with these pictures after it:
   /// `"verified"` or SVG source.
   #[serde(default)]
   tooltip_text: Option<String>,
   #[serde(default)]
   tooltip_icons: Vec<String>,
   /// A picture of Discord's own to draw in its colors under the name, in
   /// place of `icon`, and the one for a light theme.
   #[serde(default)]
   picture: Option<String>,
   #[serde(default)]
   picture_light: Option<String>,
   /// `"popout"`, `"modal"` and/or `"sidebar"`: the cards a pill shows on,
   /// all when absent.
   #[serde(default)]
   surfaces: Option<Vec<String>>,
   /// Slants a pill's label.
   #[serde(default)]
   italic: bool,
   /// How many percent as opaque a pill is, all when absent.
   #[serde(default)]
   opacity: Option<u8>,
   /// A `"card"`'s round pictures, what goes over the last one, its words
   /// without any, and whether it takes no press.
   #[serde(default)]
   images: Vec<String>,
   #[serde(default)]
   more: Option<String>,
   #[serde(default)]
   note: Option<String>,
   #[serde(default)]
   disabled: bool,
}

#[derive(Deserialize)]
struct NicknameIcon {
   icon:    String,
   #[serde(default)]
   tooltip: Option<String>,
   /// 0xRRGGBB, else the icon takes the row's muted colour.
   #[serde(default)]
   color:   Option<u32>,
   /// Draws the tooltip as Discord's filled tag where there is no icon.
   #[serde(default)]
   tag:     bool,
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
pub fn icon_spec(icon: &str) -> IconSpec {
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
   // Without a name, Discord's icons would give the puzzle piece.
   let named = !icon.icon.trim().is_empty();
   let path = named.then(|| crate::icons::path(&icon_spec(&icon.icon)));
   let drawn = path.flatten().map(|path| {
      Icon {
         frames:   std::sync::Arc::from([path]),
         frame_ms: 1000,
         color:    icon.color.map(|rgb| 0xFF00_0000 | (rgb & 0x00FF_FFFF)),
         uri:      None,
         radius:   0,
         over:     false,
         tip:      None,
      }
   });
   let text = match (&drawn, &icon.tooltip) {
      (Some(_), _) => String::new(),
      (None, Some(tooltip)) => plain(tooltip),
      (None, None) => return None,
   };
   Some(Piece {
      tag: icon.tag && drawn.is_none(),
      badge: false,
      text,
      color: None,
      theme: None,
      icons: drawn.into_iter().collect(),
      press: None,
      owner: None,
      tip: None,
      slant: gpui::Slant::default(),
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
      theme: None,
      icons: Vec::new(),
      press: None,
      tag:   false,
      badge: false,
      owner: None,
      tip:   None,
      slant: gpui::Slant::default(),
   }]
}

/// The `{user}` payload every profile filter gets.
fn payload(user: u64) -> String {
   serde_json::json!({ "user": user.to_string() }).to_string()
}

/// [`payload`] for the buttons, with the color of `user`'s banner box once
/// one was drawn.
fn buttons_payload(user: u64) -> String {
   let color = PAINTED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(&(user, PLACE.load(Ordering::Acquire)))
      .map(|painted| painted.rgb);
   color.map_or_else(
      || payload(user),
      |rgb| serde_json::json!({ "user": user.to_string(), "banner_color": rgb }).to_string(),
   )
}

/// The color Discord filled a profile's banner box with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Painted {
   rgb:     u32,
   /// [`banner_rank`] of the box it is from.
   rank:    u8,
   changes: u8,
}

impl Painted {
   /// What to keep once a box of `rank` was drawn in `rgb`, `None` for no
   /// change.
   fn next(kept: Option<Self>, rgb: u32, rank: u8) -> Option<Self> {
      let Some(kept) = kept else {
         return Some(Self {
            rgb,
            rank,
            changes: 0,
         });
      };
      // Two cards that cannot be told apart would take turns forever.
      (rank > kept.rank || (rank == kept.rank && rgb != kept.rgb))
         .then_some(kept.changes)
         .filter(|changes| *changes < MOST_CHANGES)
         .map(|changes| {
            Self {
               rgb,
               rank,
               changes: changes + 1,
            }
         })
   }
}

const MOST_CHANGES: u8 = 8;
const MOST_PAINTED: usize = 200;
/// By the profile's user and the channel it was opened over.
static PAINTED: LazyLock<Mutex<HashMap<(u64, u64), Painted>>> = LazyLock::new(Mutex::default);
static READS_BANNER: AtomicBool = AtomicBool::new(false);

/// How close the box `name` is to what fills a profile's banner, `None` for
/// another box.
const fn banner_rank(name: &[u8]) -> Option<u8> {
   match name {
      b"profile-banner-host" => Some(0),
      b"profile-banner" | b"profile-banner-modal" => Some(1),
      b"profile-banner-art" => Some(2),
      _ => None,
   }
}

/// Whether a plugin's buttons want the color of the banner box.
pub fn reads_banner() -> bool {
   READS_BANNER.load(Ordering::Acquire)
}

/// Asks for the hook that reads the banner box, or lets it go, by what the
/// button listeners ask for.
fn follow_banner() {
   let wanted = surfaces::of(Surface::Profile, BUTTONS)
      .iter()
      .any(|listener| wants_banner(&listener.options));
   if READS_BANNER.swap(wanted, Ordering::AcqRel) != wanted {
      crate::mana_theme::request_apply();
   }
}

fn wants_banner(options: &str) -> bool {
   serde_json::from_str::<serde_json::Value>(options)
      .is_ok_and(|options| options["banner_color"].as_bool() == Some(true))
}

/// Keeps the color of a profile's banner box and asks for its buttons again
/// when that changed.
///
/// # Safety
/// `div` is the live `Div` named `name` whose layout begins, on the UI thread.
pub unsafe fn banner_laid_out(name: &[u8], div: *mut u8, ids: impl FnOnce() -> Vec<u64>) {
   let Some(rank) = banner_rank(name) else {
      return;
   };
   let mut color = None;
   // SAFETY: the caller's live `Div`, only read.
   unsafe { gpui::restyle(div, |s| color = s.solid()) };
   let Some(color) = color.filter(|[_, _, _, alpha]| *alpha > 0.0) else {
      return;
   };
   let named = CACHE
      .read()
      .ok()
      .and_then(|cache| ids().into_iter().rev().find(|id| cache.contains_key(*id)));
   let Some(user) = named.or_else(shown) else {
      return;
   };
   let key = (user, PLACE.load(Ordering::Acquire));
   let mut painted = PAINTED.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(next) = Painted::next(painted.get(&key).copied(), gpui::hsla_to_rgb(color), rank)
   else {
      return;
   };
   if painted.len() >= MOST_PAINTED {
      painted.clear();
   }
   let same = painted.insert(key, next).is_some_and(|kept| kept.rgb == next.rgb);
   drop(painted);
   if !same {
      redecorate(Some(user));
   }
}

/// Every listener's answer to `kind` for `payload`, oldest listener first.
pub fn answers(kind: &str, payload: &str) -> Vec<String> {
   surfaces::of(Surface::Profile, kind)
      .iter()
      .filter_map(|listener| surfaces::fire_filter(listener, payload))
      .collect()
}

/// Whether nickname icons draw beside the display name, as Equicord's do, or
/// in a row under the card.
#[cfg_attr(
   not(x86_desktop),
   allow(clippy::missing_const_for_fn, reason = "reads a hook on x86")
)]
fn beside_name() -> bool {
   #[cfg(x86_desktop)]
   let hooked = crate::profiles::name_hooked();
   #[cfg(not(x86_desktop))]
   let hooked = false;
   hooked
}

/// The plain information plugins add to `user`'s profile: nickname icons,
/// sections and wasm decorations.
fn info_rows(additions: &mut Additions, user: u64, payload: &str) {
   let icons = answers(NICKNAME_ICONS, payload)
      .iter()
      .filter_map(|answer| parse_list::<NicknameIcon>(answer))
      .flatten()
      .filter_map(|icon| icon_piece(&icon))
      .take(MAX_ITEMS)
      .collect::<Vec<_>>();
   if !icons.is_empty() {
      if beside_name() {
         // The name's line gives its icons no colour of their own.
         let muted = crate::mana_theme::sunbird_palette().text_muted.to_argb_u32();
         additions.icons = icons
            .into_iter()
            .map(|mut piece| {
               for icon in &mut piece.icons {
                  icon.color = icon.color.or(Some(muted));
               }
               RenderedAccessory {
                  text: piece.text,
                  color: piece.color,
                  icons: piece.icons,
                  tag: piece.tag,
                  ..RenderedAccessory::default()
               }
            })
            .collect();
      } else {
         additions.rows.push(icons);
      }
   }

   for section in answers(SECTIONS, payload)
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
   for rendered in phoenix_runtime::wasm_decorate(Decoration::ProfileSection, user) {
      let row = additions.rows.len();
      additions.limits.extend(
         rendered
            .pieces
            .iter()
            .enumerate()
            .filter_map(|(at, piece)| Some((row, at, Card::list(piece.detail.cards.as_deref()?)))),
      );
      additions.rows.push(
         rendered
            .pieces
            .iter()
            .map(RenderedAccessory::piece_of)
            .collect(),
      );
   }
}

/// `rows` without the pieces `limits` keeps off `card`, nor the rows that
/// leaves empty.
fn rows_on(
   rows: &[Vec<Piece>],
   limits: &[(usize, usize, Vec<Card>)],
   card: Card,
) -> Vec<Vec<Piece>> {
   rows
      .iter()
      .enumerate()
      .map(|(row, pieces)| {
         pieces
            .iter()
            .enumerate()
            .filter(|&(at, _)| {
               limits
                  .iter()
                  .find(|limit| (limit.0, limit.1) == (row, at))
                  .is_none_or(|(_, _, cards)| cards.contains(&card))
            })
            .map(|(_, piece)| piece.clone())
            .collect::<Vec<_>>()
      })
      .filter(|row| !row.is_empty())
      .collect()
}

/// The name of a picture in Discord's own files, unless it is not one.
fn own_picture(name: &str) -> Option<&'static str> {
   let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.' | '@');
   (name.starts_with("platforms/")
      && name.strip_suffix(".svg").is_some()
      && name.len() <= MAX_TOOLTIP
      && !name.contains("..")
      && name.chars().all(plain))
   .then(|| gpui::intern_str(name))
}

/// The tooltip of `button` with its pictures, when it has any.
fn picture_tip(button: &ButtonAnswer) -> Option<Arc<Tip>> {
   let marks = button
      .tooltip_icons
      .iter()
      .take(4)
      .filter_map(|icon| {
         if icon == "verified" {
            Some(Mark::Verified)
         } else {
            crate::icons::register(icon).map(Mark::Icon)
         }
      })
      .collect::<Vec<_>>();
   let text = button.tooltip_text.as_deref().and_then(tooltip_text)?;
   (!marks.is_empty()).then(|| Arc::new(Tip { text, marks }))
}

/// `tip` as a chip shows it, when it says anything.
fn tooltip_text(tip: &str) -> Option<String> {
   let tip = tip.trim();
   (!tip.is_empty()).then(|| tip.chars().take(MAX_TOOLTIP).collect())
}

/// Asks every plugin what it adds to `user`'s profile. Blocks on them.
#[expect(clippy::too_many_lines, reason = "one arm per place a button goes")]
fn gather(user: u64) -> Additions {
   let payload = payload(user);
   let mut additions = Additions::default();

   info_rows(&mut additions, user, &payload);

   // The signed-in user's own card is also the account popout's, which lays
   // `ProfileView` out in a box the row cannot be anchored in: it spilled
   // under the popout, across the window. Their own profile gets no row of
   // buttons; banner pills and action squares float inside the card.
   let own = phoenix_runtime::account::current_user() == Some(user);
   let overflow = answers(OVERFLOW_ROWS, &payload);
   let buttons = answers(BUTTONS, &buttons_payload(user));
   let mut presses = PRESSES.lock().unwrap_or_else(PoisonError::into_inner);
   additions.overflow = overflow_list(&overflow, user, &mut presses);
   for button in buttons
      .iter()
      .filter_map(|answer| parse_list::<ButtonAnswer>(answer))
      .flatten()
      .take(MAX_ITEMS)
   {
      let place = button.place.as_deref().unwrap_or("row");
      if own && matches!(place, "row" | "card") {
         continue;
      }
      let label = plain(&button.label);
      let icon = button
         .icon
         .as_deref()
         .and_then(|icon| crate::icons::path(&icon_spec(icon)));
      let tip = picture_tip(&button);
      let dark = button.picture.as_deref().and_then(own_picture);
      let light = button.picture_light.as_deref().and_then(own_picture);
      let picture = dark.map(|dark| [dark, light.unwrap_or(dark)]);
      let action = presses.add(Press::Button {
         id: button.id.clone(),
         user,
      });
      match place {
         "card" => additions.cards.push(WideCard::new(&button, action)),
         "banner" | "actions" | "roles" | "name" => {
            let chip = Chip {
               label: label.chars().take(MAX_LABEL).collect(),
               icon,
               swatch: button.swatch.map(|rgb| rgb & 0x00FF_FFFF),
               left: button.corner.as_deref() == Some("left"),
               low: button.corner.as_deref() == Some("bottom-right"),
               size: f32::from(button.size.unwrap_or(32).clamp(1, 256)),
               gap: f32::from(button.gap.unwrap_or(4).min(64)),
               action,
               tooltip: button.tooltip.as_deref().and_then(tooltip_text),
               tip,
               picture,
               cards: button
                  .surfaces
                  .as_ref()
                  .map(|names| Card::list(names)),
               slant: gpui::Slant {
                  italic: button.italic,
                  dim:    button.opacity,
               },
            };
            if place == "name" && under_name() {
               additions.under.push(chip);
            } else if place == "banner" || place == "name" {
               additions.pills.push(chip);
            } else if place == "roles" {
               additions.roles.push(chip);
            } else {
               additions.actions.push(chip);
            }
         },
         _ => {
            additions.buttons.push(Button {
               label,
               action,
               tab: false,
            });
         },
      }
   }
   if own {
      drop(presses);
      return additions;
   }
   for mut tab in answers(TABS, &payload)
      .iter()
      .filter_map(|answer| parse_list::<Tab>(answer))
      .flatten()
      .take(MAX_ITEMS)
   {
      let label = plain(&tab.title);
      if let Some(mut items) = tab.items.take() {
         items.truncate(MAX_TAB_ITEMS);
         if tabs_hooked() {
            additions.tab.get_or_insert_with(|| {
               Arc::new(ListTab {
                  title: label,
                  empty: plain(&tab.empty),
                  items,
               })
            });
            continue;
         }
         tab.lines = item_lines(&items, &tab.empty);
      }
      let action = presses.add(line_tab(tab, &label));
      additions.buttons.push(Button {
         label,
         action,
         tab: true,
      });
   }
   drop(presses);
   additions
}

/// The More menu's rows in `answers`, those without a label left out.
fn overflow_list(answers: &[String], user: u64, presses: &mut Presses) -> Vec<OverflowRow> {
   answers
      .iter()
      .filter_map(|answer| parse_list::<OverflowAnswer>(answer))
      .flatten()
      .filter(|row| !row.label.trim().is_empty())
      .take(MAX_ITEMS)
      .map(|row| {
         OverflowRow {
            label:  clip(&row.label).to_owned(),
            danger: row.danger,
            icon:   row.icon.filter(|icon| !icon.trim().is_empty()),
            color:  row.color,
            press:  presses.add(Press::Overflow { id: row.id, user }),
         }
      })
      .collect()
}

/// What the plugins add to the More menu of `user`'s profile, asking them when
/// unknown. On GPUI's UI thread.
pub fn overflow_rows(user: u64) -> Vec<OverflowRow> {
   if !surfaces::any(Surface::Profile, OVERFLOW_ROWS) {
      return Vec::new();
   }
   follow_place();
   if CACHE.read().is_ok_and(|cache| cache.contains_key(user)) {
      return cached(user).map_or_else(Vec::new, |additions| additions.overflow);
   }
   ask(user);
   Vec::new()
}

/// Whether `press` is a More menu row's.
pub fn holds_overflow(press: u64) -> bool {
   let presses = PRESSES.lock().unwrap_or_else(PoisonError::into_inner);
   matches!(presses.get(press), Some(Press::Overflow { .. }))
}

/// Runs the More menu row `press`, when it is one's.
pub fn press(press: u64) -> bool {
   let held = PRESSES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(press);
   let Some(Press::Overflow { id, user }) = held else {
      return false;
   };
   emit_pressed("overflow", &id, user);
   true
}

/// The `dyn Fn` vtable of a click handler whose value is a press.
pub const fn press_vtable() -> *const RcFnVtbl {
   &raw const PRESS_VTBL
}

/// The press that opens `tab`'s lines in a window titled `label`.
fn line_tab(tab: Tab, label: &str) -> Press {
   Press::Tab {
      title: if label.is_empty() {
         tab.id
      } else {
         label.to_owned()
      },
      lines: tab
         .lines
         .iter()
         .take(MAX_LINES)
         .map(|text| clip(text).to_owned())
         .collect(),
   }
}

/// Whether Discord's own tab bar takes a plugin's tab of rows.
#[cfg(all(windows, x86_desktop))]
fn tabs_hooked() -> bool {
   crate::profile_tabs::hooked()
}

#[cfg(not(all(windows, x86_desktop)))]
const fn tabs_hooked() -> bool {
   false
}

/// A tab's rows as lines of text, for a window of their own.
fn item_lines(items: &[TabItem], empty: &str) -> Vec<String> {
   if items.is_empty() {
      return vec![plain(empty)];
   }
   items.iter().map(|item| plain(&item.title)).collect()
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
   // The More menu may be open on a profile the card's render never drew.
   let menu = !additions.overflow.is_empty();
   let changed = CACHE.write().is_ok_and(|mut cache| {
      if GENERATION.load(Ordering::Acquire) != generation || cache.revision(user) != Some(seen) {
         return false;
      }
      let same = matches!(cache.get(user), Some(Entry::Ready(old)) if old.same(&additions));
      // The new answer's buttons carry new press ids, so they always redraw.
      let buttons = !additions.is_empty();
      cache.insert(user, Entry::Ready(additions));
      !same || buttons
   });
   if changed {
      #[cfg(any(x86_desktop, target_os = "macos"))]
      let _ = crate::redraw::invalidate(&[crate::redraw::Target::Profiles]);
      if menu || maybe_shown(Some(user)) {
         invalidate();
      }
   }
}

/// The nickname icons to draw beside `user`'s display name, asking the plugins
/// when unknown. On GPUI's UI thread.
#[cfg(x86_desktop)]
pub fn name_icons(user: u64) -> Vec<RenderedAccessory> {
   if !active() {
      return Vec::new();
   }
   follow_place();
   if let Ok(cache) = CACHE.read()
      && let Some(entry) = cache.get(user)
   {
      return match entry {
         Entry::Ready(additions) => additions.icons.clone(),
         Entry::Pending => Vec::new(),
      };
   }
   ask(user);
   Vec::new()
}

/// What the plugins added to `user`'s card, asking them when unknown.
fn lookup(user: u64) -> Option<Additions> {
   if let Ok(cache) = CACHE.read()
      && let Some(entry) = cache.get(user)
   {
      return match entry {
         Entry::Ready(additions) if !additions.is_empty() => Some(additions.clone()),
         _ => None,
      };
   }
   ask(user);
   None
}

/// Has the plugins asked what they add for `user`, unless they already are.
fn ask(user: u64) {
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
   let user = user_of([a, b, c]).unwrap_or(0);
   RENDERING.with(|cell| cell.set(user));
   ACTION_ROW.with(|cell| cell.set(false));
   IN_BANNER.with(|cell| cell.set(false));
   CARD.with(|cell| cell.set(card_of([a, b, c])));
   // SAFETY: the trampoline runs the original with Discord's arguments.
   let returned = unsafe { original(out, a, b, c) };
   RENDERING.with(|cell| cell.set(0));
   let row = ACTION_ROW.with(Cell::take);
   let in_banner = IN_BANNER.with(Cell::take);
   let card = CARD.with(Cell::get);
   let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
      decorate(out, [a, b, c], row, in_banner, card);
   }));
   returned
}

/// The shown user's id, read from the `&ProfileView` among the render's
/// arguments.
fn user_of(args: [*mut c_void; 3]) -> Option<u64> {
   let this = args.get(THIS_ARG.load(Ordering::Acquire)).copied()?;
   if this.is_null() {
      return None;
   }
   // SAFETY: `ProfileView` keeps the shown user's id at the decoded field.
   let user = unsafe {
      this
         .cast::<u8>()
         .offset(USER_FIELD.load(Ordering::Acquire))
         .cast::<u64>()
         .read_unaligned()
   };
   (user >= MIN_SNOWFLAKE).then_some(user)
}

/// Which card the render draws, from the variant byte of `&ProfileView`.
fn card_of(args: [*mut c_void; 3]) -> Card {
   let field = VARIANT_FIELD.load(Ordering::Acquire);
   let Some(this) = args.get(THIS_ARG.load(Ordering::Acquire)).copied() else {
      return Card::Unknown;
   };
   if field < 0 || this.is_null() {
      return Card::Unknown;
   }
   // SAFETY: `ProfileView` keeps its variant byte at the located field.
   let variant = unsafe { this.cast::<u8>().offset(field).read() };
   if LOGGED_VARIANT.swap(isize::from(variant), Ordering::AcqRel) != isize::from(variant) {
      log::info!("profile: drawing card variant {variant} ({:?})", Card::from_variant(variant));
   }
   Card::from_variant(variant)
}

/// The banner builder, then the shown user's pills for this card pushed
/// into the banner's `Div`, in its top corners.
#[expect(clippy::many_single_char_names, reason = "the builder's register arguments, passed on untouched")]
unsafe extern "C" fn banner(
   out: *mut u8,
   a: *mut u8,
   b: *mut u8,
   c: *mut u8,
   d: *mut u8,
   e: *mut u8,
   f: *mut u8,
   g: *mut u8,
) -> *mut u8 {
   // The call is hooked just before `BANNER` is set, all before Discord runs.
   let original = *BANNER.wait();
   // SAFETY: the original with Discord's own arguments.
   let returned = unsafe { original(out, a, b, c, d, e, f, g) };
   let _ = std::panic::catch_unwind(|| {
      let user = RENDERING.with(Cell::get);
      if user == 0 || out.is_null() || !active() {
         return;
      }
      let Some(size) = gpui::layout().map(|layout| layout.div.size) else {
         return;
      };
      let Some(additions) = cached(user) else {
         return;
      };
      let card = CARD.with(Cell::get);
      let pills = additions
         .pills
         .iter()
         .filter(|chip| chip.shows_on(card))
         .cloned()
         .collect::<Vec<_>>();
      IN_BANNER.with(|cell| cell.set(true));
      if pills.is_empty() || size > std::mem::size_of::<gpui::RawDiv>() {
         return;
      }
      let mut div = gpui::RawDiv::zeroed();
      // SAFETY: `out` holds the banner's `Div`, `size` bytes, which moves out
      // here and back, with the pills pushed, below.
      unsafe { std::ptr::copy_nonoverlapping(out, div.as_mut_ptr(), size) };
      for corner in corners(user, &pills, card, true) {
         div = gpui::push_div(div, corner);
      }
      // SAFETY: as above.
      unsafe { std::ptr::copy_nonoverlapping(div.as_mut_ptr(), out, size) };
   });
   returned
}

/// Whether icons can go under the name.
pub fn under_name() -> bool {
   IDENTITY.get().is_some()
}

/// Hooks the call that builds a card's name, handle and badges, so
/// `place: "name"` buttons go under them.
#[cfg(x86_desktop)]
fn install_identity(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !crate::modal::can_listen() || gpui::layout().is_none() {
      return;
   }
   let found = match crate::located::PROFILE_IDENTITY.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile: identity: {err}, icons under the name draw on the banner");
         return;
      },
   };
   // SAFETY: runs before Discord's threads, and the locator checked that the
   // builder takes no more arguments than the detour passes on.
   if let Some(original) = unsafe {
      crate::hook_call::<BannerFn>(image, found.site, identity as *const () as usize, "profile identity")
   } {
      let _ = IDENTITY.set((original, found.user_offset));
      log::info!("profile: name block hooked at {:#x}", found.site);
   }
}

/// The name block's builder, then the shown user's icons in a row under it.
#[cfg(x86_desktop)]
#[expect(clippy::many_single_char_names, reason = "the builder's register arguments, passed on untouched")]
unsafe extern "C" fn identity(
   out: *mut u8,
   a: *mut u8,
   b: *mut u8,
   c: *mut u8,
   d: *mut u8,
   e: *mut u8,
   f: *mut u8,
   g: *mut u8,
) -> *mut u8 {
   // The call is hooked just before `IDENTITY` is set, all before Discord runs.
   let (original, user_offset) = *IDENTITY.wait();
   let user = if a.is_null() {
      0
   } else {
      // SAFETY: the profile keeps its user's id at the located field.
      unsafe { a.add(user_offset).cast::<u64>().read_unaligned() }
   };
   // SAFETY: the original with Discord's own arguments.
   let returned = unsafe { original(out, a, b, c, d, e, f, g) };
   let _ = std::panic::catch_unwind(|| {
      if user < MIN_SNOWFLAKE || out.is_null() || !active() {
         return;
      }
      let Some(size) = gpui::layout().map(|layout| layout.div.size) else {
         return;
      };
      let Some(additions) = cached(user) else {
         return;
      };
      let card = if RENDERING.with(Cell::get) == user {
         CARD.with(Cell::get)
      } else {
         Card::Unknown
      };
      let icons = additions
         .under
         .iter()
         .filter(|chip| chip.shows_on(card))
         .collect::<Vec<_>>();
      if size > std::mem::size_of::<gpui::RawDiv>() {
         return;
      }
      let Some(row) = icon_row(user, &icons) else {
         return;
      };
      let mut div = gpui::RawDiv::zeroed();
      // SAFETY: `out` holds the block's `Div`, `size` bytes, which moves out
      // here and back, with the row pushed, below.
      unsafe { std::ptr::copy_nonoverlapping(out, div.as_mut_ptr(), size) };
      let mut div = if gpui::is_column(&mut div) {
         gpui::push_div(div, row)
      } else if let Some(mut column) = gpui::v_stack(0.0) {
         gpui::style_div(&mut column, |s| s.length(s.at.min_size[0], gpui::gpui_px(0.0)));
         gpui::push_div(gpui::push_div(column, div), row)
      } else {
         div
      };
      // SAFETY: as above.
      unsafe { std::ptr::copy_nonoverlapping(div.as_mut_ptr(), out, size) };
   });
   returned
}

/// The bare icons under the name, as far apart as the first one asks.
#[cfg(x86_desktop)]
fn icon_row(user: u64, icons: &[&Chip]) -> Option<gpui::RawDiv> {
   let mut row = gpui::h_wrap(icons.first()?.gap)?;
   gpui::style_div(&mut row, |s| s.length(s.at.margin[0], gpui::zoomed(UNDER_TOP)));
   let color = crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().text, None);
   for (index, chip) in icons.iter().enumerate() {
      let mut cell = gpui::h_row(0.0, false)?;
      let side = gpui::zoomed(chip.size);
      if let Some(mut picture) = chip.picture.and_then(|[dark, on_light]| {
         // Light text is on a dark theme.
         let path = if color[2] < 0.5 { on_light } else { dark };
         gpui::image_sized(path, side, side, gpui::gpui_px(0.0))
      }) {
         gpui::push_any(&mut cell, &mut picture);
      } else if let Some(path) = chip.icon {
         if let Some(mut icon) = gpui::svg_any(path, gpui::zoomed(chip.size), color) {
            gpui::push_any(&mut cell, &mut icon);
         }
      } else if let Some(text) = text_div(&chip.label, 12.0, 500.0, color) {
         cell = gpui::push_div(cell, text);
      }
      gpui::pointing(&mut cell);
      let Some(action) = usize::try_from(chip.action).ok().filter(|action| *action != 0) else {
         continue;
      };
      crate::modal::listen_mouse_down(&mut cell, std::ptr::without_provenance_mut(action), &CHIP_VTBL);
      let id = format!("sunbird-name-icon-{user}-{index}");
      let own_tip = chip.tip.is_some()
         && crate::popout::moves().is_some_and(|moves| {
            let data = std::ptr::without_provenance_mut(action);
            crate::modal::listen_mouse_move_as(&mut cell, moves, data, &CHIP_MOVE_VTBL)
         });
      let made = if own_tip {
         gpui::div_any(cell)
      } else {
         chip_element(cell, &id, chip)
      };
      if let Some(mut any) = made {
         gpui::push_any(&mut row, &mut any);
      }
   }
   Some(row)
}

/// The user whose profile is rendering, or the one on screen, 0 for none.
#[cfg(all(windows, x86_desktop))]
pub fn on_screen() -> u64 {
   match RENDERING.with(Cell::get) {
      0 => SHOWN.load(Ordering::Acquire),
      user => user,
   }
}

/// The plugins' own tab for `user`, when already known.
#[cfg(all(windows, x86_desktop))]
pub fn list_tab(user: u64) -> Option<Arc<ListTab>> {
   match CACHE.read().ok()?.get(user)? {
      Entry::Ready(additions) => additions.tab.clone(),
      Entry::Pending => None,
   }
}

/// What the plugins added for `user`, when already known, without asking.
fn cached(user: u64) -> Option<Additions> {
   match CACHE.read().ok()?.get(user)? {
      Entry::Ready(additions) => Some(additions.clone()),
      Entry::Pending => None,
   }
}

/// The action row's More button, with the shown user's action squares in front
/// of it.
#[expect(clippy::many_single_char_names, reason = "the builder's register arguments, passed on untouched")]
unsafe extern "C" fn more_button(
   out: *mut RawAnyElement,
   a: *mut u8,
   b: *mut u8,
   c: *mut u8,
   d: *mut u8,
   e: *mut u8,
   f: *mut u8,
   g: *mut u8,
) -> *mut RawAnyElement {
   // The call is hooked just before `MORE` is set, all before Discord runs.
   let original = *MORE.wait();
   // SAFETY: the original with Discord's own arguments.
   let returned = unsafe { original(out, a, b, c, d, e, f, g) };
   let _ = std::panic::catch_unwind(|| {
      let user = RENDERING.with(Cell::get);
      // An element's first word is a pointer, so 0 is no button.
      // SAFETY: the original filled what `out` points to.
      if user == 0 || out.is_null() || unsafe { out.cast::<usize>().read_unaligned() } == 0 {
         return;
      }
      ACTION_ROW.with(|cell| cell.set(true));
      let card = CARD.with(Cell::get);
      let Some(additions) = cached(user).filter(|_| active()) else {
         return;
      };
      let squares = additions
         .actions
         .iter()
         .filter(|chip| chip.shows_on(card))
         .enumerate()
         .filter_map(|(index, chip)| {
            let id = format!("sunbird-action-{user}-{index}");
            chip_element(square(user, index, chip)?, &id, chip)
         })
         .collect::<Vec<_>>();
      let Some(mut row) = gpui::h_row(SQUARE_GAP, false).filter(|_| !squares.is_empty()) else {
         return;
      };
      gpui::style_div(&mut row, |s| s.float(s.at.flex_shrink, 0.0));
      for mut square in squares {
         gpui::push_any(&mut row, &mut square);
      }
      // SAFETY: takes the button out of `out`; it or the row holding it goes
      // back before returning.
      let mut more = unsafe { std::ptr::read(out) };
      if gpui::push_any(&mut row, &mut more) {
         gpui::write_any(row, out);
      } else {
         // SAFETY: puts the button back where it was taken from.
         unsafe { std::ptr::write(out, more) };
      }
   });
   returned
}

/// Draws the plugins' additions under the profile `out` holds.
fn decorate(
   out: *mut RawAnyElement,
   args: [*mut c_void; 3],
   action_row: bool,
   in_banner: bool,
   card: Card,
) {
   let Some(user) = user_of(args) else {
      return;
   };
   SHOWN.store(user, Ordering::Release);
   // An element's first word is a pointer, so 0 is no element.
   // SAFETY: the original filled what `out` points to.
   let mut drawn = unsafe { out.cast::<usize>().read_unaligned() } != 0;
   if drawn && card == Card::Popout {
      floor_card(out);
   }
   if !active() {
      return;
   }
   follow_place();
   let Some(additions) = lookup(user) else {
      return;
   };
   if !full_profile(args)
      && let Some(panel) = panel(user, &additions, card)
   {
      drawn |= wrap_with_panel(out, drawn, panel, card);
   }
   // Without an action row to hold them, action squares float as pills.
   let mut pills = if in_banner {
      Vec::new()
   } else {
      additions.pills.into_iter().filter(|chip| chip.shows_on(card)).collect()
   };
   if !action_row {
      pills.extend(additions.actions.into_iter().filter(|chip| chip.shows_on(card)));
   }
   if !pills.is_empty() && drawn {
      wrap_with_pills(out, user, &pills, card);
   }
}

/// Whether the render draws the full profile. Its card is the modal itself,
/// sized by it, with Discord's own sections (Member Since, Friends Since,
/// mutuals) inside: a panel under the card lands outside the modal, over the
/// chat.
fn full_profile(args: [*mut c_void; 3]) -> bool {
   let Some(this) = args.get(THIS_ARG.load(Ordering::Acquire)).copied() else {
      return false;
   };
   if this.is_null() {
      return false;
   }
   // SAFETY: `ProfileView` keeps which profile it draws in the decoded byte.
   let view = unsafe {
      this
         .cast::<u8>()
         .offset(VIEW_FIELD.load(Ordering::Acquire))
         .read()
   };
   view == phoenix_sigs::locate::profile::FULL_PROFILE
}

/// Puts `panel` under the element `out` holds, or alone without `drawn`.
/// Whether `out` holds an element after.
///
/// A card in a box of fixed height (the sidebar) would run a panel only
/// stacked under it out of the box's bottom, so there the stack is held to its
/// parent's height, the panel keeps its height, and the profile gives up
/// what's left over, cut off at its own bottom. The popout is not held: it is
/// placed by its whole size, and holding it to the room left under the
/// clicked name cut the card off and hung the panel over the chat box. It is
/// held to the window's height instead, so in a short window the card gives
/// up its bottom and the panel stays on screen.
fn wrap_with_panel(out: *mut RawAnyElement, drawn: bool, panel: gpui::RawDiv, card: Card) -> bool {
   const OVERFLOW_HIDDEN: u8 = 2;
   const POPOUT_MARGINS: f32 = 32.0;
   let Some(mut outer) = gpui::v_stack(PANEL_GAP) else {
      return drawn;
   };
   if card == Card::Popout {
      if let Some((_, height)) = phoenix_ui_desktop::window_size() {
         let room = (height - POPOUT_MARGINS).max(0.0);
         gpui::style_div(&mut outer, |s| {
            s.length(s.at.max_size[1], gpui::gpui_px(room));
            s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
         });
      }
   } else {
      gpui::style_div(&mut outer, |s| {
         // The panel's own width is a share of this one.
         s.length(s.at.size[0], gpui::W_FULL);
         s.length(s.at.max_size[1], gpui::W_FULL);
         s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
      });
   }
   let mut panel = floor_panel(panel);
   gpui::style_div(&mut panel, |s| s.float(s.at.flex_shrink, 0.0));
   if drawn {
      let Some(mut held) = gpui::v_stack(0.0) else {
         return true;
      };
      gpui::style_div(&mut held, |s| {
         s.float(s.at.flex_shrink, 1.0);
         s.length(s.at.min_size[1], gpui::gpui_px(0.0));
         s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
      });
      // SAFETY: takes the rendered element out of `out`; it or the new stack
      // holding it goes back before returning.
      let mut orig = unsafe { std::ptr::read(out) };
      if !gpui::push_any(&mut held, &mut orig) {
         // SAFETY: puts the element back where it was taken from.
         unsafe { std::ptr::write(out, orig) };
         return true;
      }
      outer = gpui::push_div(outer, held);
   }
   gpui::write_any(gpui::push_div(outer, panel), out);
   true
}

/// Puts an opaque floor under the popout card `out` holds while a theme shows.
///
/// A theme's card surface can be see-through, and the popout floats over the
/// chat, so the chat showed through the card's text. The floor has the card's
/// size and rounder corners than it, so it stays inside the card's own.
fn floor_card(out: *mut RawAnyElement) {
   const DISPLAY_FLEX: u8 = 1;
   const FLOOR_RADIUS: f32 = 12.0;
   let Some(floor) = crate::mana_theme::card_floor_color() else {
      return;
   };
   let Some(mut backed) = gpui::raw_div() else {
      return;
   };
   gpui::style_div(&mut backed, |s| {
      s.set(s.at.display, DISPLAY_FLEX);
      s.solid_background(floor);
      s.lengths(&s.at.corner_radii, gpui::gpui_px(FLOOR_RADIUS));
   });
   // SAFETY: takes the rendered element out of `out`; it or the floor holding
   // it goes back before returning.
   let mut orig = unsafe { std::ptr::read(out) };
   if gpui::push_any(&mut backed, &mut orig) {
      gpui::write_any(backed, out);
   } else {
      // SAFETY: puts the element back where it was taken from.
      unsafe { std::ptr::write(out, orig) };
   }
}

/// Puts the opaque card floor under `panel` while a theme shows, as the card
/// above it has, so the chat never shows through the panel either.
fn floor_panel(panel: gpui::RawDiv) -> gpui::RawDiv {
   const DISPLAY_FLEX: u8 = 1;
   let Some(floor) = crate::mana_theme::card_floor_color() else {
      return panel;
   };
   let Some(mut backed) = gpui::raw_div() else {
      return panel;
   };
   gpui::style_div(&mut backed, |s| {
      s.set(s.at.display, DISPLAY_FLEX);
      s.length(s.at.size[0], gpui::gpui_px(0.0));
      s.length(s.at.min_size[0], gpui::W_FULL);
      s.solid_background(floor);
      s.lengths(&s.at.corner_radii, gpui::gpui_px(PANEL_RADIUS));
   });
   gpui::push_div(backed, panel)
}

/// Gap between the profile card and the plugins' panel under it.
const PANEL_GAP: f32 = 8.0;
/// Space inside the panel around what it holds.
const PANEL_PAD: f32 = 12.0;
const PANEL_RADIUS: f32 = 8.0;

/// The plugins' rows and buttons in one panel as wide as the card above it.
///
/// The popout only paints its card's own box, so what is stacked under the
/// card would otherwise sit bare over whatever is behind the popout, looking
/// like it is outside it. The panel gets the card's own fill, in a popout its
/// surface's. Its own width is
/// 0 and its least width is the whole stack's, so it never widens the stack
/// past the card and its buttons wrap at the card's edge.
fn panel(user: u64, additions: &Additions, card: Card) -> Option<gpui::RawDiv> {
   let popout_fill = if card == Card::Popout {
      crate::mana_theme::popout_surface_color()
   } else {
      None
   };
   let mut panel = gpui::v_stack(8.0)?;
   gpui::style_div(&mut panel, |s| {
      s.lengths(&s.at.padding, gpui::gpui_px(PANEL_PAD));
      s.length(s.at.size[0], gpui::gpui_px(0.0));
      s.length(s.at.min_size[0], gpui::W_FULL);
      s.lengths(&s.at.corner_radii, gpui::gpui_px(PANEL_RADIUS));
      if let Some(fill) = popout_fill.or_else(crate::mana_theme::card_fill) {
         s.solid_background(fill);
      }
   });
   let limited;
   let rows = if additions.limits.is_empty() {
      &additions.rows
   } else {
      limited = rows_on(&additions.rows, &additions.limits, card);
      &limited
   };
   let rows = gpui::rows_stack(rows, 6.0, FONT_PX, Some(FONT_WEIGHT));
   let mut filled = rows.is_some();
   if let Some(rows) = rows {
      panel = gpui::push_div(panel, rows);
   }
   if let Some(row) = buttons_row(user, &additions.buttons) {
      panel = gpui::push_div(panel, row);
      filled = true;
   }
   for (index, wide) in additions.cards.iter().enumerate() {
      let id = format!("sunbird-profile-card-{user}-{index}");
      if let Some(wide) = wide_card(&id, wide, card) {
         panel = gpui::push_div(panel, wide);
         filled = true;
      }
   }
   filled.then_some(panel)
}

/// `wide` drawn over the profile card's width: its title, then its pictures or
/// its note at the other end.
fn wide_card(id: &str, wide: &WideCard, card: Card) -> Option<gpui::RawDiv> {
   /// GPUI's `JustifyContent::Center`.
   const JUSTIFY_CENTER: u8 = 4;
   const PICTURE: f32 = 24.0;
   let palette = crate::mana_theme::sunbird_palette();
   let text = crate::mana_theme::color_to_hsla(palette.text, None);
   let [h, s_, l, _] = text;
   let px = if card == Card::Sidebar { 14.0 } else { 12.0 };
   let mut row = gpui::h_row(8.0, true)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui::gpui_px(0.0));
      s.lengths(&s.at.corner_radii, gpui::zoomed(PANEL_RADIUS));
      s.pad_xy(12.0, 8.0);
      s.solid_background([h, s_, l, 0.04]);
      if wide.disabled {
         s.float(s.at.opacity, 0.4);
      }
   });
   row = gpui::push_div(row, text_div(&wide.title, px, 500.0, text)?);
   if wide.pictures.is_empty() {
      if let Some(note) = &wide.note {
         row = gpui::push_div(row, text_div(note, px, 400.0, text)?);
      }
   } else {
      let mut pictures = gpui::h_row(4.0, false)?;
      gpui::style_div(&mut pictures, |s| s.float(s.at.flex_shrink, 0.0));
      let last = wide.pictures.len() - 1;
      for (at, url) in wide.pictures.iter().enumerate() {
         let Some(mut image) = gpui::image_any(url, PICTURE, PICTURE, PICTURE / 2.0) else {
            continue;
         };
         let more = wide.more.as_ref().filter(|_| at == last);
         let mut face = gpui::raw_div()?;
         gpui::style_div(&mut face, |s| {
            if more.is_some() {
               s.float(s.at.opacity, 0.4);
            }
         });
         gpui::push_any(&mut face, &mut image);
         let mut cell = gpui::raw_div()?;
         gpui::style_div(&mut cell, |s| {
            s.lengths(&s.at.size, gpui::gpui_px(PICTURE));
            s.float(s.at.flex_shrink, 0.0);
         });
         cell = gpui::push_div(cell, face);
         if let Some(more) = more {
            let mut over = gpui::h_row(0.0, false)?;
            gpui::style_div(&mut over, |s| {
               s.set(s.at.position, gpui::POSITION_ABSOLUTE);
               s.lengths(&s.at.inset, gpui::gpui_px(0.0));
               s.set(s.at.justify_content, JUSTIFY_CENTER);
            });
            cell = gpui::push_div(cell, gpui::push_div(over, text_div(more, 12.0, 500.0, text)?));
         }
         pictures = gpui::push_div(pictures, cell);
      }
      row = gpui::push_div(row, pictures);
   }
   if !wide.disabled {
      pressable(&mut row, id, wide.action, [h, s_, l, 0.08]);
   }
   Some(row)
}

/// Floats `pills` over the top corners of the element `out` holds.
fn wrap_with_pills(out: *mut RawAnyElement, user: u64, pills: &[Chip], card: Card) {
   let Some(mut outer) = gpui::v_stack(0.0) else {
      return;
   };
   // SAFETY: takes the rendered element out of `out`; it or the stack
   // holding it goes back before returning.
   let mut orig = unsafe { std::ptr::read(out) };
   if !gpui::push_any(&mut outer, &mut orig) {
      // SAFETY: puts the element back where it was taken from.
      unsafe { std::ptr::write(out, orig) };
      return;
   }
   for corner in corners(user, pills, card, false) {
      outer = gpui::push_div(outer, corner);
   }
   gpui::write_any(outer, out);
}

/// `pills` in absolutely placed rows for the top left and right corners of
/// the element they are pushed into, and on the `banner` its bottom right one.
fn corners(user: u64, pills: &[Chip], card: Card, banner: bool) -> Vec<gpui::RawDiv> {
   let (Some(mut left), Some(mut right), Some(mut low)) = (
      gpui::h_row(PILL_GAP, false),
      gpui::h_row(PILL_GAP, false),
      gpui::h_row(PILL_GAP, false),
   ) else {
      return Vec::new();
   };
   let pair = matches!(card, Card::Popout | Card::Sidebar)
      && phoenix_runtime::account::current_user() != Some(user);
   let clear = if pair { PILL_RIGHT_PAIR } else { PILL_RIGHT };
   let (mut lefts, mut rights, mut lows) = (0, 0, 0);
   for (index, chip) in pills.iter().enumerate() {
      let id = format!("sunbird-pill-{user}-{index}");
      let Some(mut drawn) = pill(user, index, chip).and_then(|row| chip_element(row, &id, chip)) else {
         continue;
      };
      let (row, count) = if chip.left {
         (&mut left, &mut lefts)
      } else if chip.low && banner {
         (&mut low, &mut lows)
      } else {
         (&mut right, &mut rights)
      };
      if gpui::push_any(row, &mut drawn) {
         *count += 1;
      }
   }
   let mut placed = Vec::new();
   for (mut corner, count, on_left) in [(left, lefts, true), (right, rights, false)] {
      if count == 0 {
         continue;
      }
      gpui::style_div(&mut corner, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui::zoomed(PILL_TOP));
         if on_left {
            s.length(s.at.inset[3], gpui::zoomed(PILL_SIDE));
         } else {
            s.length(s.at.inset[1], gpui::zoomed(clear));
         }
      });
      placed.push(corner);
   }
   if lows > 0 {
      gpui::style_div(&mut low, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[2], gpui::zoomed(PILL_LOW));
         s.length(s.at.inset[1], gpui::zoomed(PILL_LOW_SIDE));
      });
      placed.push(low);
   }
   placed
}

/// `div` as an element, inside a tooltip `Clickable` when the chip has a
/// tooltip and one was located.
fn chip_element(div: gpui::RawDiv, id: &str, chip: &Chip) -> Option<RawAnyElement> {
   match chip.tooltip.as_deref() {
      Some(tip) if crate::hover_bar::has_tooltips() => crate::hover_bar::with_tooltip(div, id, tip),
      _ => gpui::div_any(div),
   }
}

/// White text `px` high at `weight`.
fn text_div(text: &str, px: f32, weight: f32, color: [f32; 4]) -> Option<gpui::RawDiv> {
   let mut div = gpui::raw_div()?;
   gpui::style_div(&mut div, |s| {
      s.length(s.at.font_size, gpui::zoomed(px));
      s.length(s.at.line_height, gpui::zoomed(px + 2.0));
      s.hsla(s.at.text_color, color);
      if let Some(field) = s.at.font_weight {
         s.float(field, weight);
      }
   });
   let mut any = gpui::str_to_any(text)?;
   gpui::push_any(&mut div, &mut any).then_some(div)
}

/// A round colour swatch `px` across, ringed in faint white.
fn swatch(rgb: u32, px: f32) -> Option<gpui::RawDiv> {
   let mut dot = gpui::raw_div()?;
   gpui::style_div(&mut dot, |s| {
      s.lengths(&s.at.size, gpui::zoomed(px));
      s.lengths(&s.at.corner_radii, gpui::zoomed(px / 2.0));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, [0.0, 0.0, 1.0, 0.35]);
      s.solid_background(gpui::argb_to_hsla(0xFF00_0000 | rgb));
   });
   Some(dot)
}

/// Makes `div` pressable: the pointing hand, and a listener firing the
/// chip's press with the mouse button.
fn pressable(div: &mut gpui::RawDiv, id: &str, action: u64, hover: [f32; 4]) {
   gpui::pointing(div);
   #[cfg(all(windows, x86_desktop))]
   gpui::hover_background(div, id, hover);
   #[cfg(not(all(windows, x86_desktop)))]
   let _ = (id, hover);
   let data = usize::try_from(action).unwrap_or(0) as *mut u8;
   if !data.is_null() {
      crate::modal::listen_mouse_down(div, data, &CHIP_VTBL);
   }
}

/// A banner pill: icon or swatch, then the label, white on translucent black.
fn pill(user: u64, index: usize, chip: &Chip) -> Option<gpui::RawDiv> {
   const WHITE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
   let mut row = gpui::h_row(5.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[1], gpui::zoomed(PILL_HEIGHT));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui::zoomed(PILL_PAD));
      s.lengths(&s.at.corner_radii, gpui::zoomed(PILL_HEIGHT / 2.0));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, [0.0, 0.0, 1.0, 0.15]);
      s.solid_background([0.0, 0.0, 0.0, 0.45]);
      s.hsla(s.at.text_color, WHITE);
      if chip.low {
         s.lengths(&s.at.corner_radii, gpui::zoomed(4.0));
         s.lengths(&s.at.border_widths, gpui::gpui_px(0.0));
         s.solid_background([0.0, 0.0, 0.0, 0.5]);
      }
      chip.slant.apply(s);
   });
   if let Some(rgb) = chip.swatch {
      if let Some(dot) = swatch(rgb, SWATCH) {
         row = gpui::push_div(row, dot);
      }
   } else if let Some(path) = chip.icon
      && let Some(mut icon) = gpui::svg_any(path, gpui::zoomed(PILL_ICON), WHITE)
   {
      gpui::push_any(&mut row, &mut icon);
   }
   if !chip.label.is_empty()
      && let Some(text) = if chip.low {
         let palette = crate::mana_theme::sunbird_palette();
         text_div(
            &chip.label,
            12.0,
            400.0,
            crate::mana_theme::color_to_hsla(palette.text, None),
         )
      } else {
         text_div(&chip.label, PILL_FONT, 700.0, WHITE)
      }
   {
      row = gpui::push_div(row, text);
   }
   pressable(
      &mut row,
      &format!("sunbird-pill-{user}-{index}"),
      chip.action,
      [0.0, 0.0, 0.0, 0.65],
   );
   Some(row)
}

/// An action row square: the chip's icon (or swatch, else its label's first
/// letter) on Discord's secondary button look.
fn square(user: u64, index: usize, chip: &Chip) -> Option<gpui::RawDiv> {
   let palette = crate::mana_theme::sunbird_palette();
   let text = crate::mana_theme::color_to_hsla(palette.text, None);
   let [h, s_, l, _] = text;
   let pad = (SQUARE - SQUARE_ICON) / 2.0 - 1.0;
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, gpui::zoomed(SQUARE));
      s.lengths(&s.at.min_size, gpui::zoomed(SQUARE));
      s.lengths(&s.at.padding, gpui::zoomed(pad));
      s.lengths(&s.at.corner_radii, gpui::zoomed(SQUARE_RADIUS));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, crate::mana_theme::color_to_hsla(palette.border, None));
      s.solid_background([h, s_, l, 0.08]);
   });
   if let Some(rgb) = chip.swatch {
      if let Some(mut dot) = swatch(rgb, SQUARE_ICON) {
         // Named, so a theme's rule for the square leaves it its color.
         crate::modal::set_div_id(&mut dot, &format!("sunbird-swatch-{user}-{index}"));
         cell = gpui::push_div(cell, dot);
      }
   } else if let Some(path) = chip.icon
      && let Some(mut icon) = gpui::svg_any(path, gpui::zoomed(SQUARE_ICON), text)
   {
      gpui::push_any(&mut cell, &mut icon);
   } else if let Some(first) = chip.label.chars().next()
      && let Some(letter) = text_div(&first.to_string(), 13.0, 600.0, text)
   {
      cell = gpui::push_div(cell, letter);
   }
   pressable(
      &mut cell,
      &format!("sunbird-action-{user}-{index}"),
      chip.action,
      [h, s_, l, 0.16],
   );
   Some(cell)
}

/// A pill's or square's mouse-down listener, with the Rust ABI of the
/// `Fn::call` slot it fills (see `composer::popup::chip_press`). `data` is the
/// chip's press id.
unsafe fn chip_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE || !crate::modal::hovered(hitbox, window) {
         return;
      }
      // SAFETY: GPUI hands listeners its live MouseDownEvent.
      let button = if event.is_null() {
         MOUSE_LEFT
      } else {
         unsafe { event.add(MOUSE_BUTTON).read() }
      };
      let mouse = match button {
         MOUSE_LEFT => "left",
         MOUSE_RIGHT => "right",
         _ => return,
      };
      // The press is the chip's alone, not the card's or the banner's under
      // it.
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      let press = PRESSES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(data.addr() as u64);
      if let Some(Press::Button { id, user }) = press {
         // The profile popout stays open while a menu over it is pressed only
         // once it knows what in it opened that.
         // SAFETY: this listener's live hitbox.
         let _ = unsafe { crate::popout::pressed_at(hitbox, user) };
         if let Some(at) = crate::double_click::press_position(event.cast()) {
            *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Asked {
               button: id.clone(),
               user,
               at,
            });
         }
         let payload = pressed_payload_with(mouse, &id, user);
         std::thread::spawn(move || surfaces::emit(Surface::Profile, PRESSED, &payload));
      }
   });
}

/// The tooltip of the icon under a name that carries `action`.
#[cfg(x86_desktop)]
fn tip_of(action: u64) -> Option<Arc<Tip>> {
   let cache = CACHE.read().ok()?;
   cache.values().find_map(|entry| {
      let Entry::Ready(additions) = entry else {
         return None;
      };
      let chip = additions.under.iter().find(|chip| chip.action == action)?;
      chip.tip.clone()
   })
}

/// Shows the tooltip of the icon under the pointer. `data` is its press id.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-move listener.
#[cfg(x86_desktop)]
unsafe fn chip_move(
   data: *const u8,
   _event: *const u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE || !crate::modal::hovered(hitbox, window) {
         return;
      }
      // SAFETY: this listener's live hitbox.
      let Some(at) = (unsafe { crate::popout::bounds(hitbox) }) else {
         return;
      };
      let action = data.addr() as u64;
      crate::popout::show_tip(action, at, || tip_of(action));
   });
}

/// Whether any plugin hears presses on profiles.
pub fn takes_presses() -> bool {
   surfaces::any(Surface::Profile, PRESSED)
}

/// Whether any plugin adds buttons to profiles.
pub fn has_buttons() -> bool {
   surfaces::any(Surface::Profile, BUTTONS)
}

/// The user whose profile is rendering on this thread, 0 outside a render.
pub fn rendering() -> u64 {
   RENDERING.with(Cell::get)
}

/// Tells the plugins `what` named `id` was pressed on `user`'s profile, off
/// the render thread.
pub fn emit_pressed(what: &str, id: &str, user: u64) {
   let payload = pressed_payload(what, id, user);
   std::thread::spawn(move || surfaces::emit(Surface::Profile, PRESSED, &payload));
}

/// The plugins' `place: "roles"` buttons for `user`, or for the profile on
/// screen when 0.
pub fn role_buttons(user: u64) -> Option<gpui::RawDiv> {
   let user = if user == 0 { shown()? } else { user };
   let chips = cached(user)?.roles;
   if chips.is_empty() {
      return None;
   }
   let mut row = gpui::h_row(4.0, false)?;
   for (index, chip) in chips.iter().enumerate() {
      let id = format!("sunbird-role-button-{user}-{index}");
      if let Some(mut any) = role_button(&id, chip).and_then(|cell| chip_element(cell, &id, chip)) {
         gpui::push_any(&mut row, &mut any);
      }
   }
   Some(row)
}

/// A 24px bordered square with the chip's icon, the height of a role pill,
/// which Discord does not zoom.
fn role_button(id: &str, chip: &Chip) -> Option<gpui::RawDiv> {
   const SIZE: f32 = 24.0;
   const ICON: f32 = 16.0;
   let palette = crate::mana_theme::sunbird_palette();
   let color = |name: &str, fallback| {
      crate::mana_theme::color_to_hsla(
         crate::mana_theme::read_token(name).unwrap_or(fallback),
         None,
      )
   };
   let icon_color = color("interactive-icon-default", palette.icon);
   let [h, s_, l, _] = crate::mana_theme::color_to_hsla(palette.text, None);
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, gpui::gpui_px(SIZE));
      s.lengths(&s.at.padding, gpui::gpui_px(3.0));
      s.lengths(&s.at.corner_radii, gpui::gpui_px(8.0));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, color("border-subtle", palette.border));
   });
   let mut icon = gpui::svg_any(chip.icon?, gpui::gpui_px(ICON), icon_color)?;
   gpui::push_any(&mut cell, &mut icon);
   gpui::pointing(&mut cell);
   #[cfg(all(windows, x86_desktop))]
   gpui::hover_background(&mut cell, id, [h, s_, l, 0.08]);
   #[cfg(not(all(windows, x86_desktop)))]
   let _ = (id, h, s_, l);
   let action = usize::try_from(chip.action)
      .ok()
      .filter(|action| *action != 0)?;
   crate::modal::listen_mouse_down(
      &mut cell,
      std::ptr::without_provenance_mut(action),
      &ROLE_CHIP_VTBL,
   );
   Some(cell)
}

/// [`chip_press`] for a button after the role pills, which a popout may open
/// beside.
unsafe fn role_chip_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   if phase != crate::modal::PHASE_BUBBLE || !crate::modal::hovered(hitbox, window) {
      return;
   }
   // SAFETY: GPUI's live hitbox, and the arguments it called this with.
   unsafe {
      if crate::popout::pressed_at(hitbox, shown().unwrap_or(0)) {
         chip_press(data, event, phase, hitbox, window, app);
      }
   }
}

/// The plugins' `buttons`, wrapping onto more lines at the panel's edge.
fn buttons_row(user: u64, buttons: &[Button]) -> Option<gpui::RawDiv> {
   if buttons.is_empty() {
      return None;
   }
   let mut row = gpui::h_wrap(8.0)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui::gpui_px(0.0));
   });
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
   Some(row)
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
         Some(Press::Overflow { id, user }) => emit_pressed("overflow", &id, user),
         Some(Press::Tab { title, lines }) => {
            std::thread::spawn(move || {
               crate::modal::open_page(crate::modal::PageModalSpec {
                  title,
                  sections: vec![crate::modal::ModalSection::Text {
                     title: None,
                     text:  lines.join("\n"),
                  }],
                  frames: Vec::new(),
               });
            });
         },
         None => {},
      }
   });
}

/// The `pressed` event's payload.
fn pressed_payload(what: &str, id: &str, user: u64) -> String {
   serde_json::json!({ "what": what, "id": id, "user": user.to_string(), "mouse": "left" })
      .to_string()
}

/// A pill's or square's `pressed` payload, naming the mouse button.
fn pressed_payload_with(mouse: &str, id: &str, user: u64) -> String {
   serde_json::json!({ "what": "button", "id": id, "user": user.to_string(), "mouse": mouse })
      .to_string()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_banner_box_itself_has_the_last_word_on_its_color() {
      let host = Painted::next(None, 0x11_22_33, 0).unwrap();
      let art = Painted::next(Some(host), 0x44_55_66, 2).unwrap();
      assert_eq!(art.rgb, 0x44_55_66);
      assert_eq!(Painted::next(Some(art), 0x11_22_33, 0), None);
      assert_eq!(Painted::next(Some(art), 0x44_55_66, 2), None);
      let mut kept = art;
      let mut turns = 0;
      while let Some(next) = Painted::next(Some(kept), kept.rgb ^ 1, 2) {
         kept = next;
         turns += 1;
      }
      assert_eq!(turns, MOST_CHANGES - art.changes);
      assert!(banner_rank(b"profile-banner-gif-tag").is_none());
      assert!(wants_banner(r#"{"banner_color":true}"#) && !wants_banner("null"));
   }

   #[test]
   fn a_color_comes_back_from_how_it_is_drawn() {
      for rgb in [0, 0x00FF_FFFF, 0x0058_65F2, 0x00ED_4245, 0x0012_3456] {
         assert_eq!(gpui::hsla_to_rgb(gpui::argb_to_hsla(0xFF00_0000 | rgb)), rgb);
      }
      assert!(own_picture("platforms/img_a.svg").is_some());
      assert!(own_picture("platforms/../a.svg").is_none() && own_picture("https://a.svg").is_none());
   }

   #[test]
   fn a_menus_id_says_the_button_and_its_user() {
      assert!(menu_id(7, "a:b").starts_with(MENU_ID));
      assert!(!row_pressed("test", "pin:3", "row"));
      assert!(row_pressed("test", &menu_id(7, "a:b"), "row"));
   }

   #[test]
   fn a_row_with_nothing_for_the_card_is_left_out() {
      let piece = |text: &str| {
         Piece {
            text:  text.to_owned(),
            color: None,
            theme: None,
            icons: Vec::new(),
            press: None,
            tag:   false,
            badge: false,
            owner: None,
            tip:   None,
            slant: gpui::Slant::default(),
         }
      };
      let rows = [vec![piece("a")], vec![piece("b"), piece("c")]];
      let limits = [(0, 0, vec![Card::Modal]), (1, 1, vec![Card::Modal])];
      let on = |card| {
         rows_on(&rows, &limits, card)
            .iter()
            .map(|row| {
               row.iter()
                  .map(|shown| shown.text.clone())
                  .collect::<String>()
            })
            .collect::<Vec<_>>()
      };
      assert_eq!(on(Card::Popout), ["b"]);
      assert_eq!(on(Card::Modal), ["a", "bc"]);
   }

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
      let many = format!("[{}]", vec![r#"{"title":"x"}"#; MAX_ITEMS + 1].join(","));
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
      assert_eq!(pressed["mouse"], "left");
      let right: serde_json::Value =
         serde_json::from_str(&pressed_payload_with("right", "avatar", 80_351_110_224_678_912))
            .unwrap();
      assert_eq!((right["what"].as_str(), right["mouse"].as_str()), (Some("button"), Some("right")));
   }

   #[test]
   fn buttons_name_their_place() {
      let buttons = parse_list::<ButtonAnswer>(
         r##"[{"id":"a","label":"AVATAR","place":"banner","corner":"left"},
             {"id":"b","label":"#0f0f0e","place":"actions","swatch":986894},
             {"id":"c","label":"Wave"},
             {"id":"d","label":"Permissions","place":"roles","tooltip":"See them"}]"##,
      )
      .unwrap();
      assert_eq!(buttons[3].place.as_deref(), Some("roles"));
      assert_eq!(buttons[3].tooltip.as_deref(), Some("See them"));
      assert_eq!(buttons[0].place.as_deref(), Some("banner"));
      assert_eq!(buttons[0].corner.as_deref(), Some("left"));
      let bare = parse_list::<ButtonAnswer>(
         r#"[{"id":"0","label":"","icon":"GithubNeutral","place":"name","size":32,"gap":6}]"#,
      )
      .unwrap();
      assert_eq!((bare[0].size, bare[0].gap), (Some(32), Some(6)));
      assert_eq!(buttons[1].swatch, Some(0x0F_0F0E));
      assert!(buttons[2].place.is_none() && buttons[2].swatch.is_none());
   }

   #[test]
   fn a_card_shows_pictures_or_a_note() {
      let cards = parse_list::<ButtonAnswer>(
         r#"[{"id":"a","label":"Reviews","place":"card","images":["https://a.b/1","file:///x"],"more":"+3","note":"none"},
             {"id":"b","label":"Reviews","place":"card","more":"+3","note":"None yet","disabled":true}]"#,
      )
      .unwrap()
      .iter()
      .map(|answer| WideCard::new(answer, 1))
      .collect::<Vec<_>>();
      assert_eq!(cards[0].pictures, ["https://a.b/1"]);
      assert_eq!((cards[0].more.as_deref(), cards[0].note.as_deref()), (Some("+3"), None));
      assert_eq!((cards[1].more.as_deref(), cards[1].note.as_deref()), (None, Some("None yet")));
      assert!(cards[1].disabled && !cards[0].same(&cards[1]));
   }

   #[test]
   fn tabs_with_items_are_the_profiles_own() {
      let tabs = parse_list::<Tab>(
         r#"[{"id":"g","title":"1 Mutual Group","empty":"None",
              "items":[{"id":"1","title":"Friends","subtitle":"3 Members","icon":"https://a/b.png"},
                       {"id":"2","title":"Others"}]},
             {"id":"e","title":"No Mutual Groups","items":[]},
             {"id":"n","title":"Notes","lines":["a"]}]"#,
      )
      .unwrap();
      let items = tabs[0].items.as_ref().unwrap();
      assert_eq!(tabs[0].empty, "None");
      assert_eq!(items[0].subtitle, "3 Members");
      assert_eq!(items[0].icon.as_deref(), Some("https://a/b.png"));
      assert!(items[1].subtitle.is_empty() && items[1].icon.is_none());
      assert!(tabs[1].items.as_ref().is_some_and(Vec::is_empty));
      assert!(tabs[2].items.is_none());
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

   #[test]
   fn only_options_with_badges_need_their_presses() {
      assert!(names_badges(r#"{"badges":["1"]}"#));
      for none in ["null", "{}", r#"{"badges":[]}"#, r#"{"badges":null}"#, "["] {
         assert!(!names_badges(none), "{none}");
      }
   }

   #[test]
   fn overflow_rows_are_read_and_kept_apart_from_the_card() {
      let mut presses = Presses::default();
      let rows = overflow_list(
         &[
            r#"[{"id":"a","label":"Copy Profile Colors"},{"id":"b","label":" "}]"#.to_owned(),
            "not a list".to_owned(),
            r#"[{"id":"c","label":"Remove","danger":true,"icon":"Trash","color":255}]"#.to_owned(),
         ],
         MIN_SNOWFLAKE,
         &mut presses,
      );
      let shown: Vec<_> = rows.iter().map(|row| (row.label.as_str(), row.danger)).collect();
      assert_eq!(shown, [("Copy Profile Colors", false), ("Remove", true)]);
      assert_eq!((rows[0].icon.as_deref(), rows[0].color), (None, None));
      assert_eq!((rows[1].icon.as_deref(), rows[1].color), (Some("Trash"), Some(255)));
      assert!(matches!(
         presses.get(rows[1].press),
         Some(Press::Overflow { id, user: MIN_SNOWFLAKE }) if id == "c"
      ));
      let with = Additions {
         overflow: rows,
         ..Additions::default()
      };
      assert!(with.is_empty());
      assert!(!with.same(&Additions::default()));
      // Dropping the cache redraws an open menu for these alone.
      assert!(Entry::Ready(with).in_menu());
      assert!(!Entry::Ready(Additions::default()).in_menu());
      assert!(!Entry::Pending.in_menu());
   }
}
