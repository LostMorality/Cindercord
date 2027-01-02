//! Native GPUI context menus (`phoenix.ui.addMessageAction` and
//! `add-menu-action`) for Desktop Phoenix.
//!
//! Hooks Discord's `MessageContextMenu` item builder (called by both the
//! right-click context menu and the `...` message action popover), reads
//! `message_id` and `channel_id` from the input before Discord consumes it,
//! and appends a native `MenuItem::Separator` plus each visible plugin
//! `MenuItem::Action` with a native `Rc<dyn Fn>` click callback.
//!
//! The menus on a person, a channel and a server reuse those item
//! constructors: only their builders differ, and each takes its target's id
//! by value, so there is no input struct to read. Since 101056 the server
//! menu is built from items of another type, whose rows get their click
//! handlers by string id ([`ItemMenu`]).

#[cfg(x86_desktop)]
pub mod more;
#[cfg(x86_desktop)]
pub mod places;
pub mod profile;

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   ffi::c_void,
   ptr,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   ChoiceSpec,
   MenuSide,
   MenuTarget,
   TabOpener,
   WasmAction,
   WasmTab,
};
use phoenix_sigs::{
   layout,
   locate::menu::{
      ITEM_DANGER,
      ItemMenu,
      ItemStyle,
      MenuLayout,
      MessageExtras,
      MuteLabels,
      SubmenuLayout,
      UserLocation,
      icon_names,
      message_extras,
      message_item_drop,
      mute_labels,
      user_location,
   },
};

#[cfg(x86_desktop)]
use crate::composer::surface::{
   self,
   ButtonPlace,
   ContextButton,
   ContextPress,
};
use crate::{
   double_click,
   gpui::{
      self,
      RcFnVtbl,
      Scratch,
      SharedString,
      VecPusher,
   },
   menus::ShownChild,
   os::{
      DesktopOs as _,
      Os,
   },
};

/// `Vec<MenuItem>` in Discord's Rust ABI (`[cap, ptr, len]`).
#[repr(C)]
pub struct RawMenuVec {
   cap: usize,
   ptr: *mut c_void,
   len: usize,
}

impl RawMenuVec {
   /// An empty `Vec` of items aligned to `align`.
   const fn empty(align: usize) -> Self {
      Self {
         cap: 0,
         ptr: ptr::without_provenance_mut(align),
         len: 0,
      }
   }
}

type RawMenuItem = Scratch<{ layout::SCRATCH_CAP }>;

type BuildMenuFn = unsafe extern "C" fn(
   sret: *mut RawMenuVec,
   input: *const c_void,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec;

/// The menu builders that take one id: `fn(sret, id, ..) -> Vec<MenuItem>`'s
/// own conversion. Eight arguments covers every one of them (the person menu
/// reads seven), and a detour that forwards fewer than its target reads hands
/// Discord stack garbage. On arm64 the sret thunks forward `x0` to `x6`, and
/// the person menu reads `x0` to `x5` on 100825.
type BuildTargetFn = unsafe extern "C" fn(
   sret: *mut c_void,
   id: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void;

/// The step those builders end on, which reads the items they built.
type MenuRowsFn = unsafe extern "C" fn(
   sret: *mut c_void,
   items: *mut RawMenuVec,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void;

/// [`ItemMenu`]'s string type, `smol_str`'s 24 bytes.
type Text = [u64; 3];
type ItemNewFn =
   unsafe extern "C" fn(*mut RawMenuItem, *const u8, usize, *const Text) -> *mut RawMenuItem;
type TextFn = unsafe extern "C" fn(*mut Text, *const u8, usize) -> *mut Text;
/// `fn(out, handler, id) -> out`, with room for every argument it reads.
type ItemSelectFn = unsafe extern "C" fn(
   out: *mut [usize; 3],
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut [usize; 3];

/// `drop_in_place` of one menu item.
type ItemDropFn = unsafe extern "C" fn(*mut u8);
/// `fn(out, handler, id) -> Vec<Item>`, with room for every argument it reads.
type ItemSubmenuFn = unsafe extern "C" fn(
   out: *mut RawMenuVec,
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec;

type PropsNewFn = unsafe extern "C" fn(*mut u8, *const SharedString, u8, u8) -> *mut u8;
type WithIdFn =
   unsafe extern "C" fn(*mut RawMenuItem, *mut RawMenuItem, *const u8, usize) -> *mut RawMenuItem;
type WithIconFn = unsafe extern "C" fn(*mut RawMenuItem, *mut RawMenuItem, u16) -> *mut RawMenuItem;
type WithColorFn = unsafe extern "C" fn(*mut RawMenuItem, *mut RawMenuItem, u8) -> *mut RawMenuItem;

struct MenuSymbols {
   /// x86's [`BuildMenuFn`]; arm64 keeps its own in `arm64::ORIG`.
   orig_build:        Option<BuildMenuFn>,
   msg_ptr_offset:    usize,
   msg_id_offset:     usize,
   channel_id_offset: usize,
   props_new:         PropsNewFn,
   with_id:           WithIdFn,
   with_icon:         WithIconFn,
   /// `None` on a build where it does not decode, where danger items keep the
   /// default color.
   with_color:        Option<WithColorFn>,
   vec_push:          VecPusher,
   /// The alignment `vec_push` grows its `Vec<MenuItem>` with. Without it
   /// these items get no plugin rows.
   item_align:        Option<usize>,
   /// `MenuItem::Separator`'s tag, `None` when arm64's push doesn't decode.
   separator_tag:     Option<u64>,
   layout:            MenuLayout,
   /// Where `with_id` keeps a short id inline, its length byte first.
   id_offset:         Option<usize>,
   /// Where `props_new` keeps the label in the props.
   label_offset:      Option<usize>,
   /// Without it, plugin submenus show their items inline.
   submenu:           Option<SubmenuLayout>,
}

// SAFETY: function pointers and plain struct offsets into `Discord.exe`.
unsafe impl Send for MenuSymbols {}
unsafe impl Sync for MenuSymbols {}

static MENU_SYMS: OnceLock<MenuSymbols> = OnceLock::new();

/// The channel `message` is in, once the message menu was located.
///
/// # Safety
/// `message` points to a live `Message`.
#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub unsafe fn channel_of(message: *const u8) -> Option<u64> {
   let at = MENU_SYMS.get()?.channel_id_offset;
   // SAFETY: the located field of the caller's live message.
   let channel = unsafe { message.add(at).cast::<u64>().read_unaligned() };
   (channel != 0).then_some(channel)
}

/// Each detour's own original, stored right after the hook that made it: a
/// detour without one has nowhere to send the call.
static ROWS_ORIG: [OnceLock<MenuRowsFn>; 4] = [const { OnceLock::new() }; 4];
static TARGET_ORIG: [OnceLock<Builder>; 5] = [const { OnceLock::new() }; 5];
/// The function the person menu makes a submenu's items in, whose rows step
/// must not take the menu's own rows.
static SUBMENU_ITEMS: OnceLock<(usize, usize)> = OnceLock::new();
/// The item type each rows step walks, when it isn't the message menu's.
static ROWS_ITEMS: [OnceLock<ItemRows>; 4] = [const { OnceLock::new() }; 4];
/// Each click handler's address, its original and the tag its rows carry.
/// The server and folder menus ask handlers of their own.
static SELECT_ORIG: [OnceLock<(usize, ItemSelectFn, u64)>; 2] = [const { OnceLock::new() }; 2];
static MUTE_LABELS: OnceLock<MuteLabels> = OnceLock::new();
static ITEM_SUBMENU_ORIG: OnceLock<(ItemSubmenuFn, usize)> = OnceLock::new();
/// The drop of the message menu's items, without which none of them can go.
static ITEM_DROP: OnceLock<ItemDropFn> = OnceLock::new();
#[cfg(x86_desktop)]
type DropdownItemsFn = unsafe extern "C" fn(
   *mut RawMenuVec,
   *const c_void,
   u64,
   *const c_void,
   usize,
) -> *mut RawMenuVec;
#[cfg(x86_desktop)]
type DropdownClickFn = unsafe extern "C" fn(*const c_void, *const u8, *mut c_void);
#[cfg(x86_desktop)]
static DROPDOWN_ITEMS_ORIG: OnceLock<DropdownItemsFn> = OnceLock::new();
#[cfg(x86_desktop)]
static DROPDOWN_CLICK_ORIG: OnceLock<DropdownClickFn> = OnceLock::new();
#[cfg(x86_desktop)]
static DROPDOWN_SUBMENU_ORIG: OnceLock<ItemSubmenuFn> = OnceLock::new();
#[cfg(x86_desktop)]
static DROPDOWN_ROWS: OnceLock<ItemRows> = OnceLock::new();
/// The hooked search result menu builder.
struct SearchMenuHook {
   original:          BuildMenuFn,
   /// `Message::id`, read off the message the builder is handed.
   message_id_offset: usize,
   /// `Message::channel_id`, which the locator matched to the serializer's.
   channel_id_offset: usize,
   /// The alignment its pusher grows the `Vec` with.
   item_align:        usize,
}

static SEARCH_MENU: OnceLock<SearchMenuHook> = OnceLock::new();
/// The id prefix of the rows [`menu_item`] makes, short enough that
/// `smol_str` keeps the whole id inline.
const ITEM_ID: &str = "sb-";

struct Builder {
   build:  BuildTargetFn,
   id_arg: usize,
   rows:   BuilderRows,
}

/// Most menus pass their vector to a rows step. The folder builder returns it.
enum BuilderRows {
   Step(usize),
   Returned(ItemRows),
}

struct ItemRows {
   menu:         ItemMenu,
   /// The alignment its pusher grows the `Vec` with.
   align:        usize,
   label_offset: Option<usize>,
   /// Whether every row of Discord's here has an icon. Else none has, and the
   /// plugin rows among them draw none either.
   icons:        bool,
}

thread_local! {
   /// `(rows_slot, target, return slot)` of the menu currently being built.
   /// Only the matching rows step consumes it so another menu's step cannot
   /// steal it.
   static BUILDING: std::cell::Cell<Option<(usize, Target, *mut c_void)>> =
      const { std::cell::Cell::new(None) };
   /// The `menus` surface targets of the menu [`BUILDING`] holds, when a
   /// plugin listens on menus.
   static OPENED: std::cell::RefCell<Option<crate::menus::Opened>> = const { std::cell::RefCell::new(None) };
   /// The case of click handler the rows being made have.
   static HANDLER: std::cell::Cell<u64> = const { std::cell::Cell::new(ON_CONTEXT_MENU) };
}

/// The case of the click handlers context menus call.
const ON_CONTEXT_MENU: u64 = 0;
/// The case a menu opened as a popout calls, as the status dropdown and the
/// media viewer's are. Either does nothing on a row with the other's.
const ON_POPOUT_MENU: u64 = 1;

/// Makes rows in `run` with the case `handler` of click handler.
fn with_handler<T>(handler: u64, run: impl FnOnce() -> T) -> T {
   struct Before(u64);
   impl Drop for Before {
      fn drop(&mut self) {
         HANDLER.set(self.0);
      }
   }
   let _before = Before(HANDLER.replace(handler));
   run()
}

/// Where the message menu's input holds a link, media and an attachment.
static EXTRAS: OnceLock<MessageExtras> = OnceLock::new();
/// Where the user menu's options hold the list it opened from.
static USER_LOCATION: OnceLock<UserLocation> = OnceLock::new();
/// Whether this build hooked the menu for `target`.
pub fn supports(target: MenuTarget) -> bool {
   match target {
      MenuTarget::Message => {
         MENU_SYMS
            .get()
            .is_some_and(|syms| syms.item_align.is_some() || SEARCH_MENU.get().is_some())
      },
      MenuTarget::User => TARGET_ORIG[0].get().is_some(),
      MenuTarget::Channel => TARGET_ORIG[1].get().is_some() || TARGET_ORIG[3].get().is_some(),
      MenuTarget::Guild => TARGET_ORIG[2].get().is_some(),
      MenuTarget::Folder => TARGET_ORIG[4].get().is_some(),
      MenuTarget::Status => STATUS_ORIG.get().is_some(),
      // Its rows get the channel of the message box, which the store may not
      // know yet.
      MenuTarget::Attach => ATTACH_ORIG.get().is_some() && crate::composer::input::tracks_channel(),
      #[cfg(x86_desktop)]
      MenuTarget::MessageToolbar => crate::message_toolbar::ready(),
      #[cfg(x86_desktop)]
      MenuTarget::EditBox => crate::edit_box::ready(),
      #[cfg(not(x86_desktop))]
      MenuTarget::MessageToolbar | MenuTarget::EditBox => false,
   }
}

/// Whether at least one of the non-message context menus was hooked.
pub fn supports_target_menus() -> bool {
   TARGET_ORIG.iter().any(|slot| slot.get().is_some())
}

/// What a menu is on, which is what its rows act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
   Message { id: u64, channel: u64 },
   User(u64),
   Channel(u64),
   Guild(u64),
   Folder(u64),
   /// The menu where you set your status, on your own id.
   Status(u64),
   /// The menu of the message box's `+` button, on the open channel.
   Attach(u64),
}

impl Target {
   const fn kind(self) -> MenuTarget {
      match self {
         Self::Message { .. } => MenuTarget::Message,
         Self::User(_) => MenuTarget::User,
         Self::Channel(_) => MenuTarget::Channel,
         Self::Guild(_) => MenuTarget::Guild,
         Self::Folder(_) => MenuTarget::Folder,
         Self::Status(_) => MenuTarget::Status,
         Self::Attach(_) => MenuTarget::Attach,
      }
   }

   const fn id(self) -> u64 {
      match self {
         Self::Message { id, .. }
         | Self::User(id)
         | Self::Channel(id)
         | Self::Guild(id)
         | Self::Folder(id)
         | Self::Status(id)
         | Self::Attach(id) => id,
      }
   }
}

/// The message a menu is built on, read before its builder runs.
struct Captured {
   target: Target,
   /// Its JSON, which the menu's rows press with.
   json:   Option<MessageCopy>,
}

/// One slot per [`MenuTarget`].
const KINDS: usize = 9;

const fn slot(kind: MenuTarget) -> usize {
   match kind {
      MenuTarget::Message => 0,
      MenuTarget::User => 1,
      MenuTarget::Channel => 2,
      MenuTarget::Guild => 3,
      MenuTarget::MessageToolbar => 4,
      MenuTarget::Folder => 5,
      MenuTarget::Status => 6,
      MenuTarget::EditBox => 7,
      MenuTarget::Attach => 8,
   }
}

/// Snapshot of one registered `phoenix.ui.addMessageAction` item, read on the
/// GPUI thread when a message context menu opens.
#[derive(Clone, Debug)]
pub struct ActionMeta {
   pub id:          u64,
   pub label:       String,
   pub icon:        Option<String>,
   /// `0xRRGGBB` for its label and icon.
   pub color:       Option<u32>,
   /// Registered SVG path for edit buttons.
   #[cfg(x86_desktop)]
   pub asset:       Option<&'static str>,
   pub danger:      bool,
   pub priority:    i32,
   pub has_visible: bool,
   /// The action whose submenu this one sits in.
   pub parent:      Option<u64>,
   pub place:       Option<RowPlace>,
   pub owner:       Owner,
   /// Whose it is, empty where nothing asks.
   pub plugin:      String,
   /// Which menu it belongs in.
   pub kind:        MenuTarget,
}

/// Which engine runs an action.
#[derive(Clone, Copy, Debug)]
pub enum Owner {
   Js,
   /// Wasm action `action`, or its submenu row `child`.
   Wasm { action: u64, child: Option<u32> },
   /// Wasm profile tab `tab`, opened for the message's author.
   Tab(u64),
}

static ACTIVE_COUNT: [AtomicUsize; KINDS] = [const { AtomicUsize::new(0) }; KINDS];
static TOOLBAR_SECONDARY: AtomicBool = AtomicBool::new(false);

pub fn toolbar_secondary() -> bool {
   TOOLBAR_SECONDARY.load(Ordering::Acquire)
}

/// How many rows a menu of this kind would draw.
pub fn active(kind: MenuTarget) -> usize {
   ACTIVE_COUNT[slot(kind)].load(Ordering::Acquire)
}
static ACTIONS: LazyLock<RwLock<Vec<ActionMeta>>> = LazyLock::new(|| RwLock::new(Vec::new()));
static JS_ACTIONS: RwLock<Vec<ActionMeta>> = RwLock::new(Vec::new());
static WASM_ACTIONS: RwLock<Vec<ActionMeta>> = RwLock::new(Vec::new());

/// Maps an opaque click token stored inside `RcInner::action_id` to the
/// `(action_id, message_id, channel_id)` to invoke when the user clicks it.
#[derive(Clone, PartialEq, Eq)]
struct PendingClick {
   action:  u64,
   target:  Target,
   /// The JSON of the message the row's own menu was built on. A press reads
   /// that, not the menu's cache, which a later menu can replace before the
   /// worker runs.
   message: Option<MessageCopy>,
}

const MAX_PENDING_CLICKS: usize = 512;

struct ClickTable<T = PendingClick> {
   order: VecDeque<u64>,
   map:   HashMap<u64, T>,
   /// The build that last registered each token.
   seen:  HashMap<u64, u64>,
   /// The last whole menu built, which may still be open.
   menu:  u64,
   /// What is being built.
   build: u64,
}

/// What rows are about to be registered for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Building {
   Menu,
   /// A submenu, a toolbar, or a single press, over a menu that may be open.
   Part,
}

impl<T: PartialEq> ClickTable<T> {
   fn new() -> Self {
      Self {
         order: VecDeque::new(),
         map:   HashMap::new(),
         seen:  HashMap::new(),
         menu:  0,
         build: 0,
      }
   }

   /// Starts a menu or a part of one, whose rows are all kept.
   const fn begin(&mut self, building: Building) {
      self.build += 1;
      if matches!(building, Building::Menu) {
         self.menu = self.build;
      }
   }

   /// Keeps `value` under a fresh token, forgetting the oldest past
   /// [`MAX_PENDING_CLICKS`] that is on neither the last menu nor what is
   /// being built. A value already held keeps its token and becomes the
   /// newest, since an open menu registers its rows again every frame while a
   /// submenu built once on opening must stay clickable.
   fn insert(&mut self, value: T) -> u64 {
      if let Some(at) = self
         .order
         .iter()
         .rposition(|token| self.map.get(token) == Some(&value))
         && let Some(token) = self.order.remove(at)
      {
         self.order.push_back(token);
         // A part of the open menu doesn't take a row off it.
         if self.seen.get(&token) != Some(&self.menu) {
            self.seen.insert(token, self.build);
         }
         return token;
      }
      let token = NEXT_CLICK_TOKEN.fetch_add(1, Ordering::Relaxed);
      while self.order.len() >= MAX_PENDING_CLICKS {
         let Some(old) = self
            .order
            .iter()
            .position(|token| {
               self
                  .seen
                  .get(token)
                  .is_none_or(|&build| build != self.build && build != self.menu)
            })
            .and_then(|at| self.order.remove(at))
         else {
            break;
         };
         self.map.remove(&old);
         self.seen.remove(&old);
      }
      self.order.push_back(token);
      self.map.insert(token, value);
      self.seen.insert(token, self.build);
      token
   }
}

static NEXT_CLICK_TOKEN: AtomicU64 = AtomicU64::new(1);
static CLICKS: LazyLock<Mutex<ClickTable>> = LazyLock::new(|| Mutex::new(ClickTable::new()));
/// The action worker's queue, while one runs.
static WORKER_TX: Mutex<Option<mpsc::SyncSender<QueuedPress>>> = Mutex::new(None);

/// A press waiting for the action worker, and who was signed in at the time.
struct QueuedPress {
   click: PendingClick,
   user:  Option<u64>,
}

impl QueuedPress {
   /// `None` matches only itself: a switch can pass through nobody signed in.
   fn runs_for(&self, now: Option<u64>) -> bool {
      self.user == now
   }
}
/// Presses waiting behind a running action; more are dropped, never waited on.
const PRESS_QUEUE: usize = 64;

/// A plugin submenu's children, found again when its builder runs.
#[derive(Clone, PartialEq, Eq)]
struct PendingSubmenu {
   parent:  u64,
   target:  Target,
   message: Option<MessageCopy>,
}

static SUBMENUS: LazyLock<Mutex<ClickTable<PendingSubmenu>>> =
   LazyLock::new(|| Mutex::new(ClickTable::new()));

/// Starts registering the rows of a menu or a part of one.
fn begin_rows(building: Building) {
   CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .begin(building);
   SUBMENUS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .begin(building);
}

/// Plugin submenus' builder vtable, entering [`build_submenu`] through an
/// `sret_callee` thunk on arm64.
static SUBMENU_VTBL: OnceLock<RcFnVtbl> = OnceLock::new();

static MENU_ACTION_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: ptr::null(),
   size:          size_of::<u64>(),
   align:         align_of::<u64>(),
   call_once:     menu_action_callback as *const c_void,
   call_mut:      menu_action_callback as *const c_void,
   call:          menu_action_callback as *const c_void,
   extra:         ptr::null(),
};

/// Updates the menu-thread snapshot of registered `addMessageAction` entries.
pub fn sync_actions(items: Vec<ActionMeta>) {
   if let Ok(mut guard) = JS_ACTIONS.write() {
      *guard = items;
   }
   merge();
}

/// Adds wasm action `action`'s row and submenu rows.
pub fn wasm_added(action: &WasmAction) {
   // Clear of JS actions' ids, which count up from 1.
   static NEXT: AtomicU64 = AtomicU64::new(1 << 48);
   let meta = |choice: &ChoiceSpec, parent: Option<u64>, child| {
      ActionMeta {
         id: NEXT.fetch_add(1, Ordering::Relaxed),
         label: choice.label.clone(),
         icon: crate::mana_icons::text(choice.icon.as_ref()),
         color: None,
         #[cfg(x86_desktop)]
         asset: if action.target == MenuTarget::EditBox && parent.is_none() {
            choice.icon.as_ref().and_then(crate::icons::path)
         } else {
            None
         },
         danger: choice.danger,
         priority: action.priority,
         has_visible: action.conditional && parent.is_none(),
         parent,
         place: None,
         owner: Owner::Wasm {
            action: action.id,
            child,
         },
         plugin: action.plugin.clone(),
         kind: action.target,
      }
   };
   let row = meta(&action.row, None, None);
   let parent = row.id;
   let rows = std::iter::once(row).chain(
      action
         .children
         .iter()
         .zip(0..)
         .map(|(child, index)| meta(child, Some(parent), Some(index))),
   );
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.extend(rows);
   }
   merge();
}

/// Moves wasm action `action`'s row to `place`.
pub fn wasm_placed(action: u64, place: RowPlace) {
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      for meta in guard.iter_mut() {
         if matches!(meta.owner, Owner::Wasm { action: id, child: None } if id == action) {
            meta.place = Some(place);
         }
      }
   }
   merge();
}

/// Wasm profile tab `tab` as a row that opens it for the message's author.
pub fn tab_added(tab: &WasmTab) {
   static NEXT: AtomicU64 = AtomicU64::new(1 << 56);
   let row = ActionMeta {
      id:          NEXT.fetch_add(1, Ordering::Relaxed),
      label:       tab.title.clone(),
      icon:        None,
      color:       None,
      #[cfg(x86_desktop)]
      asset:       None,
      danger:      false,
      priority:    tab.priority,
      has_visible: false,
      parent:      None,
      place:       None,
      owner:       Owner::Tab(tab.id),
      plugin:      String::new(),
      kind:        MenuTarget::Message,
   };
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.push(row);
   }
   merge();
}

pub fn tab_removed(tab: u64) {
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.retain(|meta| !matches!(meta.owner, Owner::Tab(id) if id == tab));
   }
   merge();
}

/// The author of the message in `json`, as Phoenix serialized it.
fn author_of(json: &str) -> Option<u64> {
   #[derive(serde::Deserialize)]
   struct Author {
      id: String,
   }

   #[derive(serde::Deserialize)]
   struct Message {
      author: Option<Author>,
   }

   serde_json::from_str::<Message>(json).ok()?.author?.id.parse().ok()
}

pub fn wasm_removed(action: u64) {
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.retain(|meta| !matches!(meta.owner, Owner::Wasm { action: id, .. } if id == action));
   }
   merge();
}

/// Rebuilds the menu's snapshot from both engines' actions.
fn merge() {
   let mut items = [&JS_ACTIONS, &WASM_ACTIONS]
      .iter()
      .filter_map(|list| list.read().ok().map(|list| list.clone()))
      .flatten()
      .collect::<Vec<_>>();
   items.sort_by_key(|item| (item.priority, item.id));
   let mut counts = [0_usize; KINDS];
   let mut secondary = false;
   for item in &items {
      counts[slot(item.kind)] += 1;
      secondary |= item.kind == MenuTarget::MessageToolbar && item.parent.is_some();
   }
   let len = items.len();
   if let Ok(mut guard) = ACTIONS.write() {
      *guard = items;
   }
   for (count, held) in counts.into_iter().zip(&ACTIVE_COUNT) {
      held.store(count, Ordering::Release);
   }
   if TOOLBAR_SECONDARY.swap(secondary, Ordering::AcqRel) != secondary {
      crate::mana_theme::request_apply();
   }
   // A row that just came or went is answered for again rather than from the
   // list it was registered with.
   ASKED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clear();
   LABELS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clear();
   if len > 0 {
      ensure_worker();
   }
}

/// Starts the action worker if none is running.
fn ensure_worker() {
   let mut tx = WORKER_TX.lock().unwrap_or_else(PoisonError::into_inner);
   if tx.is_none() {
      *tx = spawn_worker();
   }
}

/// Hands `press` to the action worker, and says so when none can take it.
fn send_press(click: PendingClick) {
   let user = phoenix_runtime::account::current_user();
   if !queue_press(QueuedPress { click, user }) {
      say_busy();
   }
}

fn say_busy() {
   phoenix_ui_desktop::toast("A plugin's menu action is still busy, try again");
}

/// Whether `press` reached an action worker, starting a new one when the
/// last failed to start or stopped.
fn queue_press(press: QueuedPress) -> bool {
   let mut tx = WORKER_TX.lock().unwrap_or_else(PoisonError::into_inner);
   let press = match tx.as_ref() {
      Some(worker) => {
         match worker.try_send(press) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(_)) => {
               log::warn!("context menu: {PRESS_QUEUE} presses already queued, dropping this one");
               return false;
            },
            Err(mpsc::TrySendError::Disconnected(press)) => press,
         }
      },
      None => press,
   };
   *tx = spawn_worker();
   let sent = tx
      .as_ref()
      .is_some_and(|worker| worker.try_send(press).is_ok());
   if !sent {
      log::warn!("context menu: no action worker to run the press");
   }
   sent
}

fn spawn_worker() -> Option<mpsc::SyncSender<QueuedPress>> {
   let (tx, rx) = mpsc::sync_channel::<QueuedPress>(PRESS_QUEUE);
   match std::thread::Builder::new()
      .name("sunbird-msg-act".to_owned())
      .spawn(move || {
         while let Ok(queued) = rx.recv() {
            if !queued.runs_for(phoenix_runtime::account::current_user()) {
               continue;
            }
            let on = queued.click.target.id();
            // One row's panic leaves the presses queued behind it to run.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_press(&queued))).is_err()
            {
               log::error!("context menu: a menu row press panicked");
               forget_answers(on);
            }
         }
      }) {
      Ok(_) => Some(tx),
      Err(err) => {
         log::warn!("context menu: action worker: {err}");
         None
      },
   }
}

/// Runs one press of a plugin's menu row.
fn run_press(queued: &QueuedPress) {
   let click = &queued.click;
   // Taking the engine can wait for a plugin's script to finish.
   let checked_engine = || {
      phoenix_runtime::engine()
         .filter(|_| queued.runs_for(phoenix_runtime::account::current_user()))
   };
   // A later menu may have cached another version of the message. With no copy
   // from the menu, the message may have been stored since it looked.
   let json = |id, channel| {
      click.message.as_deref().map_or_else(
         || json_or_ids(stored_message(id, channel), id, channel),
         str::to_owned,
      )
   };
   let owner = ACTIONS
      .read()
      .ok()
      .and_then(|actions| Some(actions.iter().find(|meta| meta.id == click.action)?.owner));
   let message = match click.target {
      Target::Message { id, channel } => Some((id, channel)),
      _ => None,
   };
   match (owner, message) {
      (Some(Owner::Wasm { action, child }), Some((id, channel))) => {
         if !phoenix_runtime::wasm_action_press(action, child, &json(id, channel), queued.user) {
            say_busy();
         }
      },
      (Some(Owner::Wasm { action, child }), None) => {
         let (kind, id) = (click.target.kind(), click.target.id());
         if !phoenix_runtime::wasm_menu_press(action, child, kind, id, queued.user) {
            say_busy();
         }
      },
      (Some(Owner::Tab(tab)), Some((id, channel))) => {
         match author_of(&json(id, channel)) {
            // Reading the message can outlast an account switch.
            _ if !queued.runs_for(phoenix_runtime::account::current_user()) => {},
            Some(user) => {
               if !phoenix_runtime::wasm_tab_opened(tab, user, TabOpener::Click(queued.user)) {
                  say_busy();
               }
            },
            None => phoenix_ui_desktop::toast("This message has no author to show"),
         }
      },
      (Some(Owner::Js), Some((id, channel))) => {
         if let Some(engine) = checked_engine() {
            crate::js::ui::invoke_message_action(
               &engine,
               click.action,
               id,
               channel,
               click.message.as_deref().map(str::to_owned),
            );
         }
      },
      (Some(Owner::Js), None) => {
         if let Some(engine) = checked_engine() {
            crate::js::ui::invoke_menu_action(
               &engine,
               click.action,
               click.target.kind(),
               click.target.id(),
            );
         }
      },
      // A profile tab's row is registered for the message menu
      // alone, so its press arrives with a message or not at all.
      (Some(Owner::Tab(_)), None) | (None, _) => {},
   }
   // A press can change the state a row's label and visibility read
   // from, so drop cached answers for this target immediately.
   forget_answers(click.target.id());
}

/// Drops message `on`'s visibility answers read from the caches; those keyed
/// to a captured copy stay.
fn forget_reads(on: u64) {
   ASKED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .invalidate_reads(on);
}

/// Drops the cached labels and visibility answers for target `on`.
fn forget_answers(on: u64) {
   LABELS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .invalidate_target(on);
   ASKED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .invalidate_target(on);
}

fn register_click(click: PendingClick) -> u64 {
   CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(click)
}

/// The live menu owns its row ids. Only a selection needs a pending click,
/// so a large submenu cannot evict the id of its own parent.
#[derive(Default)]
struct ItemIds {
   target: Option<Target>,
   tokens: HashMap<u64, u64>,
}

impl ItemIds {
   fn begin(&mut self, target: Target, actions: &[ActionMeta]) {
      if self.target != Some(target) {
         self.target = Some(target);
         self.tokens.clear();
      } else if self.tokens.len() > actions.len() {
         self
            .tokens
            .retain(|id, _| actions.iter().any(|a| a.id == *id));
      }
   }

   fn token(&mut self, action: u64) -> u64 {
      *self
         .tokens
         .entry(action)
         .or_insert_with(|| NEXT_CLICK_TOKEN.fetch_add(1, Ordering::Relaxed))
   }

   fn click(&self, token: u64) -> Option<PendingClick> {
      let target = self.target?;
      let (&action, _) = self.tokens.iter().find(|&(_, &id)| id == token)?;
      Some(PendingClick {
         action,
         target,
         message: None,
      })
   }
}

static ITEM_IDS: LazyLock<Mutex<ItemIds>> = LazyLock::new(Mutex::default);

unsafe extern "C" fn menu_action_callback(
   data: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if data.is_null() {
      return;
   }
   // SAFETY: `data` points to `RcInner::action_id` allocated by `alloc_rc_u64`.
   press(unsafe { ptr::read_unaligned(data) });
}

/// Runs the plugin action `token` stands for.
pub fn press(token: u64) {
   #[cfg(x86_desktop)]
   crate::chat_selection::picked();
   if crate::menus::press(token) {
      return;
   }
   let click = CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .map
      .get(&token)
      .cloned();
   match click {
      Some(click) => send_press(click),
      None => log::warn!("desktop context menu: a click on a row no longer kept"),
   }
}

/// Tells the plugin whose message toolbar button `token` stands for that it
/// was right- or middle-clicked. False when it doesn't listen.
#[cfg(x86_desktop)]
pub fn toolbar_context(token: u64, mouse: ContextButton) -> bool {
   let Some((action, id, channel)) = CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .map
      .get(&token)
      .and_then(|click| {
         match click.target {
            Target::Message { id, channel } => Some((click.action, id, channel)),
            _ => None,
         }
      })
   else {
      return false;
   };
   let owner = ACTIONS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find(|meta| meta.id == action)
      .map(|meta| meta.owner);
   let owner = match owner {
      Some(Owner::Wasm { action, .. }) => {
         let Some(owner) = phoenix_runtime::wasm_action_owner(action) else {
            return false;
         };
         Some(owner)
      },
      Some(Owner::Js) => None,
      Some(Owner::Tab(_)) | None => return false,
   };
   surface::context_pressed(action, owner, &ContextPress {
      place: ButtonPlace::Message,
      mouse,
      channel: Some(channel).filter(|&channel| channel != 0),
      message: Some(id),
   })
}

/// A plugin's button in the toolbar over a message.
#[cfg(x86_desktop)]
pub struct ToolbarButton {
   pub action:    u64,
   pub label:     String,
   pub icon:      u16,
   /// What [`press`] takes.
   pub token:     u64,
   pub secondary: Option<u64>,
}

#[cfg(x86_desktop)]
fn toolbar_target(message: u64) -> Target {
   Target::Message {
      id:      message,
      channel: crate::rows::channel(message).unwrap_or_default(),
   }
}

/// Both clicks belong to the same rendered message, even when another
/// toolbar is built before the user presses the button.
#[cfg(x86_desktop)]
fn secondary_click(parent: u64, target: Target, actions: &[ActionMeta]) -> Option<PendingClick> {
   let item = actions.iter().find(|item| {
      item.kind == MenuTarget::MessageToolbar
         && item.parent == Some(parent)
         && matches!(item.owner, Owner::Wasm { child: Some(0), .. })
   })?;
   Some(PendingClick {
      action: item.id,
      target,
      message: None,
   })
}

#[cfg(x86_desktop)]
pub struct EditButton {
   pub action: u64,
   pub label:  String,
   pub icon:   Option<&'static str>,
   /// What [`press`] takes.
   pub token:  u64,
}

/// Actions for the message being edited, in priority order.
#[cfg(x86_desktop)]
pub fn edit_buttons(message: u64) -> Vec<EditButton> {
   if active(MenuTarget::EditBox) == 0 {
      return Vec::new();
   }
   let target = toolbar_target(message);
   begin_rows(Building::Part);
   all_actions()
      .into_iter()
      .filter(|action| action.kind == MenuTarget::EditBox && action.parent.is_none())
      .filter(|action| is_action_visible(action, target, None))
      .map(|action| {
         EditButton {
            action: action.id,
            icon:   action.asset,
            token:  register_click(PendingClick {
               action: action.id,
               target,
               message: None,
            }),
            label:  action.label,
         }
      })
      .collect()
}

/// Visibility callbacks can change registrations, so release the lock first.
#[cfg(x86_desktop)]
fn all_actions() -> Vec<ActionMeta> {
   ACTIONS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
}

/// The buttons plugins show in the toolbar over `message`.
#[cfg(x86_desktop)]
pub fn toolbar_buttons(message: u64) -> Vec<ToolbarButton> {
   if active(MenuTarget::MessageToolbar) == 0 {
      return Vec::new();
   }
   let actions = all_actions();
   let target = toolbar_target(message);
   begin_rows(Building::Part);
   actions
      .iter()
      .filter(|action| action.kind == MenuTarget::MessageToolbar && action.parent.is_none())
      .filter(|action| {
         !phoenix_runtime::plugin_shelf::is_hidden(
            phoenix_runtime::plugin_shelf::Buttons::Message,
            &action.plugin,
         )
      })
      .filter(|action| is_action_visible(action, target, None))
      .filter_map(|action| {
         Some(ToolbarButton {
            action:    action.id,
            secondary: secondary_click(action.id, target, &actions).map(register_click),
            label:     action.label.clone(),
            // The toolbar draws numbers, but no pictures by address.
            icon:      action
               .icon
               .as_deref()
               .filter(|icon| !crate::mana_icons::is_picture(icon))
               .and_then(|icon| map_icon(Some(icon)))
               .or_else(|| map_icon(None))?,
            token:     register_click(PendingClick {
               action: action.id,
               target,
               message: None,
            }),
         })
      })
      .collect()
}

/// The plugins with a button over messages and its icon, by name.
pub fn toolbar_owners() -> Vec<(String, Option<phoenix_runtime::IconSpec>)> {
   let mut owners = ACTIONS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|action| action.kind == MenuTarget::MessageToolbar && action.parent.is_none())
      .filter(|action| !action.plugin.is_empty())
      .map(|action| {
         (
            action.plugin.clone(),
            crate::mana_icons::spec(action.icon.as_deref()),
         )
      })
      .collect::<Vec<_>>();
   owners.sort_by(|(a, _), (b, _)| a.cmp(b));
   owners.dedup_by(|(a, _), (b, _)| a == b);
   owners
}

/// Message `message_id` as the menu found it stored, or only its ids.
fn stored_message_json(message_id: u64, channel_id: u64) -> String {
   // The menu's own lookup, so a miss isn't read again for every row.
   let copy = lookup_once(&STORED, message_id, std::time::Instant::now(), || {
      stored_message(message_id, channel_id).map(MessageCopy::new)
   });
   json_or_ids(copy.map(|copy| copy.to_string()), message_id, channel_id)
}

/// `json`, or without it an object of only the message's ids.
fn json_or_ids(json: Option<String>, message_id: u64, channel_id: u64) -> String {
   crate::bodies::flagged(ids_or(json, message_id, channel_id), message_id)
}

fn ids_or(json: Option<String>, message_id: u64, channel_id: u64) -> String {
   #[derive(serde::Serialize)]
   struct Ids {
      id:         String,
      channel_id: String,
   }
   json.unwrap_or_else(|| {
      serde_json::to_string(&Ids {
         id:         message_id.to_string(),
         channel_id: channel_id.to_string(),
      })
      .unwrap_or_default()
   })
}

/// Message `message_id` as its row last rendered it, else as Phoenix's
/// message store holds it.
fn stored_message(message_id: u64, channel_id: u64) -> Option<String> {
   crate::rows::json(message_id)
      .map(|json| json.to_string())
      .or_else(|| crate::js::ui::stored_message(channel_id, message_id))
}

/// Mana's icon names in id order, from [`icon_names`].
static ICON_NAMES: OnceLock<Vec<String>> = OnceLock::new();

/// `icon`'s name in the running build's Mana set, as [`map_icon`] reads it.
pub fn mana_name(icon: &str) -> Option<&'static str> {
   let id = map_icon(Some(icon))?;
   ICON_NAMES.get()?.get(usize::from(id)).map(String::as_str)
}

/// Every icon name of the running build, in order.
pub fn mana_names() -> &'static [String] {
   ICON_NAMES.get().map_or(&[], Vec::as_slice)
}

/// The Mana icon `id` names, as [`map_icon`] numbers them.
pub fn icon_name(id: u16) -> Option<&'static str> {
   ICON_NAMES.get()?.get(usize::from(id)).map(String::as_str)
}

/// The id of the Mana icon `name`, as Discord writes it (`UserCircle`).
pub fn icon_id(name: &str) -> Option<u16> {
   let at = ICON_NAMES
      .get()?
      .binary_search_by(|probe| probe.as_str().cmp(name))
      .ok()?;
   u16::try_from(at).ok()
}

/// A plugin's icon as a Mana icon id: `res://ic_mana_angle_brackets` is
/// `AngleBrackets`. SVG sources and picture addresses are drawn by
/// [`crate::mana_icons`]. Without an icon, the puzzle piece mobile shows too.
pub fn map_icon(icon: Option<&str>) -> Option<u16> {
   if let Some(own) = icon.and_then(crate::mana_icons::own) {
      return own;
   }
   if ICON_NAMES.get().is_none() {
      return legacy_icon(icon?);
   }
   let id = icon_id;
   let Some(icon) = icon else {
      return id("PuzzlePiecePlus");
   };
   let snake = icon.rsplit('/').next().unwrap_or(icon);
   let snake = snake.strip_prefix("ic_mana_").unwrap_or(snake);
   let camel: String = snake
      .split('_')
      .map(|word| {
         let mut chars = word.chars();
         chars.next().map_or_else(String::new, |first| {
            first.to_ascii_uppercase().to_string() + chars.as_str()
         })
      })
      .collect();
   id(&camel)
      .or_else(|| id(alias(snake)?))
      .or_else(|| id("PuzzlePiecePlus"))
}

/// The icon Mana names differently from mobile's drawable.
fn alias(icon: &str) -> Option<&'static str> {
   if icon.contains("delete") || icon.contains("trash") {
      Some("Trash")
   } else if icon.contains("copy_id") {
      Some("Id")
   } else if icon.contains("link") {
      Some("Link")
   } else if icon.contains("copy") || icon.contains("code") {
      Some("Copy")
   } else {
      None
   }
}

/// Mana icon ids seen on 2026-11 Windows builds, for a build whose icon table
/// isn't found.
fn legacy_icon(icon: &str) -> Option<u16> {
   if icon.contains("delete") || icon.contains("trash") {
      Some(0x280)
   } else if icon.contains("copy_id") || icon.contains("id") {
      Some(0x15B)
   } else if icon.contains("link") {
      Some(0x177)
   } else if icon.contains("copy") || icon.contains("angle_brackets") || icon.contains("code") {
      Some(0x099)
   } else {
      None
   }
}

/// Locates and hooks `MessageContextMenu` from `DllMain`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("menu::icon_names", || icon_names(image)) {
      Ok(names) => {
         let _ = ICON_NAMES.set(names);
      },
      Err(err) => log::warn!("desktop context menu: {err}, menu icons from the built-in list"),
   }
   if !crate::X86_CODE {
      #[cfg(arm64_desktop)]
      arm64::install(image, ix);
      return;
   }
   let menu = match crate::located::MESSAGE_CONTEXT_MENU.get(ix) {
      Ok(menu) => menu,
      Err(err) => {
         log::warn!("desktop context menu: {err}, skipping");
         return;
      },
   };

   // SAFETY: runs from `prepare` before Discord threads execute;
   // `build_context_menu_detour` matches `MessageContextMenu`'s 8-arg sret ABI.
   let Some(orig_build) = (unsafe {
      crate::hook::<BuildMenuFn>(
         image,
         menu.build_fn,
         build_context_menu_detour as *const () as usize,
         "desktop context menu: hook failed",
      )
   }) else {
      return;
   };

   // SAFETY: every address was validated by `menu::message_context_menu`.
   let syms = unsafe {
      MenuSymbols {
         orig_build:        Some(orig_build),
         msg_ptr_offset:    menu.message,
         msg_id_offset:     menu.message_id_offset,
         channel_id_offset: menu.message_channel_offset,
         props_new:         std::mem::transmute::<usize, PropsNewFn>(menu.props_new),
         with_id:           std::mem::transmute::<usize, WithIdFn>(menu.with_id),
         with_icon:         std::mem::transmute::<usize, WithIconFn>(menu.with_icon),
         with_color:        menu
            .with_color
            .map(|func| std::mem::transmute::<usize, WithColorFn>(func)),
         vec_push:          VecPusher::new(menu.vec_push),
         item_align:        message_item_align(ix),
         separator_tag:     Some(layout::MENU_ITEM_SEPARATOR_TAG),
         layout:            menu.layout,
         id_offset:         None,
         label_offset:      None,
         submenu:           submenu(ix),
      }
   };
   let syms = MenuSymbols {
      id_offset: inline_id_offset(&syms),
      label_offset: label_offset(&syms),
      ..syms
   };
   let _ = MENU_SYMS.set(syms);
   match crate::located::get("menu::message_extras", || message_extras(ix, menu.build_fn)) {
      Ok(extras) => {
         let _ = EXTRAS.set(extras);
      },
      Err(err) => log::warn!("desktop context menu: {err}, no image or link menu rows"),
   }
   log::info!(
      "desktop context menu: hooked MessageContextMenu @ {:#x} (msg +{:#x}, id +{:#x}, ch +{:#x}) \
       {:x?}",
      menu.build_fn,
      menu.message,
      menu.message_id_offset,
      menu.message_channel_offset,
      menu.layout,
   );
   match crate::located::get("menu::mute_labels", || mute_labels(ix)) {
      Ok(labels) => {
         let _ = MUTE_LABELS.set(labels);
      },
      Err(err) => log::warn!("desktop context menu: {err}, no rows beside Mute Channel"),
   }
   install_target_menus(image, ix);
   install_button_menus(image, ix);
   #[cfg(x86_desktop)]
   install_dropdown(image, ix);
}

/// Tells the `menus` surface which menus take rows, once every menu's hook has
/// been tried.
pub fn report_hooked() {
   if MENU_SYMS.get().is_none() {
      return;
   }
   crate::menus::set_hooked(crate::menus::Hooked {
      message:       true,
      extras:        EXTRAS.get().is_some(),
      user:          TARGET_ORIG[0].get().is_some(),
      user_location: USER_LOCATION.get().is_some(),
      channel:       TARGET_ORIG[1].get().is_some(),
      group_dm:      TARGET_ORIG[3].get().is_some(),
      guild:         TARGET_ORIG[2].get().is_some(),
      folder:        TARGET_ORIG[4].get().is_some(),
      guild_header:  dropdown_hooked(),
      search_result: SEARCH_MENU.get().is_some(),
   });
}

/// The `search-result` target of the search result menu on `captured`.
fn search_opened(captured: &Captured) -> crate::menus::Opened {
   let (message, mut context) = message_context(captured);
   if let Some(author) = message.pointer("/author/id").filter(|id| id.is_string()) {
      context.insert("author_id".to_owned(), author.clone());
   }
   context.insert("message".to_owned(), message);
   crate::menus::Opened {
      targets: vec!["search-result"],
      key:     captured.target.id(),
      context: serde_json::Value::Object(context).to_string(),
   }
}

/// The message `captured` holds, else the one stored, and a menu context with
/// its ids.
fn message_context(
   captured: &Captured,
) -> (serde_json::Value, serde_json::Map<String, serde_json::Value>) {
   let id = captured.target.id();
   let channel = match captured.target {
      Target::Message { channel, .. } => channel,
      _ => 0,
   };
   let message = captured
      .json
      .as_ref()
      .map_or_else(
         || serde_json::from_str(&stored_message_json(id, channel)),
         |json| serde_json::from_str(json),
      )
      .unwrap_or(serde_json::Value::Null);
   let mut context = serde_json::Map::new();
   context.insert("message_id".to_owned(), id.to_string().into());
   context.insert("channel_id".to_owned(), channel.to_string().into());
   (message, context)
}

/// The chat menu's item alignment. Double-tap actions press Discord's own rows
/// through the same hook, so a build where it doesn't decode only loses the
/// plugin rows.
fn message_item_align(ix: &crate::located::LazyIndex<'_>) -> Option<usize> {
   crate::located::MESSAGE_ITEM_ALIGN
      .get(ix)
      .inspect_err(|err| log::warn!("desktop context menu: {err}, no plugin rows on messages"))
      .ok()
}

/// Hooks the message menu of search results. It builds rows with the chat
/// menu's constructors, so it installs after [`install`].
pub fn install_search_menu(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if MENU_SYMS.get().is_none() {
      log::warn!("desktop context menu: the message menu isn't hooked, no rows on search results");
      return;
   }
   let menu = match crate::located::SEARCH_RESULT_MENU.get(ix) {
      Ok(menu) => menu,
      Err(err) => {
         log::warn!("desktop context menu: {err}, no rows on search results");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute; the builder
   // returns `Vec<MenuItem>` through its return slot and takes at most eight
   // arguments, which `menu::search_result_menu` checked, and the detour
   // forwards all eight.
   if let Some(orig) = unsafe {
      crate::hook::<BuildMenuFn>(
         image,
         menu.build,
         search_menu_detour as *const () as usize,
         "desktop context menu: search result menu hook failed",
      )
   } {
      let _ = SEARCH_MENU.set(SearchMenuHook {
         original:          orig,
         message_id_offset: menu.message_id_offset,
         channel_id_offset: menu.channel_id_offset,
         item_align:        menu.item_align,
      });
   }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn search_menu_detour(
   sret: *mut RawMenuVec,
   message: *const c_void,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec {
   let Some(hook) = SEARCH_MENU.get() else {
      return sret;
   };
   let syms = MENU_SYMS.get();
   let surface = crate::menus::wanted_on("search-result");
   // Read before the builder runs, which may drop the message.
   let captured = syms
      .filter(|_| (surface || active(MenuTarget::Message) > 0) && !message.is_null())
      .and_then(|_| {
         let message = message.cast::<u8>();
         // SAFETY: `message` is the live `Message` the result is for; both
         // offsets come from Discord's `Message` serializer, and the builder
         // reads both off it.
         let (id, channel) = unsafe {
            (
               message
                  .add(hook.message_id_offset)
                  .cast::<u64>()
                  .read_unaligned(),
               message
                  .add(hook.channel_id_offset)
                  .cast::<u64>()
                  .read_unaligned(),
            )
         };
         // No message predates its channel; only timestamp bits order ids.
         (id != 0 && channel != 0 && id >> 22 >= channel >> 22).then(|| {
            // SAFETY: as above.
            let json = unsafe { remember_message(message, id, MessageMenu::Search) };
            Captured {
               target: Target::Message { id, channel },
               json,
            }
         })
      });
   // SAFETY: forwards all arguments verbatim to the original menu builder.
   let out = unsafe { (hook.original)(sret, message, a2, a3, s0, s1, s2, s3) };
   if let (Some(syms), Some(captured)) = (syms, captured)
      && holds_menu(sret, syms.layout.size)
      && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         let menu = MenuRows::Native(syms);
         let opened = surface.then(|| search_opened(&captured));
         let rest = if active(MenuTarget::Message) > 0 {
            place_rows(
               syms,
               hook.item_align,
               sret,
               captured.target,
               captured.json.as_ref(),
            )
         } else {
            Vec::new()
         };
         let left = surface_rows(menu, sret, opened.as_ref());
         append_rows(syms, sret, rest);
         append_surface_rows(menu, sret, &left);
      }))
      .is_err()
   {
      log::warn!("desktop context menu: adding rows to a search result menu panicked");
   }
   out
}

/// Whether `vec` reads as a `Vec` of `item_size`-byte items aligned to
/// `item_align`, so `vec_push` is never handed garbage. An empty one is.
///
/// # Safety
/// `vec` must be non-null and point at readable memory of `RawMenuVec`'s size.
unsafe fn menu_vec_sane(vec: *const RawMenuVec, item_size: usize, item_align: usize) -> bool {
   if !vec.is_aligned() {
      return false;
   }
   // SAFETY: aligned, and readable per the caller.
   let RawMenuVec { cap, ptr, len } = unsafe { vec.read() };
   len <= cap
      && !ptr.is_null()
      && ptr.addr().is_multiple_of(item_align.max(align_of::<u64>()))
      && cap
         .checked_mul(item_size)
         .is_some_and(|bytes| isize::try_from(bytes).is_ok())
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn build_context_menu_detour(
   sret: *mut RawMenuVec,
   input: *const c_void,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec {
   let Some(syms) = MENU_SYMS.get() else {
      return sret;
   };

   // Read `message_id` and `channel_id` BEFORE calling `orig_build`, because
   // `MessageContextMenu` takes `input` by value and drops it before returning.
   let surface = crate::menus::wanted();
   let wanted = active(MenuTarget::Message) > 0 || double_click::pending() || surface;
   let captured = (wanted && !input.is_null()).then(|| {
      // SAFETY: `input` is a live `MessageContextMenuInput`; offsets were
      // decoded from `MessageContextMenu` and its permission check callee.
      unsafe {
         let bytes = input.cast::<u8>();
         let id = bytes.add(syms.msg_id_offset).cast::<u64>().read_unaligned();
         let msg_ptr = bytes
            .add(syms.msg_ptr_offset)
            .cast::<*const u8>()
            .read_unaligned();
         if msg_ptr.is_null() {
            lose_message(MessageMenu::Chat);
            Captured {
               target: Target::Message { id, channel: 0 },
               json:   None,
            }
         } else {
            let json = remember_message(msg_ptr, id, MessageMenu::Chat);
            let channel = msg_ptr
               .add(syms.channel_id_offset)
               .cast::<u64>()
               .read_unaligned();
            Captured {
               target: Target::Message { id, channel },
               json,
            }
         }
      }
   });
   let message_id = captured.as_ref().map_or(0, |captured| captured.target.id());
   let opened = captured
      .as_ref()
      .filter(|_| surface && message_id != 0)
      .map(|captured| {
         // SAFETY: `input` is still live here, as above.
         unsafe { message_opened(input.cast(), captured) }
      });

   let Some(orig_build) = syms.orig_build else {
      return sret;
   };
   // SAFETY: forwards all arguments verbatim to the original menu builder.
   let out = unsafe { orig_build(sret, input, a2, a3, s0, s1, s2, s3) };

   if !sret.is_null()
      && let Some(press) = double_click::take_press(message_id)
      && std::panic::catch_unwind(|| press_item(syms, sret, &press)).unwrap_or(false)
   {
      double_click::pressed(message_id);
      return out;
   }
   if !sret.is_null() && double_click::hidden(message_id) {
      // SAFETY: `sret` is the builder's `Vec<MenuItem>`; see `press_item`.
      unsafe { (*sret).len = 0 };
      return out;
   }

   let Some(captured) = captured.filter(|_| message_id != 0) else {
      return out;
   };
   if !holds_menu(sret, syms.layout.size) {
      return out;
   }

   let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      let rest = if active(MenuTarget::Message) > 0
         && let Some(item_align) = syms.item_align
      {
         place_rows(
            syms,
            item_align,
            sret,
            captured.target,
            captured.json.as_ref(),
         )
      } else {
         Vec::new()
      };
      let left = surface_rows(MenuRows::Native(syms), sret, opened.as_ref());
      append_rows(syms, sret, rest);
      append_surface_rows(MenuRows::Native(syms), sret, &left);
   }));
   out
}

/// The longest string read out of a menu's input.
const READ_MAX: usize = 8192;

/// The UTF-8 text at `ptr`, `len` bytes, when both look like a string.
///
/// # Safety
///
/// A non-null `ptr` points to `len` readable bytes.
unsafe fn read_text(ptr: *const u8, len: usize) -> Option<String> {
   if ptr.is_null() || len == 0 || len > READ_MAX {
      return None;
   }
   // SAFETY: the caller's `ptr` holds `len` bytes.
   let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
   std::str::from_utf8(bytes).ok().map(str::to_owned)
}

/// Whether `url` names a picture file, as the links of embed pictures do.
fn image_link(url: &str) -> bool {
   let path = url.split(['?', '#']).next().unwrap_or(url);
   let Some((_, extension)) = path.rsplit_once('.') else {
      return false;
   };
   ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp"]
      .iter()
      .any(|known| extension.eq_ignore_ascii_case(known))
}

/// The `menus` targets of the message menu `input` is for: the message, and
/// the link or image in it the menu opened on.
///
/// # Safety
///
/// `input` is the live `MessageContextMenuInput`.
unsafe fn message_opened(input: *const u8, captured: &Captured) -> crate::menus::Opened {
   let mut targets = vec!["message"];
   let (message, mut context) = message_context(captured);
   if let Some(extras) = EXTRAS.get() {
      let word = |offset: isize| -> u64 {
         // SAFETY: `offset` is a field of `input` `sigs` decoded.
         unsafe { input.offset(offset).cast::<u64>().read_unaligned() }
      };
      let mut link = None;
      if word(extras.link) != u64::MAX {
         #[expect(
            clippy::cast_possible_truncation,
            reason = "pointer-sized fields of this 64-bit process"
         )]
         let ptr = ptr::with_exposed_provenance::<u8>(word(extras.link + 8) as usize);
         let len = usize::try_from(word(extras.link + 0x10)).unwrap_or(usize::MAX);
         // SAFETY: a set link is a `&str` at these fields.
         if let Some(url) = unsafe { read_text(ptr, len) } {
            // SAFETY: the kind byte follows the `&str`.
            let kind = unsafe { input.offset(extras.link + 0x18).read() };
            targets.push("link");
            link = Some(url.clone());
            context.insert("url".to_owned(), url.into());
            context.insert("link_kind".to_owned(), kind.into());
         }
      }
      // The attachment the menu is on: an upload, or the picture of an embed.
      // Discord's "Copy Media Link" prefers its URL over the link's.
      #[expect(clippy::cast_possible_truncation, reason = "pointer-sized fields of this 64-bit process")]
      let attachment = ptr::with_exposed_provenance::<u8>(word(extras.attachment) as usize);
      let attachment_url = (!attachment.is_null())
         .then(|| {
            // SAFETY: a set attachment pointer is a live attachment with the
            // kind and URL `sigs` decoded.
            unsafe {
               let kind = attachment
                  .offset(extras.attachment_kind)
                  .cast::<u32>()
                  .read_unaligned();
               let len = attachment
                  .offset(extras.attachment_url_len)
                  .cast::<usize>()
                  .read_unaligned();
               let ptr = attachment
                  .offset(extras.attachment_url_len - 8)
                  .cast::<*const u8>()
                  .read_unaligned();
               (kind & !1 != 2).then(|| read_text(ptr, len)).flatten()
            }
         })
         .flatten();
      if word(extras.media) != u64::MAX - 1 {
         targets.push("image");
         if let Some(url) = attachment_url {
            context.insert("src".to_owned(), url.into());
         }
      } else if let Some(url) = attachment_url
         .filter(|url| image_link(url))
         .or_else(|| link.filter(|url| image_link(url)))
      {
         // Uploaded GIFs and embed pictures leave the media field unset; the
         // picture is the attachment the menu is on, or else its link.
         targets.push("image");
         context.insert("src".to_owned(), url.into());
      }
   }
   if let Some(emoji) = crate::emoji_press::told(captured.target.id(), Some(captured.target.id())) {
      context.insert("emoji".to_owned(), emoji);
   }
   context.insert("message".to_owned(), message);
   crate::menus::Opened {
      targets,
      key: captured.target.id(),
      context: serde_json::Value::Object(context).to_string(),
   }
}

/// The `menus` targets of the user, channel, server or folder menu `KIND`
/// builds on
/// `id`; `options` is the user menu's options.
fn target_opened(kind: usize, id: u64, options: u64) -> crate::menus::Opened {
   /// Discord's channel type.
   const GROUP_DM: u16 = 3;
   let mut context = serde_json::Map::new();
   let mut targets = Vec::with_capacity(2);
   match kind {
      0 => {
         targets.push("user");
         context.insert("user_id".to_owned(), id.to_string().into());
         #[expect(clippy::cast_possible_truncation, reason = "pointer-sized fields of this 64-bit process")]
         let options = ptr::with_exposed_provenance::<u8>(options as usize);
         if let Some(at) = USER_LOCATION.get()
            && !options.is_null()
         {
            // SAFETY: `options` is the user menu's options struct, which holds
            // the location `Option<&str>` at the offset `sigs` decoded.
            let location = unsafe {
               let ptr = options.offset(at.offset).cast::<*const u8>().read_unaligned();
               let len = options
                  .offset(at.offset + 8)
                  .cast::<usize>()
                  .read_unaligned();
               if len <= 64 { read_text(ptr, len) } else { None }
            };
            if let Some(location) = location {
               targets.extend(crate::menus::user_target(&location));
               context.insert("location".to_owned(), location.into());
            }
         }
      },
      // A group DM is a channel with a menu of its own.
      1 | 3 => {
         targets.push("channel");
         context.insert("channel_id".to_owned(), id.to_string().into());
         let typed = ["thread", "dm", "gdm", "category"]
            .iter()
            .any(|target| crate::menus::wanted_on(target));
         let channel_type = || {
            if kind == 3 {
               Some(GROUP_DM)
            } else {
               crate::menus::channel_type(id)
            }
         };
         if typed && let Some(channel_type) = channel_type() {
            targets.extend(crate::menus::channel_target(channel_type));
            context.insert("type".to_owned(), channel_type.into());
         }
      },
      4 => {
         targets.push("folder");
         context.insert("folder_id".to_owned(), id.to_string().into());
         if crate::menus::wanted_on("folder") {
            let guilds = crate::menus::folder_guilds(id)
               .iter()
               .map(u64::to_string)
               .collect::<Vec<_>>();
            context.insert("guild_ids".to_owned(), guilds.into());
         }
      },
      _ => {
         targets.push("guild");
         context.insert("guild_id".to_owned(), id.to_string().into());
      },
   }
   crate::menus::Opened {
      targets,
      key: id,
      context: serde_json::Value::Object(context).to_string(),
   }
}

/// The person, channel, server and group DM menus' item alignments, `None`
/// for one on the message menu's items or whose alignment didn't decode.
fn target_aligns(ix: &crate::located::LazyIndex<'_>) -> [Option<usize>; 4] {
   crate::located::TARGET_ALIGNS
      .get(ix)
      .inspect_err(|err| log::warn!("desktop context menu: {err}"))
      .map_or([None; 4], |aligns| {
         [
            ("person", aligns.user),
            ("channel", aligns.channel),
            ("server", aligns.guild),
            ("group dm", aligns.group_dm),
         ]
         .map(|(what, align)| {
            align
               .inspect_err(|err| {
                  log::warn!("desktop context menu: no rows on the {what} menu: {err}");
               })
               .ok()
               .flatten()
         })
      })
}

/// Hooks the menus on a person, a channel, a server and a folder, which need
/// the message menu's item constructors, so this runs after them.
#[expect(clippy::too_many_lines, reason = "one pass over every target menu and its hooks")]
fn install_target_menus(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let menus = match crate::located::TARGET_MENUS.get(ix) {
      Ok(menus) => menus,
      Err(err) => {
         log::warn!("desktop context menu: {err}, no rows on people or channels");
         return;
      },
   };
   match crate::located::get("menu::message_item_drop", || message_item_drop(ix, &menus)) {
      // SAFETY: `sigs` found it as what a menu's rows step drops one of its
      // items with, which takes the item's address.
      Ok(drop) => {
         let _ = ITEM_DROP.set(unsafe { std::mem::transmute::<usize, ItemDropFn>(drop) });
      },
      Err(err) => log::warn!("desktop context menu: {err}, Discord's rows stay"),
   }
   let folder = menus.folder.as_ref();
   // Read before the user menu's builder is hooked: the locator decodes its
   // code, which the hook overwrites.
   let user_location = match &menus.user {
      Ok(user) => crate::located::get("menu::user_location", || user_location(ix, user.named())),
      Err(err) => Err(err.clone()),
   };
   // A menu on items of its own adds rows only where their alignment decodes.
   // One that doesn't is dropped here, so it can't keep a rows step it shares
   // with another menu from being hooked.
   let [user, channel, guild, group_dm] = target_aligns(ix);
   let menus = [
      ("person", &menus.user, user),
      ("channel", &menus.channel, channel),
      ("server", &menus.guild, guild),
      ("group dm", &menus.group_dm, group_dm),
   ]
   .map(|(what, menu, align)| {
      menu
         .as_ref()
         .inspect_err(|err| log::warn!("desktop context menu: no rows on the {what} menu: {err}"))
         .ok()
         .filter(|menu| menu.items.is_none() || align.is_some())
         .map(|menu| (what, *menu, align))
   });
   // The rows steps come first: without one a builder's detour has nothing to
   // append to. Windows shares one or two steps across the three menus while
   // Linux can compile one per menu, and ShadowHook refuses a second hook on
   // one address, so each distinct step is hooked once.
   let mut unique = menus
      .iter()
      .flatten()
      .map(|(_, menu, _)| menu.rows)
      .collect::<Vec<_>>();
   unique.sort_unstable();
   unique.dedup();
   let row_detours = [
      rows_detour::<0> as *const () as usize,
      rows_detour::<1> as *const () as usize,
      rows_detour::<2> as *const () as usize,
      rows_detour::<3> as *const () as usize,
   ];
   let mut hooked_rows = Vec::with_capacity(unique.len());
   let items_of = |step: usize| {
      menus
         .iter()
         .flatten()
         .find(|(_, menu, _)| menu.rows == step)
         .and_then(|(_, menu, align)| Some((menu.items?, (*align)?)))
   };
   for (slot, &step) in unique.iter().enumerate() {
      if let Some((items, align)) = items_of(step) {
         let Some(rows) = item_rows(image, Some(slot), &items, align) else {
            continue;
         };
         let _ = ROWS_ITEMS[slot].set(rows);
      }
      // SAFETY: runs from `prepare` before Discord threads execute; the detour
      // matches the step's sret ABI and forwards every argument.
      if let Some(rows) = unsafe {
         crate::hook_sret::<MenuRowsFn>(
            image,
            step,
            row_detours[slot],
            "desktop context menu: menu rows hook failed",
         )
      } {
         let _ = ROWS_ORIG[slot].set(rows);
         hooked_rows.push((step, slot));
      }
   }
   for (kind, menu) in menus.into_iter().enumerate() {
      if let Some((what, menu, _)) = menu
         && let Some(&(_, slot)) = hooked_rows.iter().find(|&&(addr, _)| addr == menu.rows)
      {
         if let Some((start, end)) = menu.model.and_then(|model| model.submenu) {
            let _ = SUBMENU_ITEMS.set((start, end));
         }
         let rows = BuilderRows::Step(slot);
         hook_builder(image, kind, what, menu.build, menu.id_arg, rows);
      }
   }
   if let Ok(Some(menu)) =
      folder.inspect_err(|err| log::warn!("desktop context menu: no folder menu: {err}"))
      // Its items are the server menu's, so they align the same.
      && let Some(align) = guild
      && let Some(rows) = item_rows(image, None, &menu.items, align)
   {
      let rows = BuilderRows::Returned(rows);
      hook_builder(image, 4, "folder", menu.build, menu.id_arg, rows);
   }
   if TARGET_ORIG[0].get().is_some() {
      match user_location {
         // The detour forwards the first stack argument as `s0`.
         Ok(location) if location.arg == 4 => {
            let _ = USER_LOCATION.set(location);
         },
         Ok(location) => {
            log::warn!(
               "desktop context menu: user menu options in argument {}, no user list rows",
               location.arg
            );
         },
         Err(err) => log::warn!("desktop context menu: {err}, no user list rows"),
      }
   }
}

/// Hooks the `what` menu's builder with `target_detour::<kind>`.
fn hook_builder(
   image: &Image<'static>,
   kind: usize,
   what: &str,
   build: usize,
   id_arg: usize,
   rows: BuilderRows,
) {
   let detours = [
      target_detour::<0> as *const () as usize,
      target_detour::<1> as *const () as usize,
      target_detour::<2> as *const () as usize,
      target_detour::<3> as *const () as usize,
      target_detour::<4> as *const () as usize,
   ];
   // SAFETY: installed before Discord threads run. The locator checked
   // that the builder fits the eight arguments the detour forwards.
   if let Some(orig) = unsafe {
      crate::hook_sret::<BuildTargetFn>(
         image,
         build,
         detours[kind],
         &format!("desktop context menu: {what} menu hook failed"),
      )
   } {
      let _ = TARGET_ORIG[kind].set(Builder {
         build: orig,
         id_arg,
         rows,
      });
      log::info!("desktop context menu: hooked the {what} menu @ {build:#x}");
   }
}

/// Hooks what [`ItemMenu`] rows need to be clicked and opened.
fn item_rows(
   image: &Image<'static>,
   slot: Option<usize>,
   items: &ItemMenu,
   align: usize,
) -> Option<ItemRows> {
   let new = crate::sret_wrap(items.new).ok()?;
   let text = crate::sret_wrap(items.text).ok()?;
   if !hook_select(image, items) {
      return None;
   }
   let submenu = items
      .style
      .submenu
      .filter(|submenu| slot.is_some_and(|slot| hook_submenu(image, slot, submenu.build)));
   let menu = ItemMenu {
      new,
      text,
      style: ItemStyle {
         submenu,
         ..items.style
      },
      ..*items
   };
   Some(ItemRows {
      label_offset: item_label_offset(&menu),
      menu,
      align,
      icons: false,
   })
}

/// Whether the menu under a server's name takes rows.
#[cfg_attr(
   not(x86_desktop),
   allow(clippy::missing_const_for_fn, reason = "reads a hook on x86")
)]
fn dropdown_hooked() -> bool {
   #[cfg(x86_desktop)]
   return DROPDOWN_ITEMS_ORIG.get().is_some();
   #[cfg(not(x86_desktop))]
   false
}

/// Hooks the menu under a server's name, which shows the server's rows too. It
/// needs the item type of the right-click menu, so this runs after that one.
#[cfg(x86_desktop)]
fn install_dropdown(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let Some(rows) = ROWS_ITEMS.iter().find_map(OnceLock::get) else {
      return;
   };
   let dropdown = match crate::located::SERVER_DROPDOWN.get(ix) {
      Ok(dropdown) => dropdown,
      Err(err) => {
         log::warn!("desktop context menu: {err}, no rows under the server's name");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute; `sigs`
   // checked both functions take the arguments the detours forward.
   unsafe {
      let Some(click) = crate::hook::<DropdownClickFn>(
         image,
         dropdown.click,
         dropdown_click_detour as *const () as usize,
         "desktop context menu: server dropdown click hook failed",
      ) else {
         return;
      };
      let _ = DROPDOWN_CLICK_ORIG.set(click);
      // Its submenus come from a handler of their own. Without it, plugin
      // submenus go flat.
      let submenu = dropdown.submenu.and_then(|build| {
         crate::hook_sret::<ItemSubmenuFn>(
            image,
            build,
            dropdown_submenu_detour as *const () as usize,
            "desktop context menu: server dropdown submenu hook failed",
         )
      });
      let opens = submenu.is_some_and(|submenu| DROPDOWN_SUBMENU_ORIG.set(submenu).is_ok());
      let _ = DROPDOWN_ROWS.set(ItemRows {
         menu:         ItemMenu {
            style: ItemStyle {
               submenu: rows.menu.style.submenu.filter(|_| opens),
               ..rows.menu.style
            },
            ..rows.menu
         },
         align:        rows.align,
         label_offset: rows.label_offset,
         icons:        true,
      });
      if let Some(items) = crate::hook_sret::<DropdownItemsFn>(
         image,
         dropdown.items,
         dropdown_items_detour as *const () as usize,
         "desktop context menu: server dropdown hook failed",
      ) {
         let _ = DROPDOWN_ITEMS_ORIG.set(items);
      }
   }
}

/// The server a server's name menu is for, given the third argument of the
/// function that makes its items. 2.0.101652 inlines that function's callers
/// into one that takes no such argument: its second has a reference to the ID
/// among its first words, a local beside itself.
///
/// # Safety
/// `cx` is the second argument, four words at least.
#[cfg(x86_desktop)]
unsafe fn dropdown_server(guild: u64, cx: *const usize) -> Option<u64> {
   /// Addresses and lengths are less than the ID of any server.
   const LEAST: u64 = 1 << 52;
   const NEAR: usize = 0x1000;
   if guild >= LEAST {
      return Some(guild);
   }
   if cx.is_null() || !cx.is_aligned() {
      return None;
   }
   (0..4).find_map(|word| {
      // SAFETY: one of the caller's four words.
      let at = unsafe { cx.add(word).read() };
      if at.abs_diff(cx.addr()) > NEAR || !at.is_multiple_of(size_of::<u64>()) {
         return None;
      }
      // SAFETY: aligned, and in the stack frame that `cx` is in.
      let id = unsafe { cx.with_addr(at).cast::<u64>().read() };
      (id >= LEAST).then_some(id)
   })
}

/// The server on screen.
#[cfg(x86_desktop)]
fn open_server() -> Option<u64> {
   phoenix_runtime::platform()?.here().guild?.parse().ok()
}

#[cfg(x86_desktop)]
unsafe extern "C" fn dropdown_items_detour(
   out: *mut RawMenuVec,
   cx: *const c_void,
   guild: u64,
   kinds: *const c_void,
   len: usize,
) -> *mut RawMenuVec {
   let (Some(&items), Some(rows)) = (DROPDOWN_ITEMS_ORIG.get(), DROPDOWN_ROWS.get()) else {
      return out;
   };
   // SAFETY: what Discord passes, or its caller's locals.
   let server = unsafe { dropdown_server(guild, cx.cast()) };
   // SAFETY: forwards all arguments verbatim to Discord's function.
   let out = unsafe { items(out, cx, guild, kinds, len) };
   let surface = crate::menus::wanted_on("guild-header");
   let Some(guild) = server.or_else(open_server) else {
      return out;
   };
   if (surface || active(MenuTarget::Guild) > 0) && holds_menu(out, rows.menu.size) {
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         let opened = surface.then(|| crate::menus::Opened {
            targets: vec!["guild-header"],
            key:     guild,
            context: serde_json::json!({ "guild_id": guild.to_string() }).to_string(),
         });
         let menu = MenuRows::Items(rows);
         let rest = place_rows(rows, rows.align, out, Target::Guild(guild), None);
         let left = surface_rows(menu, out, opened.as_ref());
         append_rows(rows, out, rest);
         append_surface_rows(menu, out, &left);
      }));
   }
   out
}

#[cfg(x86_desktop)]
unsafe extern "C" fn dropdown_click_detour(handler: *const c_void, id: *const u8, cx: *mut c_void) {
   // SAFETY: Discord passes the clicked row's id.
   let (token, click) = unsafe { (item_token(id), item_click(id)) };
   if token.is_some_and(crate::menus::press) {
      return;
   }
   if let Some(click) = click {
      send_press(click);
   } else if let Some(&click) = DROPDOWN_CLICK_ORIG.get() {
      // SAFETY: forwards all arguments verbatim to Discord's handler.
      unsafe { click(handler, id, cx) };
   }
}

/// Hooks the handler `items`' rows get their clicks from, once per handler:
/// `ShadowHook` refuses a second hook on one address.
fn hook_select(image: &Image<'static>, items: &ItemMenu) -> bool {
   if SELECT_ORIG
      .iter()
      .any(|slot| slot.get().is_some_and(|held| held.0 == items.select))
   {
      return true;
   }
   let detours = [
      select_detour::<0> as *const () as usize,
      select_detour::<1> as *const () as usize,
   ];
   let Some(slot) = SELECT_ORIG.iter().position(|slot| slot.get().is_none()) else {
      return false;
   };
   // SAFETY: runs from `prepare` before Discord threads execute; the detour
   // forwards every argument the handler reads.
   let Some(select) = (unsafe {
      crate::hook_sret::<ItemSelectFn>(
         image,
         items.select,
         detours[slot],
         "desktop context menu: menu click hook failed",
      )
   }) else {
      return false;
   };
   SELECT_ORIG[slot]
      .set((items.select, select, items.action_tag))
      .is_ok()
}

/// Hooks the builder open [`ItemMenu`] submenus get their rows from, once.
fn hook_submenu(image: &Image<'static>, slot: usize, build: usize) -> bool {
   if let Some((_, installed)) = ITEM_SUBMENU_ORIG.get() {
      return *installed == slot;
   }
   // SAFETY: runs from `prepare` before Discord threads execute; the detour
   // forwards every argument the builder reads.
   let Some(submenu) = (unsafe {
      crate::hook_sret::<ItemSubmenuFn>(
         image,
         build,
         item_submenu_detour as *const () as usize,
         "desktop context menu: server menu submenu hook failed",
      )
   }) else {
      return false;
   };
   ITEM_SUBMENU_ORIG.set((submenu, slot)).is_ok()
}

unsafe extern "C" fn target_detour<const KIND: usize>(
   sret: *mut c_void,
   a1: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   let Some(builder) = TARGET_ORIG[KIND].get() else {
      return sret;
   };
   let id = match builder.id_arg {
      1 => a2 as u64,
      2 => a3 as u64,
      _ => a1,
   };
   let target = match KIND {
      0 => Target::User(id),
      1 | 3 => Target::Channel(id),
      4 => Target::Folder(id),
      _ => Target::Guild(id),
   };
   let wanted = active(target.kind()) > 0;
   let step = match builder.rows {
      BuilderRows::Step(slot) => Some(slot),
      BuilderRows::Returned(_) => None,
   };
   let mut opened = crate::menus::wanted()
      .then(|| std::panic::catch_unwind(|| target_opened(KIND, id, s0)).ok())
      .flatten();
   // A returned menu's rows are added once it is built.
   let returned = step.is_none().then(|| opened.take()).flatten();
   let building = wanted || opened.is_some();
   let held = BUILDING.replace(step.filter(|_| building).map(|slot| (slot, target, sret)));
   let held_opened = OPENED.replace(opened);
   // SAFETY: forwards all arguments verbatim to the original builder.
   let out = unsafe { (builder.build)(sret, a1, a2, a3, s0, s1, s2, s3) };
   BUILDING.set(held);
   OPENED.set(held_opened);
   if (wanted || returned.is_some())
      && !sret.is_null()
      && let BuilderRows::Returned(rows) = &builder.rows
   {
      let vec = sret.cast::<RawMenuVec>();
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         if wanted {
            add_rows(rows, rows.align, vec, target, None);
         }
         if returned.is_some() && holds_menu(vec, rows.menu.size) {
            let menu = MenuRows::Items(rows);
            let left = surface_rows(menu, vec, returned.as_ref());
            append_surface_rows(menu, vec, &left);
         }
      }));
   }
   out
}

/// Whether the rows step runs on a submenu of the person menu, whose items
/// Discord makes before the menu's own.
#[cfg(windows)]
fn in_submenu(_: Target, _: *mut c_void, _: *mut c_void) -> bool {
   /// The rows detour's caller, with room for frames of ours.
   const FRAMES: usize = 4;

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn RtlCaptureStackBackTrace(
         skip: u32,
         count: u32,
         frames: *mut *mut c_void,
         hash: *mut u32,
      ) -> u16;
   }

   let Some(&(start, end)) = SUBMENU_ITEMS.get() else {
      return false;
   };
   let mut frames = [std::ptr::null_mut::<c_void>(); FRAMES];
   // SAFETY: the buffer holds the frames asked for.
   let count = unsafe {
      RtlCaptureStackBackTrace(0, 4, frames.as_mut_ptr(), std::ptr::null_mut())
   };
   frames[..usize::from(count).min(FRAMES)]
      .iter()
      .any(|&frame| (start..end).contains(&(frame as usize)))
}

/// The menu's own step writes into the builder's return slot `out`, which the
/// locator checked, and a submenu's into one of its own.
#[cfg(not(windows))]
fn in_submenu(target: Target, out: *mut c_void, sret: *mut c_void) -> bool {
   SUBMENU_ITEMS.get().is_some() && matches!(target, Target::User(_)) && sret != out
}

/// The account panel's status dropdown builder, `fn(out, open, id, len,
/// items: &Rc<Vec<MenuItem>>, cx)`.
type StatusMenuFn =
   unsafe extern "C" fn(*mut c_void, usize, *const u8, usize, *mut *mut c_void, usize) -> *mut c_void;

static STATUS_ORIG: OnceLock<StatusMenuFn> = OnceLock::new();
/// The id the account panel gives the dropdown where you set your status.
const STATUS_MENU_ID: &[u8] = b"account-status";

/// The chat pane's builder of the same shape, a copy of its own.
static ATTACH_ORIG: OnceLock<StatusMenuFn> = OnceLock::new();
/// The id the chat pane gives the menu of the message box's `+` button.
const ATTACH_MENU_ID: &[u8] = b"channel-attach";

/// Hooks the menu where you set your status and the one of the message box's
/// `+` button, so plugin rows show under Discord's. Their items reach the
/// builder in an `Rc` only it holds.
fn install_button_menus(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   // The builders are located on the Windows and Linux x86-64 builds alone,
   // which is where `sigscan check` runs their locators.
   if !crate::X86_CODE || cfg!(target_os = "macos") {
      log::info!("desktop context menu: no rows in the status and + menus on this platform");
      return;
   }
   if MENU_SYMS.get().is_none() {
      return;
   }
   for (name, located, detour, original) in [
      (
         "status menu",
         &crate::located::STATUS_MENU,
         status_menu_detour as *const (),
         &STATUS_ORIG,
      ),
      (
         "+ menu",
         &crate::located::ATTACH_MENU,
         attach_menu_detour as *const (),
         &ATTACH_ORIG,
      ),
   ] {
      let build = match located.get(ix) {
         Ok(build) => build,
         Err(err) => {
            log::warn!("desktop context menu: {err}, no rows in the {name}");
            continue;
         },
      };
      // SAFETY: runs before Discord's threads, `build` is the located builder,
      // and the detour has its ABI.
      if let Some(hooked) =
         unsafe { crate::hook::<StatusMenuFn>(image, build, detour as usize, name) }
      {
         let _ = original.set(hooked);
         log::info!("desktop context menu: hooked the {name} @ {build:#x}");
      }
   }
}

/// `Rc`'s allocation: the counts, then the value.
#[repr(C)]
struct RcBox {
   strong: usize,
   weak:   usize,
   value:  RawMenuVec,
}

/// Pushes the plugins' status rows into the statuses' items, then builds
/// the dropdown as Discord would.
unsafe extern "C" fn status_menu_detour(
   out: *mut c_void,
   open: usize,
   id: *const u8,
   len: usize,
   items: *mut *mut c_void,
   cx: usize,
) -> *mut c_void {
   let original = *STATUS_ORIG
      .get()
      .expect("status_menu_detour only runs after STATUS_ORIG is set");
   // The same builder makes the account panel's other dropdowns, like the
   // account switcher, whose rows would get the status rows too.
   // SAFETY: `id` and `len` are the menu's id string, which the panel passes
   // from a static.
   let is_status = !id.is_null() && unsafe { std::slice::from_raw_parts(id, len) } == STATUS_MENU_ID;
   if is_status {
      let wanted = crate::menus::wanted_on("status");
      // SAFETY: `items` is the panel's argument, forwarded.
      let added = unsafe {
         add_to_new(items, MenuTarget::Status, wanted, || {
            phoenix_runtime::account::current_user().map(Target::Status)
         })
      };
      if let Some((syms, vec, target)) = added.filter(|_| wanted) {
         let _ = std::panic::catch_unwind(|| status_surface_rows(syms, vec, target.id()));
      }
   }
   // SAFETY: forwards every argument to the original builder.
   unsafe { original(out, open, id, len, items, cx) }
}

/// Adds the rows of `menus` listeners to the statuses in `vec`, for user `me`.
fn status_surface_rows(syms: &MenuSymbols, vec: *mut RawMenuVec, me: u64) {
   let opened = crate::menus::Opened {
      targets: vec!["status"],
      key:     me,
      context: format!(r#"{{"user_id":"{me}"}}"#),
   };
   with_handler(ON_POPOUT_MENU, || {
      let menu = MenuRows::Native(syms);
      let rows = surface_rows(menu, vec, Some(&opened));
      let rest = replace_submenus(syms, vec, rows);
      append_surface_rows(menu, vec, &rest);
   });
}

/// The statuses whose rows open a submenu, by the names
/// [`crate::menus::Row::replace`] takes.
const STATUS_ROWS: [(&str, Label); 3] = [
   ("idle", label("STATUS_IDLE", 0, "Idle")),
   ("dnd", label("STATUS_DND", 0, "Do Not Disturb")),
   ("invisible", label("STATUS_INVISIBLE", 0, "Invisible")),
];

/// Has each of Discord's rows that one of `rows` names list that one's
/// children, and returns the rows that name none this menu has.
fn replace_submenus(
   syms: &MenuSymbols,
   vec: *mut RawMenuVec,
   mut rows: Vec<crate::menus::Shown>,
) -> Vec<crate::menus::Shown> {
   rows.retain(|row| {
      let Some(text) = row
         .replace
         .as_deref()
         .filter(|_| !row.children.is_empty())
         .and_then(|name| STATUS_ROWS.iter().find(|(known, _)| *known == name))
         .and_then(|(_, label)| {
            crate::discord_text::texts(&[(label.key.to_owned(), label.english.to_owned())]).pop()
         })
      else {
         return true;
      };
      !replace_submenu(syms, vec, &text, &row.children)
   });
   rows
}

/// Has the submenu row labeled `text` build `children` when it opens. The rest
/// of the row stays as Discord made it.
#[expect(
   clippy::cast_ptr_alignment,
   reason = "the builder is read and written unaligned"
)]
fn replace_submenu(
   syms: &MenuSymbols,
   vec: *mut RawMenuVec,
   text: &str,
   children: &[ShownChild],
) -> bool {
   let size = syms.layout.size;
   let (Some(submenu), Some(items)) = (syms.submenu, menu_items(vec, size)) else {
      return false;
   };
   let Some(at) = items.chunks_exact(size).position(|item| {
      item.starts_with(&submenu.tag.to_ne_bytes()) && syms.label(item).as_deref() == Some(text)
   }) else {
      return false;
   };
   let Some(vtbl) = surface_submenu_vtbl() else {
      return false;
   };
   let token = keep_children(children);
   // SAFETY: item `at` is one of the live `Vec`'s, a submenu whose builder's
   // `Rc<dyn Fn>` `sigs` decoded at this offset.
   let builder = unsafe {
      (*vec)
         .ptr
         .cast::<u8>()
         .add(at * size + submenu.builder)
         .cast::<[*mut c_void; 2]>()
   };
   // SAFETY: as above; the pair is Discord's own `Rc<dyn Fn>`, which only this
   // item holds.
   let [rc, old] = unsafe { builder.read_unaligned() };
   // SAFETY: as above.
   if let Some(vtbl) = unsafe { reuse_rc(rc.cast(), old.cast(), vtbl, token) } {
      // SAFETY: the item's builder, whose allocation now holds the token.
      unsafe { builder.cast::<*const RcFnVtbl>().add(1).write_unaligned(vtbl) };
      return true;
   }
   // One that can't be taken over is kept as it is, so it is never freed twice.
   let Some(rc) = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))
   else {
      return false;
   };
   // SAFETY: as above.
   unsafe { builder.write_unaligned([rc.cast(), ptr::from_ref(vtbl).cast_mut().cast()]) };
   true
}

/// Drops the closure in `rc`, an `Rc<dyn Fn>` with vtable `old` nothing else
/// holds, and puts `token` in its place. Returns `vtbl` with the closure's size
/// and alignment, by which Discord then frees the allocation it made, or
/// nothing where the token does not fit or the `Rc` is shared.
///
/// # Safety
///
/// `rc` and `old` are a live `Rc<dyn Fn>` of Discord's.
unsafe fn reuse_rc(
   rc: *mut usize,
   old: *const RcFnVtbl,
   vtbl: &RcFnVtbl,
   token: u64,
) -> Option<&'static RcFnVtbl> {
   /// The two counts before the value, which an alignment past theirs pads.
   const COUNTS: usize = 2 * size_of::<usize>();
   static MADE: Mutex<Vec<&'static RcFnVtbl>> = Mutex::new(Vec::new());

   if rc.is_null() || old.is_null() {
      return None;
   }
   // SAFETY: the caller's guarantee.
   let (alone, drop, size, align) = unsafe {
      (
         rc.read() == 1 && rc.add(1).read() == 1,
         (*old).drop_in_place,
         (*old).size,
         (*old).align,
      )
   };
   if !alone || size < size_of::<u64>() || align < align_of::<u64>() || align > COUNTS {
      return None;
   }
   let made = {
      let mut held = MADE.lock().unwrap_or_else(PoisonError::into_inner);
      let known = held
         .iter()
         .copied()
         .find(|made| made.size == size && made.align == align && made.call == vtbl.call);
      let made = known.unwrap_or_else(|| {
         let made: &'static RcFnVtbl = Box::leak(Box::new(RcFnVtbl::sized(vtbl.call, size, align)));
         held.push(made);
         made
      });
      std::mem::drop(held);
      made
   };
   // SAFETY: the closure is `size` bytes past the counts and only ours, so it
   // is dropped once, by its own drop, before the token takes its room.
   unsafe {
      let value = rc.byte_add(COUNTS);
      if !drop.is_null() {
         std::mem::transmute::<*const c_void, unsafe extern "C" fn(*mut usize)>(drop)(value);
      }
      value.cast::<u64>().write(token);
   }
   Some(made)
}

/// Pushes the plugins' rows into the items of the message box's `+` menu,
/// then builds it as Discord would.
unsafe extern "C" fn attach_menu_detour(
   out: *mut c_void,
   open: usize,
   id: *const u8,
   len: usize,
   items: *mut *mut c_void,
   cx: usize,
) -> *mut c_void {
   let original = *ATTACH_ORIG
      .get()
      .expect("attach_menu_detour only runs after ATTACH_ORIG is set");
   // SAFETY: `id` and `len` are the menu's id string, which the pane passes
   // from a static.
   if !id.is_null() && unsafe { std::slice::from_raw_parts(id, len) } == ATTACH_MENU_ID {
      // SAFETY: `items` is the pane's argument, forwarded.
      unsafe {
         add_to_new(items, MenuTarget::Attach, false, || {
            // The box this menu belongs to was drawn with it.
            crate::composer::input::drawn_channel().map(Target::Attach)
         });
      }
   }
   // SAFETY: forwards every argument to the original builder.
   unsafe { original(out, open, id, len, items, cx) }
}

/// Adds the rows plugins have for `menu` to `items`, on what `target` gives.
/// There are none while it gives nothing, as before an account is known.
/// Returns the items and that target where the caller may add to them too,
/// which it asks for with `wanted` even when no plugin has such a row.
///
/// # Safety
/// `items` is null or points at the `Rc` a menu was just given its items in,
/// which nothing else holds yet.
unsafe fn add_to_new(
   items: *mut *mut c_void,
   menu: MenuTarget,
   wanted: bool,
   target: impl FnOnce() -> Option<Target>,
) -> Option<(&'static MenuSymbols, *mut RawMenuVec, Target)> {
   if items.is_null() || (active(menu) == 0 && !wanted) {
      return None;
   }
   let syms = MENU_SYMS.get()?;
   let item_align = syms.item_align?;
   std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      // SAFETY: the caller's guarantee.
      let rc = unsafe { *items }.cast::<RcBox>();
      if rc.is_null() || unsafe { (*rc).strong } != 1 || unsafe { (*rc).weak } != 1 {
         return None;
      }
      let Some(target) = target() else {
         log::warn!("desktop context menu: nothing for the {menu:?} menu to be on, no rows in it");
         return None;
      };
      // SAFETY: as above; the vec is the `Rc`'s value, ours to grow.
      let vec = unsafe { &raw mut (*rc).value };
      add_rows(syms, item_align, vec, target, None);
      // SAFETY: as above.
      unsafe { menu_vec_sane(vec, syms.layout.size, item_align) }.then_some((syms, vec, target))
   }))
   .ok()
   .flatten()
}

/// Appends the plugin rows to the items a builder just finished, which is the
/// last moment they are still a `Vec<MenuItem>`.
unsafe extern "C" fn rows_detour<const SLOT: usize>(
   sret: *mut c_void,
   items: *mut RawMenuVec,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   let Some(&rows) = ROWS_ORIG[SLOT].get() else {
      return sret;
   };
   if !items.is_null()
      && let Some((expected, target, out)) = BUILDING.get()
      && expected == SLOT
      && !in_submenu(target, out, sret)
   {
      BUILDING.set(None);
      let opened = OPENED.take();
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         // The two item types differ in size, so a menu only ever gets rows
         // of its own.
         if let Some(rows) = ROWS_ITEMS[SLOT].get() {
            if holds_menu(items, rows.menu.size) {
               let menu = MenuRows::Items(rows);
               let rest = place_rows(rows, rows.align, items, target, None);
               let left = surface_rows(menu, items, opened.as_ref());
               append_rows(rows, items, rest);
               append_surface_rows(menu, items, &left);
            }
         } else if let Some(syms) = MENU_SYMS.get()
            && holds_menu(items, syms.layout.size)
         {
            let menu = MenuRows::Native(syms);
            let rest = syms.item_align.map_or_else(Vec::new, |item_align| {
               place_rows(syms, item_align, items, target, None)
            });
            let left = surface_rows(menu, items, opened.as_ref());
            append_rows(syms, items, rest);
            append_surface_rows(menu, items, &left);
         }
      }));
   }
   // SAFETY: forwards all arguments verbatim to the original rows step.
   unsafe { rows(sret, items, a2, a3, s0, s1, s2, s3) }
}

/// The JSON of the message each kind of menu last opened on, read from
/// Discord's memory while the menu's input still holds it.
static MENU_MESSAGE: Mutex<HeldMessages> = Mutex::new(HeldMessages {
   chat:   None,
   search: None,
   last:   MessageMenu::Chat,
});
/// GPUI rebuilds an open menu every frame, so each kind of menu serializes its
/// message again only past this age, which still catches an edit before the
/// next menu.
const MENU_MESSAGE_FRESH: std::time::Duration = std::time::Duration::from_millis(500);

/// Which menu a message's JSON was read for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MessageMenu {
   Chat,
   Search,
}

/// A message's JSON as a menu read it, with its [`snapshot`] taken once so
/// rows asked on every frame don't hash it again.
#[derive(Clone, PartialEq, Eq)]
struct MessageCopy {
   json:     Arc<str>,
   snapshot: u64,
}

impl MessageCopy {
   fn new(json: String) -> Self {
      Self {
         snapshot: snapshot(&json),
         json:     json.into(),
      }
   }
}

impl std::ops::Deref for MessageCopy {
   type Target = str;

   fn deref(&self) -> &str {
      &self.json
   }
}

/// A message's JSON as the last menu opened on it read it.
struct HeldMessage {
   id:   u64,
   at:   std::time::Instant,
   json: MessageCopy,
}

/// One copy per kind of menu, so a search menu keeps the chat menu's copy
/// for double tap.
struct HeldMessages {
   chat:   Option<HeldMessage>,
   search: Option<HeldMessage>,
   /// The kind of menu built last.
   last:   MessageMenu,
}

impl HeldMessages {
   const fn slot(&mut self, menu: MessageMenu) -> &mut Option<HeldMessage> {
      match menu {
         MessageMenu::Chat => &mut self.chat,
         MessageMenu::Search => &mut self.search,
      }
   }

   /// Makes `menu`'s copy, `json` of message `id`, the one rows press with,
   /// and the messages that changes what they read as: `id` unless it read
   /// the same, and the last copy's message, which now reads from the caches.
   fn activate(&mut self, menu: MessageMenu, id: u64, json: &str) -> [Option<u64>; 2] {
      let last = std::mem::replace(&mut self.last, menu);
      let held = self.slot(last).as_ref();
      let changed = held.is_none_or(|held| held.id != id || *held.json != *json);
      let left = held.map(|held| held.id).filter(|&was| was != id);
      [changed.then_some(id), left]
   }

   /// Drops `menu`'s copy after it failed to read a message, so no older
   /// copy passes as the one rows press with. The other menu's copy stays.
   /// Returns the message that read from a copy before, whose rows now read
   /// from the caches instead; a repeat failure changes nothing.
   fn fail(&mut self, menu: MessageMenu) -> Option<u64> {
      let last = std::mem::replace(&mut self.last, menu);
      let was_live = self.slot(last).as_ref().map(|held| held.id);
      *self.slot(menu) = None;
      was_live
   }

   /// Drops every copy of message `id`.
   fn forget(&mut self, id: u64) {
      self.chat.take_if(|held| held.id == id);
      self.search.take_if(|held| held.id == id);
   }

   /// The last menu's copy of message `id`.
   #[cfg(test)]
   fn live(&mut self, id: u64) -> Option<String> {
      let last = self.last;
      self
         .slot(last)
         .as_ref()
         .filter(|held| held.id == id)
         .map(|held| held.json.to_string())
   }
}

/// Drops `menu`'s copy so visibility and presses both fall back to the
/// caches. Rows answered from the caches keep their answers while the menu
/// rebuilds on the same fallback, so a busy plugin can't blink them out.
fn lose_message(menu: MessageMenu) {
   let was_live = MENU_MESSAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .fail(menu);
   if let Some(id) = was_live {
      forget_reads(id);
   }
}

/// Serializes the message at `message` for the `menu` built for it, and
/// returns the JSON this menu's rows press with.
///
/// # Safety
///
/// `message` points to the live `Message` the menu is built for.
unsafe fn remember_message(message: *const u8, id: u64, menu: MessageMenu) -> Option<MessageCopy> {
   let now = std::time::Instant::now();
   if let Some(json) = reuse_fresh(&MENU_MESSAGE, menu, id, now) {
      return Some(json);
   }
   // SAFETY: the caller's `message` is live for this call.
   let Some(json) = (unsafe { crate::message::json(message, id) }) else {
      lose_message(menu);
      return None;
   };
   let json = MessageCopy::new(json);
   let mut held = MENU_MESSAGE.lock().unwrap_or_else(PoisonError::into_inner);
   let changed = held.activate(menu, id, &json);
   *held.slot(menu) = Some(HeldMessage {
      id,
      at: now,
      json: json.clone(),
   });
   drop(held);
   // Rows' labels and visibility were answered for the message as it was, so
   // a new copy asks them again.
   changed.into_iter().flatten().for_each(forget_reads);
   Some(json)
}

/// `menu`'s copy of message `id` in `held` while it is fresh at `now`, made
/// the one rows press with.
fn reuse_fresh(
   held: &Mutex<HeldMessages>,
   menu: MessageMenu,
   id: u64,
   now: std::time::Instant,
) -> Option<MessageCopy> {
   let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
   let json = held
      .slot(menu)
      .as_ref()
      .filter(|held| held.id == id && now.duration_since(held.at) < MENU_MESSAGE_FRESH)
      .map(|held| held.json.clone())?;
   // Answers given for the other menu's copy don't hold for this one.
   let changed = held.activate(menu, id, &json);
   drop(held);
   changed.into_iter().flatten().for_each(forget_reads);
   Some(json)
}

/// Lets go of message `id` as the last menus had it, and of whether rows and
/// buttons show for it, once its row shows a newer one.
pub fn forget_message(id: u64) {
   ASKED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .invalidate_target(id);
   MENU_MESSAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .forget(id);
}

/// The JSON of message `id`, when the last chat message menu was opened on it
/// and it hasn't changed since, and with `fresh_only` less than
/// [`MENU_MESSAGE_FRESH`] ago.
pub fn chat_menu_message(id: u64, fresh_only: bool) -> Option<String> {
   MENU_MESSAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .chat
      .as_ref()
      .filter(|held| held.id == id && (!fresh_only || held.at.elapsed() < MENU_MESSAGE_FRESH))
      .map(|held| held.json.to_string())
}

/// GPUI rebuilds an open menu every frame, so cached visibility and submenu
/// labels are reused across frames for this window without re-querying the
/// guest on every frame.
const ASKED_FRESH: std::time::Duration = std::time::Duration::from_millis(500);

/// Hard cap on cached entries.
const ASKED_MAX: usize = 256;

/// What a cached answer is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MenuKey {
   action:   u64,
   target:   u64,
   /// [`snapshot`] of the message copy the answer read, or 0 when it read
   /// Phoenix's caches.
   snapshot: u64,
}

/// Short-lived cache keyed by [`MenuKey`] with an invalidation epoch so an
/// unlocked guest call that raced with a click or action change cannot write
/// stale state back.
struct MenuCache<V> {
   epoch: u64,
   map:   HashMap<MenuKey, (V, std::time::Instant)>,
}

impl<V> MenuCache<V> {
   fn new() -> Self {
      Self {
         epoch: 0,
         map:   HashMap::new(),
      }
   }

   fn clear(&mut self) {
      self.epoch = self.epoch.wrapping_add(1);
      self.map.clear();
   }

   fn invalidate_target(&mut self, target_id: u64) {
      self.epoch = self.epoch.wrapping_add(1);
      self.map.retain(|key, _| key.target != target_id);
   }

   /// Drops the answers for `target_id` that read Phoenix's caches. One read
   /// from a copy is keyed by that copy, so it still holds for it.
   fn invalidate_reads(&mut self, target_id: u64) {
      self.epoch = self.epoch.wrapping_add(1);
      self
         .map
         .retain(|key, _| key.target != target_id || key.snapshot != 0);
   }

   fn fresh(&self, key: &MenuKey, now: std::time::Instant) -> Option<&V> {
      self
         .map
         .get(key)
         .filter(|(_, at)| now.duration_since(*at) < ASKED_FRESH)
         .map(|(val, _)| val)
   }

   fn insert_if_current(&mut self, epoch: u64, key: MenuKey, value: V, now: std::time::Instant) {
      if self.epoch != epoch {
         return;
      }
      if self.map.len() >= ASKED_MAX {
         self
            .map
            .retain(|_, (_, at)| now.duration_since(*at) < ASKED_FRESH);
         if self.map.len() >= ASKED_MAX
            && let Some(oldest) = self
               .map
               .iter()
               .min_by_key(|(_, (_, at))| *at)
               .map(|(key, _)| *key)
         {
            self.map.remove(&oldest);
         }
      }
      self.map.insert(key, (value, now));
   }
}

/// What a conditional row last answered for the thing a menu is on.
static ASKED: LazyLock<Mutex<MenuCache<bool>>> = LazyLock::new(|| Mutex::new(MenuCache::new()));

/// Whether `action`'s row shows, caching the answer across frame rebuilds.
///
/// If the guest engine is busy or trapped (`None`), an already-cached answer
/// for this target stands so an open menu row does not flicker, while an
/// uncached conditional row stays hidden until its predicate approves it.
fn shown(
   action: u64,
   target: Target,
   message: Option<&MessageCopy>,
   ask: impl FnOnce() -> Option<bool>,
) -> bool {
   let key = MenuKey {
      action,
      target: target.id(),
      snapshot: message.map_or(0, |copy| copy.snapshot),
   };
   let now = std::time::Instant::now();
   let epoch = {
      let held = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(&answer) = held.fresh(&key, now) {
         return answer;
      }
      held.epoch
   };
   // The guest call runs without the lock so another menu or worker click does
   // not wait on it.
   let fresh = ask();
   let mut held = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(answer) = fresh else {
      return held.map.get(&key).is_some_and(|(answer, _)| *answer);
   };
   held.insert_if_current(epoch, key, answer, now);
   answer
}

/// Tells message copies apart, so an answer one gave isn't reused for another.
/// Never 0, which stands for the caches.
fn snapshot(json: &str) -> u64 {
   use std::hash::{
      Hash,
      Hasher,
   };
   let mut hasher = std::hash::DefaultHasher::new();
   json.hash(&mut hasher);
   hasher.finish() | 1
}

/// Whether `action`, a row or a submenu row, shows on `target`'s menu.
/// `message` is the copy of the message its rows press with. Without one, the
/// predicate goes by the menu's own lookup.
fn is_action_visible(action: &ActionMeta, target: Target, message: Option<&MessageCopy>) -> bool {
   if !action.has_visible {
      return true;
   }
   let kind = target.kind();
   match (action.owner, target) {
      (Owner::Wasm { action: id, .. }, Target::Message { id: msg, channel }) => {
         shown(action.id, target, message, || {
            let json = message.map_or_else(
               || stored_message_json(msg, channel),
               |copy| copy.json.to_string(),
            );
            phoenix_runtime::wasm_action_asked(id, &json)
         })
      },
      (Owner::Wasm { action: id, .. }, _) => {
         shown(action.id, target, None, || {
            phoenix_runtime::wasm_menu_asked(id, kind, target.id())
         })
      },
      (Owner::Tab(_), _) => true,
      (Owner::Js, Target::Message { id, channel }) => shown(action.id, target, message, || {
         phoenix_runtime::try_engine().map(|engine| {
            let held = message.map(|copy| copy.json.to_string());
            crate::js::ui::check_action_visible(&engine, action.id, id, channel, held)
         })
      }),
      (Owner::Js, _) => shown(action.id, target, None, || {
         phoenix_runtime::try_engine().map(|engine| {
            crate::js::ui::check_menu_visible(&engine, action.id, kind, target.id())
         })
      }),
   }
}

/// The actions registered for `target`'s menu, and the top-level ones it
/// shows. `message` is the copy this menu captured, which rows also press with.
fn menu_actions(
   target: Target,
   message: Option<&MessageCopy>,
) -> (Vec<ActionMeta>, Vec<ActionMeta>) {
   let kind = target.kind();
   let actions: Vec<ActionMeta> = ACTIONS.read().map_or_else(
      |_| Vec::new(),
      |guard| {
         guard
            .iter()
            .filter(|action| action.kind == kind)
            .cloned()
            .collect()
      },
   );
   if actions.is_empty() {
      return (actions, Vec::new());
   }

   let visible = actions
      .iter()
      .filter(|action| action.parent.is_none())
      .filter(|action| is_action_visible(action, target, message))
      .cloned()
      .collect();
   (actions, visible)
}

/// One menu item type: how a plugin's rows are made as it, and Discord's read.
trait Rows {
   fn size(&self) -> usize;
   fn pusher(&self) -> VecPusher;
   /// The first word of a separator, `None` when it doesn't decode.
   fn separator(&self) -> Option<u64>;
   /// Where `item`, no separator, holds its label.
   fn label_at(&self, item: &[u8]) -> Option<usize>;
   fn item(
      &self,
      action: &ActionMeta,
      target: Target,
      message: Option<&MessageCopy>,
   ) -> Option<RawMenuItem>;
   /// `action` as a submenu, `None` on a build without one to copy.
   fn submenu(
      &self,
      action: &ActionMeta,
      target: Target,
      message: Option<&MessageCopy>,
   ) -> Option<RawMenuItem>;

   fn is_separator(&self, item: &[u8]) -> bool {
      self
         .separator()
         .is_some_and(|tag| item.starts_with(&tag.to_ne_bytes()))
   }

   fn label(&self, item: &[u8]) -> Option<String> {
      if self.is_separator(item) {
         return None;
      }
      let at = self.label_at(item)?;
      let string = item.get(at..at + size_of::<SharedString>())?;
      // SAFETY: `string` is a `SharedString`'s 24 bytes.
      let (text, len) = unsafe { SharedString::text_at(string.as_ptr()) }?;
      if len > LABEL_MAX {
         return None;
      }
      String::from_utf8(Os::read_memory(text.addr(), len)?).ok()
   }
}

impl Rows for MenuSymbols {
   fn size(&self) -> usize {
      self.layout.size
   }

   fn pusher(&self) -> VecPusher {
      self.vec_push
   }

   fn separator(&self) -> Option<u64> {
      self.separator_tag
   }

   fn label_at(&self, item: &[u8]) -> Option<usize> {
      let props = if item.starts_with(&self.layout.action_tag.to_ne_bytes()) {
         self.layout.props
      } else {
         // "Mute Channel", a submenu that also takes a click, keeps its props
         // where the plain one does.
         self.submenu?.props
      };
      Some(props + self.label_offset?)
   }

   fn item(
      &self,
      action: &ActionMeta,
      target: Target,
      message: Option<&MessageCopy>,
   ) -> Option<RawMenuItem> {
      action_item(self, action, target, message)
   }

   fn submenu(
      &self,
      action: &ActionMeta,
      target: Target,
      message: Option<&MessageCopy>,
   ) -> Option<RawMenuItem> {
      submenu_item(self, &self.submenu?, action, target, message)
   }
}

impl Rows for ItemRows {
   fn size(&self) -> usize {
      self.menu.size
   }

   fn pusher(&self) -> VecPusher {
      // SAFETY: `sigs` found it as the push of this `Vec`.
      unsafe { VecPusher::new(self.menu.push) }
   }

   fn separator(&self) -> Option<u64> {
      self.menu.style.separator
   }

   fn label_at(&self, _item: &[u8]) -> Option<usize> {
      self.label_offset
   }

   fn item(
      &self,
      action: &ActionMeta,
      _target: Target,
      _message: Option<&MessageCopy>,
   ) -> Option<RawMenuItem> {
      Some(menu_item(self, action))
   }

   fn submenu(
      &self,
      action: &ActionMeta,
      _target: Target,
      _message: Option<&MessageCopy>,
   ) -> Option<RawMenuItem> {
      let flag = self.menu.style.submenu?.flag;
      let mut row = menu_item(self, action);
      row.put(flag, true);
      Some(row)
   }
}

/// Whether `vec` reads as a live menu of `size`-byte items. A menu that does
/// not is left as Discord built it.
fn holds_menu(vec: *const RawMenuVec, size: usize) -> bool {
   // SAFETY: the hooks hand the live `Vec` a builder just filled.
   let holds = !vec.is_null() && unsafe { gpui::holds_items(vec.cast(), size) };
   if !holds {
      static WARNED: AtomicBool = AtomicBool::new(false);
      if !WARNED.swap(true, Ordering::Relaxed) {
         log::warn!("desktop context menu: a menu reads as no list of items, no plugin rows in it");
      }
   }
   holds
}

/// Past any label of Discord's.
const LABEL_MAX: usize = 256;

/// Without a live copy of `target`'s message, the one Phoenix has stored, so
/// rows show for it and press with that same copy, not whatever is stored by
/// the time they are pressed. With none stored either, there is no copy, and
/// a press reads the caches itself.
fn stored_copy(target: Target, message: Option<&MessageCopy>) -> Option<MessageCopy> {
   match (message, target) {
      (None, Target::Message { id, channel }) => {
         lookup_once(&STORED, id, std::time::Instant::now(), || {
            stored_message(id, channel).map(MessageCopy::new)
         })
      },
      _ => None,
   }
}

/// A stored copy a menu looked up, or that it found none.
struct StoredLookup {
   id:   u64,
   at:   std::time::Instant,
   copy: Option<MessageCopy>,
}

/// The last [`StoredLookup`], so a menu GPUI rebuilds every frame reads the
/// store at most every [`MENU_MESSAGE_FRESH`], misses included.
static STORED: Mutex<Option<StoredLookup>> = Mutex::new(None);

/// Message `id`'s copy in `held` if it was looked up less than
/// [`MENU_MESSAGE_FRESH`] before `now`, else `lookup`'s, kept for the next
/// frames. A copy is never renewed without a lookup, so an edit stored while
/// the menu stays open reaches it.
fn lookup_once(
   held: &Mutex<Option<StoredLookup>>,
   id: u64,
   now: std::time::Instant,
   lookup: impl FnOnce() -> Option<MessageCopy>,
) -> Option<MessageCopy> {
   if let Some(last) = held
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|last| last.id == id && now.duration_since(last.at) < MENU_MESSAGE_FRESH)
   {
      return last.copy.clone();
   }
   let copy = lookup();
   let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
   // A lookup that started later has already stored a newer copy.
   if held.as_ref().is_none_or(|last| last.at <= now) {
      *held = Some(StoredLookup {
         id,
         at: now,
         copy: copy.clone(),
      });
   }
   copy
}

/// Adds `target`'s plugin rows to the menu `vec`, each where it asked to be,
/// the rest last.
fn add_rows(
   menu: &impl Rows,
   item_align: usize,
   vec: *mut RawMenuVec,
   target: Target,
   message: Option<&MessageCopy>,
) {
   let rest = place_rows(menu, item_align, vec, target, message);
   append_rows(menu, vec, rest);
}

/// Appends the rows [`place_rows`] left to the last group, where web shows
/// what a plugin pushes after it.
fn append_rows(menu: &impl Rows, vec: *mut RawMenuVec, rows: Vec<RawMenuItem>) {
   let push = menu.pusher();
   for mut row in rows {
      // SAFETY: `place_rows` made `row` for the live `vec`, and `push` moves
      // one item, which fits it.
      unsafe { push.push(vec.cast(), row.as_mut_ptr()) };
   }
}

/// Adds the rows of `target`'s plugins that ask for a place the menu `vec` has
/// and returns the others. `message` is the JSON of the message this menu was
/// built on, which its rows press with.
fn place_rows(
   menu: &impl Rows,
   item_align: usize,
   vec: *mut RawMenuVec,
   target: Target,
   message: Option<&MessageCopy>,
) -> Vec<RawMenuItem> {
   let stored = stored_copy(target, message);
   let message = message.or(stored.as_ref());
   let (actions, visible) = menu_actions(target, message);
   if visible.is_empty() {
      return Vec::new();
   }
   // SAFETY: each caller passes the `Vec` its builder just returned or its rows
   // step was handed, or null.
   if vec.is_null() || !unsafe { menu_vec_sane(vec, menu.size(), item_align) } {
      log::warn!("desktop context menu: the menu returned a bad Vec, no plugin rows");
      return Vec::new();
   }
   if matches!(target, Target::Guild(_) | Target::Folder(_)) {
      ITEM_IDS.lock().unwrap_or_else(PoisonError::into_inner).begin(target, &actions);
   }
   begin_rows(Building::Menu);
   let mut placed = Vec::new();
   let mut rest = Vec::new();
   let mut above_last = Vec::new();
   for action in &visible {
      let mut children = actions
         .iter()
         .filter(|child| child.parent == Some(action.id))
         .cloned()
         .collect::<Vec<_>>();
      let rows = if children.is_empty() {
         menu.item(action, target, message).into_iter().collect()
      } else if !children.iter().any(|child| is_action_visible(child, target, message)) {
         continue;
      } else if let Some(row) = menu.submenu(action, target, message) {
         vec![row]
      } else {
         // Without one of Discord's submenus to copy, the children go flat.
         submenu_rows(&mut children, action.id, target, message);
         children
            .iter()
            .filter_map(|child| menu.item(child, target, message))
            .collect::<Vec<_>>()
      };
      // SAFETY: `vec` is the live `Vec` of the menu's items, untouched so far.
      let items =
         unsafe { std::slice::from_raw_parts((*vec).ptr.cast::<u8>(), (*vec).len * menu.size()) };
      match action.place {
         Some(place) if place.by.is_empty() => above_last.extend(rows),
         place => {
            match place.and_then(|place| position(menu, items, place)) {
               Some(at) => placed.push((at, rows)),
               None => rest.extend(rows),
            }
         },
      }
   }
   if !above_last.is_empty() {
      // SAFETY: as above, still untouched.
      let items =
         unsafe { std::slice::from_raw_parts((*vec).ptr.cast::<u8>(), (*vec).len * menu.size()) };
      let last = items
         .chunks_exact(menu.size())
         .rposition(|item| menu.is_separator(item));
      if let (Some(last), Some(tag)) = (last, menu.separator()) {
         let mut separator = RawMenuItem::zeroed();
         separator.put(0, tag);
         above_last.push(separator);
         // First, so rows placed at the last group's start stay in it.
         placed.insert(0, (last + 1, above_last));
      } else {
         rest.append(&mut above_last);
      }
   }

   let push = menu.pusher();
   // SAFETY: `vec` is live, and `push` moves one item, which fits `row`.
   let add = |row: &mut RawMenuItem| unsafe { push.push(vec.cast(), row.as_mut_ptr()) };
   // From the last place up, so the places before it stay right.
   placed.sort_by_key(|(at, _)| *at);
   for (at, mut rows) in placed.into_iter().rev() {
      for row in rows.iter_mut().rev() {
         add(row);
         // SAFETY: the items are plain values `size` bytes apart that Rust
         // moves by copying, and `at` was in the menu before it grew.
         let items = unsafe {
            std::slice::from_raw_parts_mut((*vec).ptr.cast::<u8>(), (*vec).len * menu.size())
         };
         items[at * menu.size()..].rotate_right(menu.size());
      }
   }
   rest
}

/// Where in `items` a row placed at `place` goes, `None` when the menu lacks
/// the row it goes by.
fn position(menu: &impl Rows, items: &[u8], place: RowPlace) -> Option<usize> {
   let names = place.by.iter().map(Label::text).collect::<Vec<_>>();
   let items = items.chunks_exact(menu.size()).collect::<Vec<_>>();
   let at = items
      .iter()
      .position(|item| menu.label(item).is_some_and(|label| names.contains(&label)))?;
   Some(match place.side {
      MenuSide::Before => at,
      MenuSide::With if menu.separator().is_some() => {
         let rest = &items[at..];
         at + rest
            .iter()
            .position(|item| menu.is_separator(item))
            .unwrap_or(rest.len())
      },
      MenuSide::After | MenuSide::With => at + 1,
   })
}

/// Where a plugin's row goes.
#[derive(Clone, Copy, Debug)]
pub struct RowPlace {
   side: MenuSide,
   /// Every label the row it goes by can have, none for [`LAST_GROUP`].
   by:   &'static [Label],
}

impl RowPlace {
   /// `None` for a row no menu is known to have.
   pub fn new(side: MenuSide, row: &str) -> Option<Self> {
      let (_, by) = ROWS.iter().find(|(name, _)| *name == row)?;
      Some(Self { side, by })
   }
}

/// One of Discord's texts.
#[derive(Debug)]
struct Label {
   key:     &'static str,
   /// The `xxh64` of `key`, which translations are looked up by.
   hash:    u64,
   english: &'static str,
}

const fn label(key: &'static str, hash: u64, english: &'static str) -> Label {
   Label { key, hash, english }
}

/// The category menu's row web calls `edit-category`.
const EDIT_CATEGORY: Label = label("EDIT_CATEGORY", 0x7AE8_87D8_B3C5_D3CD, "Edit Category");

/// Discord's rows by the names `action.place` takes. Few have an id, so they
/// are told apart by label.
const ROWS: &[(&str, &[Label])] = &[
   ("mark-read", &[
      label("MARK_AS_READ", 0xF014_962C_716C_A47B, "Mark As Read"),
      label(
         "SERVER_FOLDER_MARK_AS_READ",
         0xFE28_BE0B_24D1_1CB6,
         "Mark Folder As Read",
      ),
   ]),
   ("mute", &[
      label(
         "MUTE_CHANNEL_GENERIC",
         0x3D16_139C_4491_B7B5,
         "Mute Channel",
      ),
      label(
         "UNMUTE_CHANNEL_GENERIC",
         0x4DBA_00E8_999F_8739,
         "Unmute Channel",
      ),
      label("MUTE_CATEGORY", 0xF325_2162_8302_D3A4, "Mute Category"),
      label("UNMUTE_CATEGORY", 0xB8C7_0064_7881_56A2, "Unmute Category"),
      label(
         "MUTE_CONVERSATION",
         0xBDCA_B7AB_68E4_ED2C,
         "Mute Conversation",
      ),
      label(
         "UNMUTE_CONVERSATION",
         0xF5D8_BA66_7EF9_9FB3,
         "Unmute Conversation",
      ),
      label("MUTE_SERVER", 0x3A4F_64FF_ECE9_1CBD, "Mute Server"),
      label("UNMUTE_SERVER", 0xB2A8_532A_4C01_ED0D, "Unmute Server"),
   ]),
   ("privacy", &[label(
      "PRIVACY_SETTINGS",
      0xE213_A885_02A2_AC05,
      "Privacy Settings",
   )]),
   ("roles", &[label(
      "ROLES_LIST",
      0x8319_6182_A234_2B3C,
      "Roles",
   )]),
   ("close-dm", &[label(
      "CLOSE_DM",
      0xF6E6_C87E_73E0_CB8E,
      "Close DM",
   )]),
   ("leave-group", &[label(
      "LEAVE_GROUP_DM",
      0x9EC3_072C_A2B8_A0DB,
      "Leave Group",
   )]),
   ("reply", &[label(
      "MESSAGE_ACTION_REPLY",
      0x0150_BA13_1B2C_81E4,
      "Reply",
   )]),
   ("forward", &[label(
      "MESSAGE_ACTION_FORWARD",
      0x56D1_E1E2_5C6D_7923,
      "Forward",
   )]),
   ("copy-text", &[label(
      "COPY_TEXT",
      0xB51C_7C4D_EC83_B126,
      "Copy Text",
   )]),
   ("copy-link", &[label(
      "COPY_MESSAGE_LINK",
      0x0046_5A83_3E79_BB5E,
      "Copy Message Link",
   )]),
   ("delete", &[
      label("DELETE_MESSAGE", 0xEE89_F2BF_0F2A_03C7, "Delete Message"),
      label("DELETE_FOLDER", 0x6AB4_EF83_2317_6B52, "Delete Folder"),
   ]),
   ("copy-id", &[
      label("COPY_ID_USER", 0x1D7D_6E40_9CD8_05FC, "Copy User ID"),
      label("COPY_ID_CHANNEL", 0x613F_A84A_DEC8_5180, "Copy Channel ID"),
      label("COPY_ID_THREAD", 0xCDAF_9302_EEFD_0E0D, "Copy Thread ID"),
      label("COPY_ID_CATEGORY", 0x0483_D1A7_0BAC_F8DA, "Copy Category ID"),
      label("COPY_ID_GUILD", 0x38BB_28B3_0F4B_89F7, "Copy Server ID"),
      label("COPY_ID_MESSAGE", 0xA682_D3FE_9507_1ACC, "Copy Message ID"),
   ]),
   ("channel-copy-link", &[label(
      "COPY_LINK",
      0xEEF3_85CC_B259_A85A,
      "Copy Link",
   )]),
   ("message-user", &[label(
      "USER_POPOUT_MESSAGE",
      0x88D1_C0FE_9450_0238,
      "Message",
   )]),
   (LAST_GROUP, &[]),
];

/// Not a row: a group of the plugins' own right above the menu's last one.
const LAST_GROUP: &str = "last-group";

/// Among a `menus` row's `group`, the group right above the menu's last one.
const ABOVE_LAST: &str = "above-last";

impl Label {
   /// The text in the language Discord shows, asked for again now and then
   /// since the language can change.
   fn text(&self) -> String {
      const FRESH: std::time::Duration = std::time::Duration::from_secs(10);
      static TEXTS: LazyLock<Mutex<HashMap<u64, (String, std::time::Instant)>>> =
         LazyLock::new(|| Mutex::new(HashMap::new()));

      let mut texts = TEXTS.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some((text, at)) = texts.get(&self.hash)
         && at.elapsed() < FRESH
      {
         return text.clone();
      }
      let text = crate::settings::translated(self.key, self.hash, self.english)
         .unwrap_or_else(|| self.english.to_owned());
      texts.insert(self.hash, (text.clone(), std::time::Instant::now()));
      text
   }
}

/// `action`'s row as an [`ItemMenu`] item. Its id carries a click token,
/// which [`select_detour`] turns into the row's handler.
fn menu_item(rows: &ItemRows, action: &ActionMeta) -> RawMenuItem {
   let layout = &rows.menu;
   let token = ITEM_IDS.lock().unwrap_or_else(PoisonError::into_inner).token(action.id);
   let mut item = new_item(layout, token, &action.label);
   let icon = if action.place.is_none() {
      row_icon(action)
   } else if rows.icons {
      map_icon(action.icon.as_deref())
   } else {
      None
   };
   if let (Some(at), Some(icon)) = (layout.style.icon, icon) {
      item.put(at, icon);
   }
   if let Some(at) = layout.style.color
      && action.danger
   {
      item.put(at, ITEM_DANGER);
   }
   item
}

/// The icon `action`'s row draws. One its plugin gave none draws none, as
/// Discord's own do.
fn row_icon(action: &ActionMeta) -> Option<u16> {
   crate::menu_sliders::icon(action.id, look(action.icon.as_deref(), action.color))
}

/// The number that draws `icon`, and with a `color`, `0xRRGGBB`, its row in
/// it.
fn look(icon: Option<&str>, color: Option<u32>) -> Option<u16> {
   let icon = icon.and_then(|icon| map_icon(Some(icon)));
   color.map_or(icon, |color| crate::mana_icons::colored(icon, color))
}

/// The icon and the checkbox of a row that is `on` or not: none of the latter
/// when it wants a `radio` button, which its icon's number then stands for.
fn radio(icon: Option<u16>, on: bool, radio: bool) -> (Option<u16>, Option<bool>) {
   let drawn = (radio && crate::menu_sliders::wanted())
      .then(|| crate::mana_icons::radio(icon, on))
      .flatten();
   drawn.map_or((icon, Some(on)), |icon| (Some(icon), None))
}

/// An [`ItemMenu`] item whose id carries `token`.
fn new_item(layout: &ItemMenu, token: u64, label: &str) -> RawMenuItem {
   let id = format!("{ITEM_ID}{token}");
   let mut built: Text = [0; 3];
   let mut item = RawMenuItem::zeroed();
   // SAFETY: `sigs` found both as functions of these shapes. `text` fills the
   // 24-byte `built` from the string, and `new` takes it and builds a
   // `layout.size`-byte item in `item`, which `SCRATCH_CAP` fits.
   unsafe {
      let new = std::mem::transmute::<usize, ItemNewFn>(layout.new);
      let text = std::mem::transmute::<usize, TextFn>(layout.text);
      text(&raw mut built, label.as_ptr(), label.len());
      new(&raw mut item, id.as_ptr(), id.len(), &raw const built);
   }
   item
}

/// The token in `id`, when it is of a row [`new_item`] made.
///
/// # Safety
///
/// `id` points to a row's 24-byte id, whose first byte is its length when
/// `smol_str` keeps it inline, as every id `new_item` makes is.
unsafe fn item_token(id: *const u8) -> Option<u64> {
   // SAFETY: `id` is readable for 24 bytes, and the slice starts after the
   // first and is shorter than that.
   let text = unsafe {
      let len = usize::from(*id);
      (len < size_of::<Text>()).then(|| std::slice::from_raw_parts(id.add(1), len))?
   };
   std::str::from_utf8(text)
      .ok()?
      .strip_prefix(ITEM_ID)?
      .parse()
      .ok()
}

/// The click a row [`menu_item`] made stands for.
///
/// # Safety
///
/// As [`item_token`].
unsafe fn item_click(id: *const u8) -> Option<PendingClick> {
   // SAFETY: the caller's guarantee.
   let token = unsafe { item_token(id) }?;
   ITEM_IDS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .click(token)
}

/// Answers the submenu of a row [`menu_item`] made with the row's
/// children, and every other one with Discord's.
unsafe extern "C" fn item_submenu_detour(
   out: *mut RawMenuVec,
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec {
   let Some(&(submenu, slot)) = ITEM_SUBMENU_ORIG.get() else {
      return out;
   };
   // SAFETY: Discord passes the return slot and the id of the row whose submenu
   // is open.
   if ROWS_ITEMS[slot]
      .get()
      .is_some_and(|rows| unsafe { fill_submenu(rows, out, id) })
   {
      return out;
   }
   // SAFETY: forwards all arguments verbatim to Discord's builder.
   unsafe { submenu(out, handler, id, a3, s0, s1, s2, s3) }
}

/// As [`item_submenu_detour`], in the menu under a server's name.
#[cfg(x86_desktop)]
unsafe extern "C" fn dropdown_submenu_detour(
   out: *mut RawMenuVec,
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec {
   let Some(&submenu) = DROPDOWN_SUBMENU_ORIG.get() else {
      return out;
   };
   // SAFETY: as in `item_submenu_detour`.
   if DROPDOWN_ROWS
      .get()
      .is_some_and(|rows| unsafe { fill_submenu(rows, out, id) })
   {
      return out;
   }
   // SAFETY: forwards all arguments verbatim to Discord's builder.
   unsafe { submenu(out, handler, id, a3, s0, s1, s2, s3) }
}

/// Writes the children of the plugin row with id `id` to `out`, `false` with
/// `out` untouched when it is one of Discord's.
///
/// # Safety
///
/// `out` is the return slot of a submenu's builder and `id` as in
/// [`item_token`].
unsafe fn fill_submenu(rows: &ItemRows, out: *mut RawMenuVec, id: *const u8) -> bool {
   // SAFETY: the caller's guarantee.
   let (token, click) = unsafe { (item_token(id), item_click(id)) };
   let surface = token.and_then(|token| {
      ITEM_SUBMENUS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(&token)
         .cloned()
   });
   if surface.is_none() && click.is_none() {
      return false;
   }
   // SAFETY: the caller's guarantee.
   unsafe { out.write(RawMenuVec::empty(rows.align)) };
   let _ = std::panic::catch_unwind(|| {
      if let Some(children) = &surface {
         push_item_children(rows, out, children);
      } else if let Some(click) = click {
         let mut children = children_of(click.action);
         submenu_rows(&mut children, click.action, click.target, None);
         let push = rows.pusher();
         for child in &children {
            let mut row = menu_item(rows, child);
            // SAFETY: `push` moves one item, which fits `row`, into the
            // `Vec` written above.
            unsafe { push.push(out.cast(), row.as_mut_ptr()) };
         }
      }
   });
   true
}

/// Answers a row [`menu_item`] made with its own click handler, and
/// every other row with Discord's.
unsafe extern "C" fn select_detour<const SLOT: usize>(
   out: *mut [usize; 3],
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut [usize; 3] {
   let Some(&(_, select, tag)) = SELECT_ORIG[SLOT].get() else {
      return out;
   };
   // SAFETY: Discord passes the clicked row's id.
   let (token, click) = unsafe { (item_token(id), item_click(id)) };
   let ours = token
      .filter(|&token| crate::menus::holds(token))
      .or_else(|| {
         click.map(|click| {
            begin_rows(Building::Part);
            register_click(click)
         })
      });
   if let Some(token) = ours
      && let Some(rc) = gpui::alloc_rc_u64(token)
   {
      // SAFETY: `out` is the handler's return slot, which holds the tag and an
      // `Rc<dyn Fn>`.
      unsafe {
         out.write([
            usize::try_from(tag).unwrap_or_default(),
            rc as usize,
            (&raw const MENU_ACTION_VTBL) as usize,
         ]);
      }
      return out;
   }
   // SAFETY: forwards all arguments verbatim to Discord's handler.
   unsafe { select(out, handler, id, a3, s0, s1, s2, s3) }
}

/// Fills in the props, id, icon and danger color of `item`, whose variant
/// fields are set.
fn finish_item(
   syms: &MenuSymbols,
   mut item: RawMenuItem,
   props: usize,
   action: &ActionMeta,
   checked: Option<bool>,
   as_radio: bool,
) -> RawMenuItem {
   let icon = row_icon(action);
   let (icon, checked) = checked.map_or((icon, None), |on| radio(icon, on, as_radio));
   let label_ss = SharedString::from_str(&action.label);
   let id_str = gpui::intern_str(&format!("sunbird-msg-action-{}", action.id));
   // SAFETY: `props_new` fills `props_size` bytes at `props`, inside the item;
   // the builders take the item by value and return it through buffers that
   // fit it.
   unsafe {
      (syms.props_new)(
         item.as_mut_ptr().add(props),
         &raw const label_ss,
         u8::from(checked.is_some()),
         u8::from(checked == Some(true)),
      );

      let mut next = RawMenuItem::zeroed();
      (syms.with_id)(&raw mut next, &raw mut item, id_str.as_ptr(), id_str.len());
      let mut item = next;

      if let Some(icon_id) = icon {
         let mut next = RawMenuItem::zeroed();
         (syms.with_icon)(&raw mut next, &raw mut item, icon_id);
         item = next;
      }

      if action.danger
         && let Some(with_color) = syms.with_color
      {
         let mut next = RawMenuItem::zeroed();
         with_color(&raw mut next, &raw mut item, 2);
         item = next;
      }
      item
   }
}

/// A native `MenuItem::Action` with our `Rc<dyn Fn>` click handler, at the
/// offsets `sigs` decoded.
fn action_item(
   syms: &MenuSymbols,
   action: &ActionMeta,
   target: Target,
   message: Option<&MessageCopy>,
) -> Option<RawMenuItem> {
   let token = register_click(PendingClick {
      action: action.id,
      target,
      message: message.cloned(),
   });
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let at = &syms.layout;
   let mut item = RawMenuItem::zeroed();
   item.put(0, at.action_tag);
   let handler = if matches!(target, Target::Status(_)) {
      ON_POPOUT_MENU
   } else {
      ON_CONTEXT_MENU
   };
   item.put(at.on_click_tag, handler);
   item.put(at.on_click, rc_ptr);
   item.put(at.on_click + 8, &raw const MENU_ACTION_VTBL);
   Some(finish_item(syms, item, at.props, action, None, false))
}

/// The kind of items a menu being filled holds, and how to add more.
#[derive(Clone, Copy)]
enum MenuRows<'a> {
   Native(&'a MenuSymbols),
   Items(&'a ItemRows),
}

impl MenuRows<'_> {
   const fn size(self) -> usize {
      match self {
         Self::Native(syms) => syms.layout.size,
         Self::Items(rows) => rows.menu.size,
      }
   }

   const fn separator(self) -> Option<u64> {
      match self {
         Self::Native(syms) => syms.separator_tag,
         Self::Items(rows) => rows.menu.style.separator,
      }
   }

   /// The index of the row Discord gave id `id` in `vec`.
   fn find(self, vec: *const RawMenuVec, id: &str) -> Option<usize> {
      match self {
         Self::Native(syms) => {
            native_index(syms, vec, id)
               .or_else(|| self.unnamed(syms.layout.size, vec, id))
               .or_else(|| labelled_as(syms, vec, id))
         },
         // Read whole, as these items' id has no located offset.
         Self::Items(rows) => {
            menu_items(vec, rows.menu.size)?
               .chunks_exact(rows.menu.size)
               .position(|item| inline_at(item, id.as_bytes()).is_some())
               .or_else(|| labelled_as(rows, vec, id))
         },
      }
   }

   /// The index of a row web gives id `id` but the client gives none.
   fn unnamed(self, size: usize, vec: *const RawMenuVec, id: &str) -> Option<usize> {
      let items = menu_items(vec, size)?;
      let tags = item_tags(vec, size)?;
      let separator = self.separator()?;
      match id {
         "mute-channel" => labelled_row(items, size, separator, mute_label(0)?),
         "unmute-channel" => labelled_row(items, size, separator, mute_label(1)?),
         "roles" => roles_row(&tags, separator),
         "edit-category" => {
            let Self::Native(syms) = self else {
               return None;
            };
            named_row(syms, items, &EDIT_CATEGORY.text())
         },
         _ => None,
      }
   }

   /// The index of the first separator of `vec` at or after `from`.
   fn next_separator(self, vec: *const RawMenuVec, from: usize) -> Option<usize> {
      let tags = item_tags(vec, self.size())?;
      let separator = self.separator()?;
      (from..tags.len()).find(|&at| tags[at] == separator)
   }

   /// The index of the first row in the group that row `at` of `vec` is in, or
   /// `at` where separators can't be told apart.
   fn group_start(self, vec: *const RawMenuVec, at: usize) -> usize {
      let Some((tags, separator)) = item_tags(vec, self.size()).zip(self.separator()) else {
         return at;
      };
      tags
         .iter()
         .take(at)
         .rposition(|&tag| tag == separator)
         .map_or(0, |separator| separator + 1)
   }

   fn last_separator(self, vec: *const RawMenuVec) -> Option<usize> {
      let separator = self.separator()?;
      item_tags(vec, self.size())?
         .iter()
         .rposition(|tag| *tag == separator)
   }

   fn push_separator(self, vec: *mut RawMenuVec) {
      let Some(tag) = self.separator() else {
         return;
      };
      // SAFETY: `sigs` found the menu's own push.
      let push = match self {
         Self::Native(syms) => syms.vec_push,
         Self::Items(rows) => rows.pusher(),
      };
      let mut separator = RawMenuItem::zeroed();
      separator.put(0, tag);
      // SAFETY: `push` copies one item, which fits `separator`; a separator is
      // only its tag.
      unsafe { push.push(vec.cast(), separator.as_mut_ptr()) };
   }

   /// Pushes `row`, returning how many items it took.
   fn push(self, vec: *mut RawMenuVec, row: &crate::menus::Shown) -> usize {
      // SAFETY: `vec` is the live `Vec` the builder filled.
      let before = unsafe { (*vec).len };
      match self {
         Self::Native(syms) => push_surface_row(syms, vec, row),
         Self::Items(rows) => {
            push_item_row(
               rows,
               vec,
               &TokenRow {
                  token:   row.token,
                  label:   &row.label,
                  danger:  row.danger,
                  checked: row.checked,
                  radio:   row.radio,
                  icon:    row.icon.as_deref(),
                  color:   row_color(row.color, row.disabled),
                  child:   false,
               },
               &row.children,
            );
         },
      }
      // SAFETY: as above; the pushes only appended.
      unsafe { (*vec).len }.saturating_sub(before)
   }
}

/// Pushes `row`, which opens `children`. Without the menu's submenus, they go
/// flat in its place.
fn push_item_row(
   rows: &ItemRows,
   vec: *mut RawMenuVec,
   row: &TokenRow<'_>,
   children: &[ShownChild],
) {
   let opens = !children.is_empty();
   if opens && rows.menu.style.submenu.is_none() {
      push_item_children(rows, vec, children);
      return;
   }
   if opens {
      keep_item_children(row.token, children);
   }
   push_item(rows, vec, opens, row);
}

/// Pushes the rows of a `menus` submenu.
fn push_item_children(rows: &ItemRows, vec: *mut RawMenuVec, children: &[ShownChild]) {
   for child in children {
      if child.separator {
         MenuRows::Items(rows).push_separator(vec);
      } else {
         push_item_row(rows, vec, &child_row(child, true), &child.children);
      }
   }
}

/// A submenu's `child` as the row it draws, in the submenu when `inside`.
fn child_row(child: &ShownChild, inside: bool) -> TokenRow<'_> {
   TokenRow {
      token:   child.token,
      label:   &child.label,
      danger:  child.danger,
      checked: child.checked,
      radio:   child.radio,
      icon:    child.icon.as_deref(),
      color:   row_color(child.color, child.disabled),
      child:   inside,
   }
}

/// Pushes `row`, whose click or, when it `opens` one, submenu carries its
/// token.
fn push_item(rows: &ItemRows, vec: *mut RawMenuVec, opens: bool, row: &TokenRow<'_>) {
   let style = &rows.menu.style;
   let (label, shown) = crate::mana_icons::or_in_label(row.label, row.icon);
   let mut item = new_item(&rows.menu, row.token, &label);
   let icon = crate::menu_sliders::icon(row.token, look(shown.as_deref(), row.color));
   let (icon, checked) = row
      .checked
      .filter(|_| style.icon.is_some())
      .map_or((icon, row.checked), |on| radio(icon, on, row.radio));
   if let (Some(at), Some(icon)) = (style.icon, icon) {
      item.put(at, icon);
   }
   if row.danger
      && let Some(at) = style.color
   {
      item.put(at, ITEM_DANGER);
   }
   if let (Some(at), Some(checked)) = (style.check, checked) {
      item.put(at, true);
      item.put(at + 1, checked);
   }
   if opens && let Some(submenu) = style.submenu {
      item.put(submenu.flag, true);
   }
   // SAFETY: `push` moves one item, which fits `item`, into the live `Vec`.
   unsafe { rows.pusher().push(vec.cast(), item.as_mut_ptr()) };
}

/// The channel menu's "Mute Channel" (0) or "Unmute Channel" (1) in the
/// user's language, by the text's address and length.
fn mute_label(at: usize) -> Option<(usize, usize)> {
   /// A `Message`, whose plain text is a `&'static str` after the tag.
   type Message = [usize; 3];
   let labels = MUTE_LABELS.get()?;
   // Longer than the two messages the function writes.
   let mut out: [Message; 4] = [[0; 3]; 4];
   // SAFETY: `menu::mute_labels` checked the function, which takes only its
   // return slot.
   unsafe {
      let build = std::mem::transmute::<usize, unsafe extern "C" fn(*mut Message) -> *mut Message>(
         labels.messages,
      );
      build(out.as_mut_ptr());
   }
   let [tag, ptr, len] = *out.get(at)?;
   (tag.to_ne_bytes()[0] == labels.plain && ptr != 0 && len != 0).then_some((ptr, len))
}

/// The index of the row whose label is the static text at `label`. Separators
/// are skipped, as what follows their tag is left over from other rows.
fn labelled_row(
   items: &[u8],
   size: usize,
   separator: u64,
   (ptr, len): (usize, usize),
) -> Option<usize> {
   let label = [ptr.to_ne_bytes(), len.to_ne_bytes()];
   items.chunks_exact(size).position(|item| {
      !item.starts_with(&separator.to_ne_bytes())
         && item.as_chunks().0.windows(2).any(|words| *words == label)
   })
}

/// The index of the row [`ROWS`] knows as `name`.
fn labelled_as(menu: &impl Rows, vec: *const RawMenuVec, name: &str) -> Option<usize> {
   let (_, labels) = ROWS.iter().find(|(known, _)| *known == name)?;
   let items = menu_items(vec, menu.size())?;
   labels
      .iter()
      .find_map(|label| named_row(menu, items, &label.text()))
}

/// The index of the row `menu` labels `name`.
fn named_row(menu: &impl Rows, items: &[u8], name: &str) -> Option<usize> {
   items
      .chunks_exact(menu.size())
      .position(|item| menu.label(item).is_some_and(|label| label == name))
}

/// The index of a member's "Role" submenu, the one submenu alone in the group
/// above the last one.
fn roles_row(tags: &[u64], separator: u64) -> Option<usize> {
   const SUBMENU: u64 = 0;
   let last = tags.iter().rposition(|tag| *tag == separator)?;
   let row = last.checked_sub(1)?;
   let first = row.checked_sub(1)?;
   (tags[row] == SUBMENU && tags[first] == separator).then_some(row)
}

/// The rows `menus` listeners add to the menu `opened` describes, less the
/// ones [`place_surface_rows`] put among Discord's.
fn surface_rows(
   menu: MenuRows<'_>,
   vec: *mut RawMenuVec,
   opened: Option<&crate::menus::Opened>,
) -> Vec<crate::menus::Shown> {
   opened.map_or_else(Vec::new, |opened| {
      SURFACE_SUBMENUS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .begin(Building::Menu);
      place_surface_rows(menu, vec, crate::menus::rows(opened))
   })
}

/// Takes Discord's rows with one of `ids` out of the message menu `vec`, and
/// the separators that leaves with nothing above them.
fn hide_rows(syms: &MenuSymbols, vec: *mut RawMenuVec, ids: &[&str]) {
   let (Some(&drop), Some(separator)) = (ITEM_DROP.get(), syms.separator_tag) else {
      return;
   };
   let mut going = ids
      .iter()
      .filter_map(|id| native_index(syms, vec, id))
      .collect::<Vec<_>>();
   going.sort_unstable();
   going.dedup();
   if going.is_empty() {
      return;
   }
   let size = syms.layout.size;
   // SAFETY: `vec` is the live `Vec` of the menu's items, plain values `size`
   // bytes apart that Rust moves by copying.
   let items =
      unsafe { std::slice::from_raw_parts_mut((*vec).ptr.cast::<u8>(), (*vec).len * size) };
   let mut at = 0;
   let kept = keep_items(items, size, |_| {
      at += 1;
      going.binary_search(&(at - 1)).is_err()
   });
   for item in items[kept * size..].chunks_exact_mut(size) {
      // SAFETY: a whole live item of the type `drop` takes, which the `Vec`
      // no longer counts below.
      unsafe { drop(item.as_mut_ptr()) };
   }
   let left = tidy_separators(&mut items[..kept * size], size, separator);
   // SAFETY: the live `Vec`. The items left out are dropped, or separators,
   // which own nothing.
   unsafe { (*vec).len = left };
}

/// Puts the items `stays` turns down behind the others, both in their order,
/// and answers how many others there are.
fn keep_items(items: &mut [u8], size: usize, mut stays: impl FnMut(&[u8]) -> bool) -> usize {
   let mut kept = 0;
   for at in 0..items.len() / size {
      if stays(&items[at * size..][..size]) {
         items[kept * size..(at + 1) * size].rotate_right(size);
         kept += 1;
      }
   }
   kept
}

/// Puts the separators with no row above or below them behind the other items
/// and answers how many others there are.
fn tidy_separators(items: &mut [u8], size: usize, separator: u64) -> usize {
   let mut after_row = false;
   let kept = keep_items(items, size, |item| {
      let separator = item.starts_with(&separator.to_ne_bytes());
      let stays = after_row || !separator;
      after_row = !separator;
      stays
   });
   if after_row {
      kept
   } else {
      kept.saturating_sub(1)
   }
}

/// Puts each row that names a place among Discord's own rows there: first in
/// the group holding one of `lead`, else right after the row in `after`, right
/// before the one in `before`, last in the group holding one of `group`, or
/// else, for an `alone` row, in a group above the last one that such rows of
/// its plugin share. Returns the rows this menu has no such place for.
fn place_surface_rows(
   menu: MenuRows<'_>,
   vec: *mut RawMenuVec,
   rows: Vec<crate::menus::Shown>,
) -> Vec<crate::menus::Shown> {
   // Rows already placed after each native row, so the next one goes below
   // them.
   let mut below = HashMap::<String, usize>::new();
   // The same for those at the start of a native row's group.
   let mut leading = HashMap::<String, usize>::new();
   let mut grouped = None;
   let mut left = Vec::new();
   if let MenuRows::Native(syms) = menu {
      let hidden = rows
         .iter()
         .flat_map(|row| row.hide.iter().map(String::as_str))
         .collect::<Vec<_>>();
      hide_rows(syms, vec, &hidden);
   }
   for row in rows {
      // SAFETY: `vec` is the live `Vec` the builder filled.
      let before = unsafe { (*vec).len };
      let after = row
         .after
         .as_deref()
         .and_then(|id| Some((id, menu.find(vec, id)?)));
      let before_row = || menu.find(vec, row.before.as_deref()?);
      let group = || row.group.iter().find_map(|id| menu.find(vec, id));
      let lead = row
         .lead
         .iter()
         .find_map(|id| Some((id, menu.find(vec, id)?)));
      let after = after.filter(|_| lead.is_none());
      let (to, alone) = if let Some((id, at)) = lead {
         let placed = leading.get(id).copied().unwrap_or_default();
         ((menu.group_start(vec, at) + placed).min(at), false)
      } else if let Some((id, at)) = after {
         (at + 1 + below.get(id).copied().unwrap_or_default(), false)
      } else if let Some(at) = before_row() {
         (at, false)
      } else if let Some(at) = group() {
         (menu.next_separator(vec, at).unwrap_or(before), false)
      } else if let Some(at) = menu.last_separator(vec)
         && (row.alone || row.group.iter().any(|id| id == ABOVE_LAST))
      {
         // The separator an `alone` row brings is the last from then on.
         if row.alone && grouped.as_ref() != Some(&row.plugin) {
            (at + 1, true)
         } else {
            (at, false)
         }
      } else {
         left.push(row);
         continue;
      };
      let mut pushed = menu.push(vec, &row);
      if pushed == 0 {
         continue;
      }
      if let Some((id, _)) = after {
         *below.entry(id.to_owned()).or_default() += pushed;
      }
      if let Some((id, _)) = lead {
         let placed = leading.entry(id.clone()).or_default();
         // A separator among the new items starts the native row's group anew.
         *placed = menu
            .last_separator(vec)
            .filter(|&at| at >= before)
            .map_or_else(|| *placed + pushed, |at| before + pushed - at - 1);
      }
      if alone {
         menu.push_separator(vec);
         pushed += 1;
         grouped = Some(row.plugin.clone());
      }
      // SAFETY: as above, and the target is within the items that were there
      // before the pushes.
      unsafe { move_tail(vec, menu.size(), to.min(before), pushed) };
   }
   left
}

/// Appends `rows` to the menu's last group, those that go apart after a
/// separator unless the menu ends with one.
fn append_surface_rows(menu: MenuRows<'_>, vec: *mut RawMenuVec, rows: &[crate::menus::Shown]) {
   for row in rows {
      // SAFETY: `vec` is the live `Vec` the builder filled.
      let len = unsafe { (*vec).len };
      if row.apart && len > 0 && menu.last_separator(vec) != Some(len - 1) {
         menu.push_separator(vec);
      }
      menu.push(vec, row);
   }
}

/// The bytes of `vec`'s items, `size` apart, `None` when it has none.
fn menu_items<'a>(vec: *const RawMenuVec, size: usize) -> Option<&'a [u8]> {
   if vec.is_null() {
      return None;
   }
   // SAFETY: `vec` is a live `Vec` of items `size` bytes apart.
   unsafe {
      let held = &*vec;
      (!held.ptr.is_null() && held.len > 0)
         .then(|| std::slice::from_raw_parts(held.ptr.cast::<u8>(), held.len * size))
   }
}

/// The variant tag each of `vec`'s items starts with.
fn item_tags(vec: *const RawMenuVec, size: usize) -> Option<Vec<u64>> {
   menu_items(vec, size)?
      .chunks_exact(size)
      .map(|item| Some(u64::from_ne_bytes(*item.first_chunk()?)))
      .collect()
}

/// Pushes the native items of one `menus` row onto `vec`.
fn push_surface_row(syms: &MenuSymbols, vec: *mut RawMenuVec, row: &crate::menus::Shown) {
   push_native_row(
      syms,
      vec,
      &TokenRow {
         token:   row.token,
         label:   &row.label,
         danger:  row.danger,
         checked: row.checked,
         radio:   row.radio,
         icon:    row.icon.as_deref(),
         color:   row_color(row.color, row.disabled),
         child:   false,
      },
      &row.children,
   );
}

/// The color of a row, the muted one while it is `disabled`.
fn row_color(color: Option<u32>, disabled: bool) -> Option<u32> {
   /// `--text-muted` in the dark theme, where the theme can't be read.
   const MUTED: u32 = 0x94_95_9C;
   if !disabled {
      return color;
   }
   Some(
      crate::mana_theme::read_token("text-muted").map_or(MUTED, |color| {
         u32::from(color.r) << 16 | u32::from(color.g) << 8 | u32::from(color.b)
      }),
   )
}

/// Pushes `row`, which opens `children` when it has some.
fn push_native_row(
   syms: &MenuSymbols,
   vec: *mut RawMenuVec,
   row: &TokenRow<'_>,
   children: &[ShownChild],
) {
   let item = if children.is_empty() {
      token_item(syms, row)
   } else if let Some(item) = syms
      .submenu
      .and_then(|submenu| surface_submenu_item(syms, &submenu, row, children))
   {
      Some(item)
   } else {
      // Without one of Discord's submenus to copy, the children go flat,
      // drawn as the menu's own rows.
      push_native_children(syms, vec, children, row.child);
      None
   };
   if let Some(mut item) = item {
      // SAFETY: `vec_push` copies one `MenuItem`, which fits `item`.
      unsafe { syms.vec_push.push(vec.cast(), item.as_mut_ptr()) };
   }
}

/// Pushes a submenu's `children`, `inside` it or flat.
fn push_native_children(
   syms: &MenuSymbols,
   vec: *mut RawMenuVec,
   children: &[ShownChild],
   inside: bool,
) {
   for child in children {
      if child.separator {
         MenuRows::Native(syms).push_separator(vec);
      } else {
         push_native_row(syms, vec, &child_row(child, inside), &child.children);
      }
   }
}

/// [`item_index`] in a menu of `MenuItem`s, whose inline id
/// [`inline_id_offset`] found.
fn native_index(syms: &MenuSymbols, vec: *const RawMenuVec, id: &str) -> Option<usize> {
   item_index(vec, syms.layout.size, syms.id_offset?, id)
}

/// The index of the item Discord gave id `id` in the menu `vec`, whose items
/// are `size` bytes and keep a short id inline at `id_at`.
fn item_index(vec: *const RawMenuVec, size: usize, id_at: usize, id: &str) -> Option<usize> {
   let len = u8::try_from(id.len()).ok()?;
   if id_at + 1 + id.len() > size {
      return None;
   }
   menu_items(vec, size)?.chunks_exact(size).position(|item| {
      item.get(id_at) == Some(&len) && item.get(id_at + 1..id_at + 1 + id.len()) == Some(id.as_bytes())
   })
}

/// Moves the last `count` items of `vec` to index `to`, shifting the items
/// from `to` on down. Items are plain Rust values, so moving their bytes moves
/// them.
///
/// # Safety
///
/// `vec` is a live `Vec` of items `size` bytes apart.
unsafe fn move_tail(vec: *mut RawMenuVec, size: usize, to: usize, count: usize) {
   // SAFETY: the caller's guarantee.
   let held = unsafe { &mut *vec };
   if held.ptr.is_null() || count == 0 || to + count > held.len {
      return;
   }
   // SAFETY: the items from `to` to the end are initialized and owned by the
   // vector.
   let tail = unsafe {
      std::slice::from_raw_parts_mut(held.ptr.cast::<u8>().add(to * size), (held.len - to) * size)
   };
   tail.rotate_right(count * size);
}

/// A `menus` row as [`token_item`] draws it.
struct TokenRow<'a> {
   /// The press token, which stands in for the row's id.
   token:   u64,
   label:   &'a str,
   danger:  bool,
   checked: Option<bool>,
   /// [`crate::menus::Row::radio`].
   radio:   bool,
   icon:    Option<&'a str>,
   /// [`crate::menus::Row::color`].
   color:   Option<u32>,
   /// Whether it sits in a submenu, where a row without an icon shows none
   /// instead of the puzzle piece.
   child:   bool,
}

/// What [`finish_item`] needs of a `menus` row.
fn token_meta(row: &TokenRow<'_>) -> ActionMeta {
   let (label, icon) = crate::mana_icons::or_in_label(row.label, row.icon);
   ActionMeta {
      id: row.token,
      label,
      icon,
      color: row.color,
      #[cfg(x86_desktop)]
      asset: None,
      danger: row.danger,
      priority: 0,
      has_visible: false,
      // Only read by `finish_item` to tell submenu rows apart.
      parent: row.child.then_some(row.token),
      place: None,
      owner: Owner::Js,
      plugin: String::new(),
      kind: MenuTarget::Message,
   }
}

/// A native `MenuItem::Action` whose press sends `row.token` to
/// [`crate::menus::press`].
fn token_item(syms: &MenuSymbols, row: &TokenRow<'_>) -> Option<RawMenuItem> {
   let token = row.token;
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let at = &syms.layout;
   let mut item = RawMenuItem::zeroed();
   item.put(0, at.action_tag);
   item.put(at.on_click_tag, HANDLER.get());
   item.put(at.on_click, rc_ptr);
   item.put(at.on_click + 8, &raw const MENU_ACTION_VTBL);
   Some(finish_item(
      syms,
      item,
      at.props,
      &token_meta(row),
      row.checked,
      row.radio,
   ))
}

/// `menus` submenus' children and their case of click handler by submenu token,
/// kept until the submenu opens.
static SURFACE_SUBMENUS: LazyLock<Mutex<ClickTable<Submenu>>> =
   LazyLock::new(|| Mutex::new(ClickTable::new()));

type Submenu = (u64, Vec<ShownChild>);

/// The children of `menus` rows in menus of [`ItemMenu`] items, by the press
/// token of the row, which such a menu asks a submenu by.
static ITEM_SUBMENUS: LazyLock<Mutex<HashMap<u64, Vec<ShownChild>>>> =
   LazyLock::new(|| Mutex::new(HashMap::new()));

/// Keeps row `token`'s `children` for when its submenu opens.
fn keep_item_children(token: u64, children: &[ShownChild]) {
   /// Rows kept before the ones that no longer stand for a press go.
   const KEPT: usize = 64;
   let mut held = ITEM_SUBMENUS.lock().unwrap_or_else(PoisonError::into_inner);
   if held.len() >= KEPT && !held.contains_key(&token) {
      held.retain(|&token, _| crate::menus::holds(token));
   }
   held.insert(token, children.to_vec());
}

/// `menus` submenus' builder vtable, entering [`build_surface_submenu`].
static SURFACE_SUBMENU_VTBL: OnceLock<Option<RcFnVtbl>> = OnceLock::new();

fn surface_submenu_vtbl() -> Option<&'static RcFnVtbl> {
   SURFACE_SUBMENU_VTBL
      .get_or_init(|| {
         let build = build_surface_submenu as *const () as usize;
         let call = if crate::X86_CODE {
            Some(build)
         } else {
            phoenix_hook::image::sret_callee(build)
         }?;
         let call = ptr::with_exposed_provenance::<c_void>(call);
         Some(RcFnVtbl {
            drop_in_place: ptr::null(),
            size: size_of::<u64>(),
            align: align_of::<u64>(),
            call_once: call,
            call_mut: call,
            call,
            extra: ptr::null(),
         })
      })
      .as_ref()
}

/// Keeps `children` for when their submenu opens, by the token this returns.
fn keep_children(children: &[ShownChild]) -> u64 {
   SURFACE_SUBMENUS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert((HANDLER.get(), children.to_vec()))
}

/// `row` as a native submenu listing `children` when it opens.
fn surface_submenu_item(
   syms: &MenuSymbols,
   submenu: &SubmenuLayout,
   row: &TokenRow<'_>,
   children: &[ShownChild],
) -> Option<RawMenuItem> {
   if submenu.props_size != syms.layout.props_size {
      return None;
   }
   let vtbl = surface_submenu_vtbl()?;
   let token = keep_children(children);
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let mut item = RawMenuItem::zeroed();
   item.put(0, submenu.tag);
   item.put(submenu.builder, rc_ptr);
   item.put(submenu.builder + 8, ptr::from_ref(vtbl));
   if crate::menus::on_status(row.token) {
      // As in `submenu_item`: only a submenu with a click handler stays open
      // in the status dropdown.
      let click = gpui::alloc_rc_u64(row.token)
         .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(row.token)))?;
      item.put(submenu.kind, 1u64);
      item.put(submenu.kind + 8, click);
      item.put(submenu.kind + 16, &raw const MENU_ACTION_VTBL);
   } else {
      item.put(submenu.kind, submenu.kind_value);
   }
   Some(finish_item(
      syms,
      item,
      submenu.props,
      &token_meta(row),
      row.checked,
      row.radio,
   ))
}

/// A `menus` submenu's builder, `fn(&self) -> Vec<MenuItem>`, which Discord
/// runs when the submenu opens.
unsafe extern "C" fn build_surface_submenu(
   out: *mut RawMenuVec,
   data: *const u64,
) -> *mut RawMenuVec {
   if out.is_null() {
      return out;
   }
   // SAFETY: Discord passes the return slot, written before anything else.
   unsafe {
      out.write(RawMenuVec {
         cap: 0,
         ptr: ptr::without_provenance_mut(align_of::<u64>()),
         len: 0,
      });
   }
   let _ = std::panic::catch_unwind(|| {
      let (Some(syms), false) = (MENU_SYMS.get(), data.is_null()) else {
         return;
      };
      // SAFETY: `data` points to the token `alloc_rc_u64` stored.
      let token = unsafe { ptr::read_unaligned(data) };
      let Some((handler, children)) = SURFACE_SUBMENUS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .map
         .get(&token)
         .cloned()
      else {
         return;
      };
      with_handler(handler, || push_native_children(syms, out, &children, true));
   });
   out
}

/// The layout plugin submenus copy, with [`SUBMENU_VTBL`] set up for it.
fn submenu(ix: &crate::located::LazyIndex<'_>) -> Option<SubmenuLayout> {
   let layout = crate::located::SUBMENU
      .get(ix)
      .inspect_err(|err| log::warn!("desktop context menu: {err}, submenus show inline"))
      .ok()?;
   let build = build_submenu as *const () as usize;
   let Some(call) = (if crate::X86_CODE {
      Some(build)
   } else {
      phoenix_hook::image::sret_callee(build)
   }) else {
      log::warn!("desktop context menu: no memory for the submenu thunk, submenus show inline");
      return None;
   };
   let call = ptr::with_exposed_provenance::<c_void>(call);
   SUBMENU_VTBL.get_or_init(|| {
      RcFnVtbl {
         drop_in_place: ptr::null(),
         size: size_of::<u64>(),
         align: align_of::<u64>(),
         call_once: call,
         call_mut: call,
         call,
         extra: ptr::null(),
      }
   });
   Some(layout)
}

/// A native submenu whose builder lists `action`'s children when it opens.
fn submenu_item(
   syms: &MenuSymbols,
   submenu: &SubmenuLayout,
   action: &ActionMeta,
   target: Target,
   message: Option<&MessageCopy>,
) -> Option<RawMenuItem> {
   let vtbl = SUBMENU_VTBL.get()?;
   if submenu.props_size != syms.layout.props_size {
      return None;
   }
   let token = SUBMENUS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(PendingSubmenu {
         parent: action.id,
         target,
         message: message.cloned(),
      });
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let mut item = RawMenuItem::zeroed();
   item.put(0, submenu.tag);
   item.put(submenu.builder, rc_ptr);
   item.put(submenu.builder + 8, ptr::from_ref(vtbl));
   if matches!(target, Target::Status(_)) {
      // The status dropdown's own submenus (Idle, Do Not Disturb, Invisible)
      // carry a click handler past the builder, `Some` under 1, and it keeps
      // only those open as the pointer moves into them.
      let click = register_click(PendingClick {
         action: action.id,
         target,
         message: None,
      });
      let click = gpui::alloc_rc_u64(click)
         .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(click)))?;
      item.put(submenu.kind, 1u64);
      item.put(submenu.kind + 8, click);
      item.put(submenu.kind + 16, &raw const MENU_ACTION_VTBL);
   } else {
      item.put(submenu.kind, submenu.kind_value);
   }
   Some(finish_item(syms, item, submenu.props, action, None, false))
}

/// A submenu's rows as the plugin labels them now, by parent row and the id
/// of the thing the menu is on.
static LABELS: LazyLock<Mutex<MenuCache<Vec<ChoiceSpec>>>> =
   LazyLock::new(|| Mutex::new(MenuCache::new()));

/// A submenu's rows as they show: relabeled, then without those whose
/// `visible` says no, so a relabel answer still lines up with every row.
fn submenu_rows(
   children: &mut Vec<ActionMeta>,
   parent: u64,
   target: Target,
   message: Option<&MessageCopy>,
) {
   relabel(children, parent, target);
   children.retain(|child| is_action_visible(child, target, message));
}

/// Gives `children` the labels the plugin would write for the thing this menu
/// is on, so a row can read "Unfavorite" rather than "Favorite".
///
/// Discord rebuilds an open submenu as often as an open menu, so the answer
/// is kept briefly the way [`shown`] keeps its own, and the rows the plugin
/// registered stand whenever it answers nothing, answers an empty list, or
/// answers a list of another length.
fn relabel(children: &mut [ActionMeta], parent: u64, target: Target) {
   let key = MenuKey {
      action:   parent,
      target:   target.id(),
      snapshot: 0,
   };
   if matches!(target, Target::Message { .. }) {
      return;
   }
   let Some(owner) = children.first().map(|child| child.owner) else {
      return;
   };
   let now = std::time::Instant::now();
   let epoch = {
      let held = LABELS.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(rows) = held.fresh(&key, now) {
         apply_relabel(children, rows);
         return;
      }
      held.epoch
   };
   // The guest call runs without the lock so another menu or worker click does
   // not wait on it.
   let fresh = ask_children(owner, parent, target);
   let rows = {
      let mut held = LABELS.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(rows) = fresh {
         held.insert_if_current(epoch, key, rows.clone(), now);
         rows
      } else if let Some((cached, _)) = held.map.get(&key) {
         cached.clone()
      } else {
         return;
      }
   };
   apply_relabel(children, &rows);
}

fn apply_relabel(children: &mut [ActionMeta], rows: &[ChoiceSpec]) {
   if rows.len() != children.len() {
      return;
   }
   for (child, row) in children.iter_mut().zip(rows) {
      child.label.clone_from(&row.label);
      child.icon = crate::mana_icons::text(row.icon.as_ref());
      child.danger = row.danger;
   }
}

/// Asks whichever engine registered a submenu's rows what they should say.
/// `parent` is the row the submenu hangs off, which is how the JS registry
/// knows it, while a wasm row carries its own plugin side id.
fn ask_children(owner: Owner, parent: u64, target: Target) -> Option<Vec<ChoiceSpec>> {
   match owner {
      Owner::Wasm { action, .. } => {
         phoenix_runtime::wasm_menu_children(action, target.kind(), target.id())
      },
      Owner::Js => {
         let engine = phoenix_runtime::try_engine()?;
         crate::js::ui::menu_children(&engine, parent, target.kind(), target.id())
      },
      Owner::Tab(_) => None,
   }
}

/// The rows registered under row `parent`, in order.
fn children_of(parent: u64) -> Vec<ActionMeta> {
   ACTIONS.read().map_or_else(
      |_| Vec::new(),
      |guard| {
         guard
            .iter()
            .filter(|child| child.parent == Some(parent))
            .cloned()
            .collect()
      },
   )
}

/// A plugin submenu's builder, `fn(&self) -> Vec<MenuItem>`, which Discord
/// runs when the submenu opens.
unsafe extern "C" fn build_submenu(out: *mut RawMenuVec, data: *const u64) -> *mut RawMenuVec {
   if out.is_null() {
      return out;
   }
   // An empty `Vec<MenuItem>`'s pointer is the items' alignment. A menu that
   // registers submenus has decoded it, off its own pusher or the chat menu's.
   let align = MENU_SYMS
      .get()
      .and_then(|syms| syms.item_align)
      .or_else(|| SEARCH_MENU.get().map(|menu| menu.item_align))
      .unwrap_or(align_of::<u64>());
   // SAFETY: Discord passes the return slot, written before anything else.
   unsafe { out.write(RawMenuVec::empty(align)) };
   let _ = std::panic::catch_unwind(|| {
      let (Some(syms), false) = (MENU_SYMS.get(), data.is_null()) else {
         return;
      };
      // SAFETY: `data` points to the token `alloc_rc_u64` stored.
      let token = unsafe { ptr::read_unaligned(data) };
      let Some(pending) = SUBMENUS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .map
         .get(&token)
         .cloned()
      else {
         return;
      };
      let mut children = children_of(pending.parent);
      submenu_rows(
         &mut children,
         pending.parent,
         pending.target,
         pending.message.as_ref(),
      );
      begin_rows(Building::Part);
      for child in &children {
         if let Some(mut item) = action_item(syms, child, pending.target, pending.message.as_ref())
         {
            // SAFETY: `out` is the empty `Vec<MenuItem>` written above, grown
            // by Discord's own push.
            unsafe { syms.vec_push.push(out.cast(), item.as_mut_ptr()) };
         }
      }
   });
   out
}

/// `MessageContextMenu` on macOS, arm64
/// ([`phoenix_sigs::locate::menu::message_context_menu`]).
///
/// The builder takes `x0` input, `x1` the context the item constructors take,
/// `x2`..`x5` and `d0`, and returns `Vec<MenuItem>` through `x8`, which a
/// Rust `extern "C"` function returning a 24-byte struct does too, so the
/// detour is native. The item constructors take their result slot in `x8`
/// and are called through `image::sret_caller` thunks, so
/// [`add_rows`] calls them the x86 way.
#[cfg(arm64_desktop)]
mod arm64 {
   use std::{
      ffi::c_void,
      sync::OnceLock,
   };

   use phoenix_hook::image::{
      Image,
      sret_caller,
   };
   use phoenix_runtime::MenuTarget;

   use super::{
      MENU_SYMS,
      MenuSymbols,
      RawMenuVec,
      Target,
      VecPusher,
      active,
      add_rows,
   };

   type BuildFn = unsafe extern "C" fn(
      input: *const c_void,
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
   ) -> RawMenuVec;

   static ORIG: OnceLock<BuildFn> = OnceLock::new();
   static IDS: OnceLock<(usize, usize, usize)> = OnceLock::new();

   /// Discord ids are snowflakes: a millisecond timestamp past 2015 in the top
   /// 42 bits, so anything far smaller or in the future isn't one.
   fn snowflake(value: u64) -> bool {
      (1 << 32..1 << 63).contains(&value)
   }

   pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
      let menu = match crate::located::MESSAGE_CONTEXT_MENU.get(ix) {
         Ok(menu) => menu,
         Err(err) => {
            log::warn!("desktop context menu: {err}, skipping");
            return;
         },
      };
      let thunks = (
         sret_caller(menu.props_new),
         sret_caller(menu.with_id),
         sret_caller(menu.with_icon),
      );
      let (Some(props_new), Some(with_id), Some(with_icon)) = thunks else {
         log::warn!("desktop context menu: no memory for the constructor thunks");
         return;
      };
      // SAFETY: runs from `prepare` before Discord's threads; `detour` has the
      // builder's arm64 signature.
      let Some(orig) = (unsafe {
         crate::hook::<BuildFn>(
            image,
            menu.build_fn,
            detour as *const () as usize,
            "desktop context menu: hook failed",
         )
      }) else {
         return;
      };
      let _ = ORIG.set(orig);
      // SAFETY: the thunks take the constructors' arguments the x86 way, result
      // slot first, and `vec_push` is plain.
      let mut syms = unsafe {
         MenuSymbols {
            orig_build:        None,
            msg_ptr_offset:    0,
            msg_id_offset:     menu.message_id_offset,
            channel_id_offset: menu.channel_id_offset,
            props_new:         std::mem::transmute::<usize, super::PropsNewFn>(props_new),
            with_id:           std::mem::transmute::<usize, super::WithIdFn>(with_id),
            with_icon:         std::mem::transmute::<usize, super::WithIconFn>(with_icon),
            with_color:        menu
               .with_color
               .and_then(sret_caller)
               .map(|func| std::mem::transmute::<usize, super::WithColorFn>(func)),
            vec_push:          VecPusher::new(menu.vec_push),
            item_align:        super::message_item_align(ix),
            separator_tag:     menu.separator_tag,
            layout:            menu.layout,
            id_offset:         None,
            label_offset:      None,
            submenu:           super::submenu(ix),
         }
      };
      syms.id_offset = super::inline_id_offset(&syms);
      syms.label_offset = super::label_offset(&syms);
      let _ = MENU_SYMS.set(syms);
      let _ = IDS.set((menu.message_id_offset, menu.channel_id_offset, menu.message));
      log::info!("desktop context menu: hooked MessageContextMenu {menu:x?}");
      super::install_target_menus(image, ix);
      super::install_button_menus(image, ix);
      #[cfg(x86_desktop)]
      super::install_dropdown(image, ix);
   }

   unsafe extern "C" fn detour(
      input: *const c_void,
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
   ) -> RawMenuVec {
      let orig = *ORIG.get().expect("the detour only runs once ORIG is set");
      let active = active(MenuTarget::Message) > 0;
      let wanted = active || crate::double_click::pending();
      // The input is consumed by the builder, so its ids are read first.
      let captured = match (IDS.get(), input.is_null(), wanted) {
         (Some(&(id_at, channel_at, message_at)), false, true) => {
            // SAFETY: `input` is the live `MessageContextMenu` input, whose
            // ids and `&Message` the builder loads from these offsets.
            let (id, channel, message) = unsafe {
               (
                  input.byte_add(id_at).cast::<u64>().read_unaligned(),
                  input.byte_add(channel_at).cast::<u64>().read_unaligned(),
                  input
                     .byte_add(message_at)
                     .cast::<*const u8>()
                     .read_unaligned(),
               )
            };
            if active && snowflake(id) && message.is_null() {
               super::lose_message(super::MessageMenu::Chat);
            }
            let json = (active && snowflake(id) && !message.is_null())
               // SAFETY: the input holds the live `&Message` the menu is for.
               .then(|| unsafe { super::remember_message(message, id, super::MessageMenu::Chat) })
               .flatten();
            (snowflake(id) && snowflake(channel)).then_some(super::Captured {
               target: Target::Message { id, channel },
               json,
            })
         },
         _ => None,
      };
      // SAFETY: forwards every register to the original builder.
      let mut out = unsafe { orig(input, a1, a2, a3, a4, a5, a6, a7, f0, f1, f2, f3) };
      if let (Some(captured), Some(syms)) = (captured, MENU_SYMS.get()) {
         let message = captured.target.id();
         if let Some(press) = crate::double_click::take_press(message)
            && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
               super::press_item(syms, &raw mut out, &press)
            }))
            .unwrap_or(false)
         {
            crate::double_click::pressed(message);
            return out;
         }
         if crate::double_click::hidden(message) {
            out.len = 0;
            return out;
         }
         if active && let Some(item_align) = syms.item_align {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
               add_rows(
                  syms,
                  item_align,
                  &raw mut out,
                  captured.target,
                  captured.json.as_ref(),
               );
            }));
         }
      }
      out
   }
}

/// Finds where `with_id` stores a short id by giving one to a blank action
/// item. The id moves with the item's variant.
fn inline_id_offset(syms: &MenuSymbols) -> Option<usize> {
   const PROBE: &str = "zq";
   let mut blank = RawMenuItem::zeroed();
   blank.put(0, syms.layout.action_tag);
   let mut named = RawMenuItem::zeroed();
   // SAFETY: `with_id` reads one item and writes one into buffers that fit
   // it. A two-byte id stays inline, so `named` owns nothing to free.
   unsafe { (syms.with_id)(&raw mut named, &raw mut blank, PROBE.as_ptr(), PROBE.len()) };
   // SAFETY: `named` is `SCRATCH_CAP` bytes, which `layout.size` fits.
   let bytes = unsafe { std::slice::from_raw_parts(named.as_mut_ptr(), syms.layout.size) };
   inline_at(bytes, PROBE.as_bytes())
}

/// Where `bytes` hold `text` inline, its length byte first.
fn inline_at(bytes: &[u8], text: &[u8]) -> Option<usize> {
   bytes
      .windows(text.len() + 1)
      .position(|window| usize::from(window[0]) == text.len() && &window[1..] == text)
}

/// Finds where `props_new` stores its label by giving it one.
fn label_offset(syms: &MenuSymbols) -> Option<usize> {
   const PROBE: &str = "zq";
   let label = SharedString::from_static(PROBE);
   let mut props = RawMenuItem::zeroed();
   // SAFETY: `props_new` fills `props_size` bytes, which fit `props`. A
   // static label owns nothing to free.
   unsafe { (syms.props_new)(props.as_mut_ptr(), &raw const label, 0, 0) };
   let text = PROBE.as_ptr().addr().to_ne_bytes();
   let (words, _) = props.bytes()[..syms.layout.props_size].as_chunks::<8>();
   let at = words
      .iter()
      .position(|word| *word == text)?
      .checked_sub(1)?
      * 8;
   (props.bytes()[at] == SharedString::STATIC).then_some(at)
}

/// Finds where an [`ItemMenu`] item stores its label by giving it one.
fn item_label_offset(menu: &ItemMenu) -> Option<usize> {
   const PROBE: &[u8] = b"zq";
   let mut label: Text = [0; 3];
   let mut item = RawMenuItem::zeroed();
   // SAFETY: as in `menu_item`. A one-byte id and a two-byte label stay
   // inline, so `item` owns nothing to free.
   unsafe {
      let new = std::mem::transmute::<usize, ItemNewFn>(menu.new);
      let text = std::mem::transmute::<usize, TextFn>(menu.text);
      text(&raw mut label, PROBE.as_ptr(), PROBE.len());
      new(&raw mut item, b"-".as_ptr(), 1, &raw const label);
   }
   inline_at(&item.bytes()[..menu.size], PROBE)
}

/// Runs the requested item's click handler and empties the menu so it never shows.
fn press_item(syms: &MenuSymbols, vec: *mut RawMenuVec, press: &double_click::Press) -> bool {
   type CallFn = unsafe extern "C" fn(*const u8, *const u8, *mut c_void, *mut c_void);

   let id = &press.tap.item;
   let window = press.window;

   let at = &syms.layout;
   let Some(index) = native_index(syms, vec, id) else {
      log::warn!("double click: the menu has no {id:?}");
      return false;
   };
   // SAFETY: `vec` is the `Vec<MenuItem>` the builder just returned, items
   // `at.size` bytes apart, and `index` is one of them.
   let item = unsafe {
      std::slice::from_raw_parts((*vec).ptr.cast::<u8>().add(index * at.size), at.size)
   };
   let word = |offset: usize| {
      item.get(offset..offset + 8).map_or(0, |bytes| {
         usize::from_le_bytes(bytes.try_into().unwrap_or_default())
      })
   };
   let (rc, vtbl) = (word(at.on_click), word(at.on_click + 8) as *const RcFnVtbl);
   if word(0) as u64 != at.action_tag || word(at.on_click_tag) != 0 || rc == 0 || vtbl.is_null() {
      return false;
   }
   // The handler takes the app behind one more pointer than the builder gets
   // it, and no event. Passing the builder's app directly segfaults.
   let mut app = press.app;
   crate::delete_confirm::with_reply(press.tap.shift_reply, || {
      // SAFETY: an `Rc<dyn Fn>` Discord built, whose value follows the two
      // counts at the vtable's alignment.
      unsafe {
         let align = (*vtbl).align.max(1);
         let value = (rc + 16usize.div_ceil(align) * align) as *const u8;
         let call = std::mem::transmute::<*const c_void, CallFn>((*vtbl).call);
         call(value, ptr::null(), window, (&raw mut app).cast());
      }
   });
   // Discord already draws the menu it is building, so a press alone left it
   // open for a moment. An empty menu draws nothing.
   // ponytail: leaks the items (their handlers and labels), a few hundred
   // bytes per double click; drop them through Discord's `Vec<MenuItem>` drop
   // if that ever matters.
   // SAFETY: `vec` is the builder's `Vec<MenuItem>`, whose items stay allocated.
   unsafe { (*vec).len = 0 };
   true
}

#[cfg(test)]
mod tests {
   use std::time::Instant;

   use super::*;

   #[cfg(x86_desktop)]
   #[test]
   fn the_server_of_a_name_menu_is_an_id_and_no_address() {
      const SERVER: u64 = 1_546_985_447_098_425_475;
      struct Frame {
         id:    u64,
         words: [usize; 4],
      }
      let heap = Box::new(SERVER);
      let mut frame = Frame {
         id:    SERVER,
         words: [0, 8, (&raw const *heap).addr(), 0],
      };
      let read = |frame: &Frame, guild| {
         // SAFETY: four words, in a frame with what they point to.
         unsafe { dropdown_server(guild, frame.words.as_ptr()) }
      };
      assert_eq!(
         read(&frame, 42 << 56),
         Some(42 << 56),
         "the argument is one"
      );
      assert_eq!(read(&frame, 487_226_977_336), None);
      frame.words[3] = (&raw const frame.id).addr();
      assert_eq!(read(&frame, 487_226_977_336), Some(SERVER));
      frame.id = 7;
      assert_eq!(read(&frame, 0), None);
      // SAFETY: a null pointer is not read.
      assert_eq!(unsafe { dropdown_server(0, std::ptr::null()) }, None);
   }

   #[test]
   fn a_group_dm_opens_a_channel_menu_and_no_server_menu() {
      let opened = |kind| {
         let opened = target_opened(kind, 7, 0);
         (opened.targets[0], opened.context)
      };
      assert_eq!(opened(1), ("channel", r#"{"channel_id":"7"}"#.to_owned()));
      assert_eq!(opened(3), opened(1));
      assert_eq!(opened(2), ("guild", r#"{"guild_id":"7"}"#.to_owned()));
      assert_eq!(opened(4).0, "folder");
   }

   #[test]
   fn a_press_from_another_account_does_not_run() {
      let made_by = |user| {
         QueuedPress {
            click: PendingClick {
               action:  1,
               target:  Target::User(2),
               message: None,
            },
            user,
         }
      };
      assert!(made_by(Some(1)).runs_for(Some(1)));
      assert!(made_by(None).runs_for(None));
      assert!(!made_by(Some(1)).runs_for(Some(2)));
      assert!(!made_by(Some(1)).runs_for(None));
      assert!(!made_by(None).runs_for(Some(1)));
   }

   #[test]
   fn a_row_registered_again_keeps_its_token() {
      let mut table = ClickTable::new();
      let row = |action| PendingClick {
         action,
         target: Target::Guild(7),
         message: None,
      };
      let child = table.insert(row(1));
      for _ in 0..MAX_PENDING_CLICKS * 2 {
         table.begin(Building::Menu);
         for action in 2..12 {
            table.insert(row(action));
         }
      }
      assert_eq!(table.order.len(), 11);
      assert!(table.map.get(&child) == Some(&row(1)));
      assert_eq!(table.insert(row(1)), child);
   }
   #[test]
   fn item_ids_stay_inline() {
      // `smol_str` keeps 23 bytes inline, and `menus` tokens are the longest.
      for token in [1, 1 << 60, (1_u64 << 61) - 1] {
         assert!(format!("{ITEM_ID}{token}").len() < size_of::<Text>());
      }
   }

   #[test]
   fn the_role_submenu_is_the_one_alone_above_the_last_group() {
      assert_eq!(roles_row(&[2, 4, 0, 4, 2], 4), Some(2));
      assert_eq!(roles_row(&[2, 4, 0, 0, 4, 2], 4), None);
      assert_eq!(roles_row(&[2, 4, 2, 4, 2], 4), None);
      assert_eq!(roles_row(&[0, 4, 2], 4), None);
      assert_eq!(roles_row(&[2], 4), None);
   }

   #[test]
   fn separators_go_with_the_rows_between_them() {
      const LINE: u64 = 7;
      let items = |tags: &[u64]| {
         tags
            .iter()
            .flat_map(|tag| tag.to_ne_bytes())
            .collect::<Vec<_>>()
      };
      let tidied = |tags: &[u64]| {
         let mut items = items(tags);
         let kept = tidy_separators(&mut items, 8, LINE);
         items.truncate(kept * 8);
         items
      };
      assert_eq!(tidied(&[LINE, 1, LINE, LINE, 2, LINE]), items(&[1, LINE, 2]));
      assert_eq!(tidied(&[1, LINE, 2]), items(&[1, LINE, 2]));
      assert_eq!(tidied(&[LINE]), items(&[]));

      let mut rows = items(&[1, 2, 3, 4]);
      let kept = keep_items(&mut rows, 8, |item| {
         ![2, 3].iter().any(|tag: &u64| item == tag.to_ne_bytes())
      });
      assert_eq!((kept, rows), (2, items(&[1, 4, 2, 3])));
   }

   #[test]
   fn a_label_is_found_outside_separators() {
      let row =
         |tag: usize, ptr: usize, len: usize| [tag, 7, ptr, len].map(usize::to_ne_bytes).concat();
      let items = [row(4, 0x1000, 12), row(2, 0x1000, 11), row(0, 0x1000, 12)].concat();
      assert_eq!(labelled_row(&items, 32, 4, (0x1000, 12)), Some(2));
      assert_eq!(labelled_row(&items, 32, 4, (0x2000, 12)), None);
   }

   /// A wrong hash finds no translation, so the row would only be known in
   /// English.
   #[test]
   fn labels_are_looked_up_by_their_own_key() {
      for label in ROWS.iter().flat_map(|(_, labels)| *labels).chain([&EDIT_CATEGORY]) {
         assert_eq!(label.hash, crate::discord_text::xxh64(label.key.as_bytes()), "{}", label.key);
      }
   }

   #[test]
   fn a_row_is_found_by_its_name() {
      const SEPARATOR: u64 = 4;
      const SIZE: usize = 32;

      struct Menu;

      impl Rows for Menu {
         fn size(&self) -> usize {
            SIZE
         }

         fn pusher(&self) -> VecPusher {
            unreachable!("nothing is added")
         }

         fn separator(&self) -> Option<u64> {
            Some(SEPARATOR)
         }

         fn label_at(&self, _item: &[u8]) -> Option<usize> {
            Some(8)
         }

         fn item(&self, _: &ActionMeta, _: Target, _: Option<&MessageCopy>) -> Option<RawMenuItem> {
            None
         }

         fn submenu(
            &self,
            _: &ActionMeta,
            _: Target,
            _: Option<&MessageCopy>,
         ) -> Option<RawMenuItem> {
            None
         }
      }

      let row = |tag: u64, name: &'static str| {
         [tag, SharedString::STATIC.into(), name.as_ptr().addr() as u64, name.len() as u64]
            .map(u64::to_ne_bytes)
            .concat()
      };
      let items = [
         row(2, "Mute Category"),
         row(SEPARATOR, "Edit Category"),
         row(2, "Edit Category"),
         row(2, "Delete Category"),
      ]
      .concat();
      assert_eq!(named_row(&Menu, &items, EDIT_CATEGORY.english), Some(2));
      assert_eq!(named_row(&Menu, &items, "Edit"), None);
   }

   #[test]
   fn rows_move_below_the_row_they_name() {
      const SIZE: usize = 1160;
      const ID_AT: usize = 0x40;
      let ids = ["privacy", "mute", "leave", "sb-1", "sb-2"];
      let mut items = vec![0u8; SIZE * ids.len()];
      for (item, id) in items.as_chunks_mut::<SIZE>().0.iter_mut().zip(ids) {
         item[ID_AT] = u8::try_from(id.len()).unwrap();
         item[ID_AT + 1..=ID_AT + id.len()].copy_from_slice(id.as_bytes());
         assert_eq!(inline_at(item, id.as_bytes()), Some(ID_AT));
      }
      let mut vec = RawMenuVec {
         cap: ids.len(),
         ptr: items.as_mut_ptr().cast(),
         len: ids.len(),
      };
      let index = |vec: &RawMenuVec, id| item_index(ptr::from_ref(vec), SIZE, ID_AT, id);
      assert_eq!(index(&vec, "mute"), Some(1));
      assert_eq!(index(&vec, "mut"), None);
      // SAFETY: `vec` holds `ids.len()` items of `SIZE` bytes.
      unsafe { move_tail(&raw mut vec, SIZE, 1, 2) };
      let order = ["privacy", "sb-1", "sb-2", "mute", "leave"];
      for (at, id) in order.into_iter().enumerate() {
         assert_eq!(index(&vec, id), Some(at));
      }
      // SAFETY: as above; a move past the end changes nothing.
      unsafe { move_tail(&raw mut vec, SIZE, 4, 2) };
      assert_eq!(index(&vec, "leave"), Some(4));
   }

   fn held(id: u64, json: &str, at: Instant) -> HeldMessage {
      HeldMessage {
         id,
         at,
         json: MessageCopy::new(json.to_owned()),
      }
   }

   fn key(action: u64, target: u64, snapshot: u64) -> MenuKey {
      MenuKey {
         action,
         target,
         snapshot,
      }
   }

   fn answered(action: u64, id: u64, now: Instant) -> bool {
      let held = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
      held.fresh(&key(action, id, 0), now).is_some()
   }

   fn answer(action: u64, id: u64, now: Instant) {
      let mut held = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
      let epoch = held.epoch;
      held.insert_if_current(epoch, key(action, id, 0), true, now);
   }

   #[test]
   fn an_old_chat_copy_is_only_a_fallback() {
      // An id no other test holds.
      let id = 0x5EED_0000_0011;
      let old = Instant::now()
         .checked_sub(MENU_MESSAGE_FRESH * 2)
         .expect("the clock is past two freshness windows");
      MENU_MESSAGE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .chat = Some(held(id, "old", old));
      assert!(chat_menu_message(id, true).is_none());
      assert_eq!(chat_menu_message(id, false).as_deref(), Some("old"));
   }

   #[test]
   fn switching_to_another_copy_of_a_message_asks_its_rows_again() {
      // An id no other test answers for.
      let (action, id) = (0x00C0_FFEE, 0x5EED_0000_0007);
      let now = Instant::now();
      let messages = Mutex::new(HeldMessages {
         chat:   Some(held(id, "before", now)),
         search: Some(held(id, "after", now)),
         last:   MessageMenu::Search,
      });
      answer(action, id, now);
      assert_eq!(
         reuse_fresh(&messages, MessageMenu::Chat, id, now).as_deref(),
         Some("before")
      );
      assert!(!answered(action, id, now));
      answer(action, id, now);
      assert!(reuse_fresh(&messages, MessageMenu::Chat, id, now).is_some());
      assert!(answered(action, id, now));
      messages
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .search = Some(held(id, "before", now));
      assert!(reuse_fresh(&messages, MessageMenu::Search, id, now).is_some());
      assert!(answered(action, id, now));
      assert!(reuse_fresh(&messages, MessageMenu::Chat, id + 1, now).is_none());
      assert!(answered(action, id, now));
   }

   #[test]
   fn an_answer_holds_for_the_copy_it_read() {
      let (action, id, now) = (0x00C0_FFF0, 0x5EED_0000_0012, Instant::now());
      let [before, after] = [snapshot("before"), snapshot("after")];
      assert!(before != after && before != 0 && after != 0);
      let mut cache = MenuCache::new();
      cache.insert_if_current(cache.epoch, key(action, id, before), true, now);
      assert_eq!(cache.fresh(&key(action, id, before), now), Some(&true));
      assert_eq!(cache.fresh(&key(action, id, after), now), None);
      assert_eq!(cache.fresh(&key(action, id, 0), now), None);
      cache.invalidate_target(id);
      assert_eq!(cache.fresh(&key(action, id, before), now), None);
   }

   #[test]
   fn a_search_menu_between_keeps_answers_for_the_chat_copy() {
      // Ids no other test answers for.
      let (action, a, b) = (0x00C0_FFF1, 0x5EED_0000_0013, 0x5EED_0000_0014);
      let now = Instant::now();
      let messages = Mutex::new(HeldMessages {
         chat:   Some(held(a, "a", now)),
         search: Some(held(b, "b", now)),
         last:   MessageMenu::Chat,
      });
      let copied = snapshot("a");
      let answered_for = |snapshot| {
         ASKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .fresh(&key(action, a, snapshot), now)
            .is_some()
      };
      {
         let mut held = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
         let epoch = held.epoch;
         held.insert_if_current(epoch, key(action, a, copied), true, now);
      }
      answer(action, a, now);
      // Search on b, then chat on a again: what a's copy answered still holds,
      // what read the caches while a's copy was live doesn't.
      assert!(reuse_fresh(&messages, MessageMenu::Search, b, now).is_some());
      assert!(answered_for(copied));
      assert!(!answered_for(0));
      assert!(reuse_fresh(&messages, MessageMenu::Chat, a, now).is_some());
      assert!(answered_for(copied));
   }

   #[test]
   fn copies_and_answers_expire() {
      let (action, id) = (0x00C0_FFEF, 0x5EED_0000_0008);
      let now = Instant::now();
      let messages = Mutex::new(HeldMessages {
         chat:   Some(held(id, "json", now)),
         search: None,
         last:   MessageMenu::Chat,
      });
      answer(action, id, now);
      let half = now + MENU_MESSAGE_FRESH / 2;
      assert!(reuse_fresh(&messages, MessageMenu::Chat, id, half).is_some());
      assert!(answered(action, id, now + ASKED_FRESH / 2));
      assert!(reuse_fresh(&messages, MessageMenu::Chat, id, now + MENU_MESSAGE_FRESH).is_none());
      assert!(!answered(action, id, now + ASKED_FRESH));
   }

   #[test]
   fn failed_search_capture_keeps_the_chat_copy() {
      let (a, now) = (0x5EED_0000_0009, Instant::now());
      let mut messages = HeldMessages {
         chat:   Some(held(a, "a", now)),
         search: None,
         last:   MessageMenu::Chat,
      };
      assert_eq!(messages.fail(MessageMenu::Search), Some(a));
      assert_eq!(messages.chat.as_ref().map(|held| &*held.json), Some("a"));
      assert!(messages.live(a).is_none());
      // Failing again on the same fallback keeps the answers.
      assert_eq!(messages.fail(MessageMenu::Search), None);
      assert_eq!(messages.fail(MessageMenu::Chat), None);
   }

   #[test]
   fn another_message_s_copy_retires_the_last_one_s_answers() {
      let (a, b, now) = (0x5EED_0000_000D, 0x5EED_0000_000E, Instant::now());
      let mut messages = HeldMessages {
         chat:   Some(held(a, "a", now)),
         search: None,
         last:   MessageMenu::Chat,
      };
      // A now reads from the caches, so its answers from its copy go.
      assert_eq!(messages.activate(MessageMenu::Search, b, "b"), [
         Some(b),
         Some(a)
      ]);
      messages.search = Some(held(b, "b", now));
      // The same copy again changes nothing.
      assert_eq!(messages.activate(MessageMenu::Search, b, "b"), [None, None]);
      // A copy of the same message for the other menu retires nothing else.
      assert_eq!(messages.activate(MessageMenu::Chat, b, "b2"), [
         Some(b),
         None
      ]);
   }

   #[test]
   fn failed_capture_does_not_revive_an_older_copy() {
      let (a, b, now) = (0x5EED_0000_000A, 0x5EED_0000_000B, Instant::now());
      let mut messages = HeldMessages {
         chat:   Some(held(a, "a", now)),
         search: Some(held(b, "b", now)),
         last:   MessageMenu::Search,
      };
      // A chat capture for another message, C, fails, so B's rows lose the
      // copy they read.
      assert_eq!(messages.fail(MessageMenu::Chat), Some(b));
      assert!(messages.chat.is_none());
      assert_eq!(messages.search.as_ref().map(|held| &*held.json), Some("b"));
      assert!(messages.live(a).is_none());
      assert!(messages.live(b).is_none());
   }

   #[test]
   fn an_open_menu_looks_its_stored_message_up_at_most_twice_a_second() {
      let held = Mutex::new(None);
      let start = Instant::now();
      let frame = |id, ms, found: Option<&str>| {
         let mut looked = false;
         let at = start + std::time::Duration::from_millis(ms);
         let copy = lookup_once(&held, id, at, || {
            looked = true;
            found.map(|json| MessageCopy::new(json.to_owned()))
         });
         (looked, copy.map(|copy| copy.to_string()))
      };
      // A miss stands for the frames right after it, even once the message
      // is stored.
      assert_eq!(frame(1, 0, None), (true, None));
      assert_eq!(frame(1, 400, Some("a")), (false, None));
      // Frames don't renew it: the next one past the window reads again.
      assert_eq!(frame(1, 600, Some("a")), (true, Some("a".to_owned())));
      assert_eq!(frame(1, 1000, Some("b")), (false, Some("a".to_owned())));
      // So an edit stored while the menu stays open reaches it.
      assert_eq!(frame(1, 1100, Some("b")), (true, Some("b".to_owned())));
      // Another message is read at once.
      assert_eq!(frame(2, 1200, Some("c")), (true, Some("c".to_owned())));
   }

   #[test]
   fn a_menu_vec_is_checked_against_its_items_alignment() {
      let vec = |addr: usize, len| {
         RawMenuVec {
            cap: 4,
            ptr: std::ptr::without_provenance_mut(addr),
            len,
         }
      };
      // SAFETY: each `RawMenuVec` is a live local; only its header is read.
      let sane = |raw: RawMenuVec, align| unsafe { menu_vec_sane(&raw const raw, 0x30, align) };
      assert!(sane(vec(0x1008, 2), 8));
      // 8-aligned items take any 8-aligned buffer, 16-aligned ones don't.
      assert!(!sane(vec(0x1008, 2), 16));
      assert!(sane(vec(0x1010, 2), 16));
      // Never below a word, whatever the decoded alignment says.
      assert!(!sane(vec(0x1004, 2), 4));
      assert!(!sane(vec(0x1010, 5), 16));
      assert!(!sane(vec(0, 0), 16));
   }

   #[test]
   fn a_slow_lookup_does_not_replace_a_newer_one() {
      let held = Mutex::new(None);
      let start = Instant::now();
      let ms = |ms| start + std::time::Duration::from_millis(ms);
      // A frame reads the edited message while an older lookup still runs.
      let old = lookup_once(&held, 1, ms(0), || {
         lookup_once(&held, 1, ms(600), || {
            Some(MessageCopy::new("new".to_owned()))
         });
         Some(MessageCopy::new("old".to_owned()))
      });
      assert_eq!(old.map(|copy| copy.to_string()).as_deref(), Some("old"));
      let next = lookup_once(&held, 1, ms(700), || unreachable!());
      assert_eq!(next.map(|copy| copy.to_string()).as_deref(), Some("new"));
   }

   #[test]
   fn a_menu_without_a_stored_message_takes_no_copy() {
      let target = Target::Message {
         id:      0x7000_0000_0000_0001,
         channel: 0x7000_0000_0000_0002,
      };
      // Nothing stored: rows show by the ids alone, and a press looks again.
      assert!(stored_copy(target, None).is_none());
      assert_eq!(
         stored_message_json(0x7000_0000_0000_0001, 0x7000_0000_0000_0002),
         r#"{"id":"8070450532247928833","channel_id":"8070450532247928834"}"#
      );
      assert_eq!(json_or_ids(Some("{}".to_owned()), 1, 2), "{}");
      // A live copy, or a target that isn't a message, needs none.
      let copy = MessageCopy::new(r#"{"id":"1"}"#.to_owned());
      assert_eq!(copy.snapshot, snapshot(&copy));
      assert!(stored_copy(target, Some(&copy)).is_none());
      assert!(stored_copy(Target::User(1), None).is_none());
   }

   #[test]
   fn a_menu_keeps_every_row_while_it_may_be_open() {
      let rows = MAX_PENDING_CLICKS + 100;
      let mut table = ClickTable::new();
      let fill = |table: &mut ClickTable<usize>, building, menu: usize| {
         table.begin(building);
         (0..rows)
            .map(|row| table.insert(menu * rows + row))
            .collect::<Vec<_>>()
      };
      let kept = |table: &ClickTable<usize>, tokens: &[u64]| {
         tokens
            .iter()
            .filter(|token| table.map.contains_key(token))
            .count()
      };
      let menu = fill(&mut table, Building::Menu, 0);
      assert_eq!(kept(&table, &menu), rows);
      // A submenu keeps its rows and the menu's, the next one in its place.
      let submenu = fill(&mut table, Building::Part, 1);
      assert_eq!([kept(&table, &menu), kept(&table, &submenu)], [rows; 2]);
      let next = fill(&mut table, Building::Part, 2);
      assert_eq!([kept(&table, &menu), kept(&table, &next)], [rows; 2]);
      assert_eq!(kept(&table, &submenu), 0);
      // Another menu replaces them all.
      let other = fill(&mut table, Building::Menu, 3);
      assert_eq!(kept(&table, &other), rows);
      assert_eq!([kept(&table, &menu), kept(&table, &next)], [0; 2]);
      // A redrawn menu keeps its tokens, and them all while a part opens.
      assert_eq!(fill(&mut table, Building::Menu, 3), other);
      table.begin(Building::Part);
      assert_eq!(table.insert(3 * rows), other[0]);
      for row in 4 * rows..5 * rows {
         table.insert(row);
      }
      assert_eq!(kept(&table, &other), rows);
      assert_eq!(table.order.len(), table.map.len());
      assert_eq!(table.order.len(), table.seen.len());
   }

   #[cfg(x86_desktop)]
   #[test]
   fn only_the_hovered_buttons_first_child_gets_the_right_click() {
      let mut child = ActionMeta {
         id:          77,
         label:       "Copy raw message".into(),
         icon:        None,
         color:       None,
         asset:       None,
         danger:      false,
         priority:    0,
         has_visible: false,
         parent:      Some(42),
         place:       None,
         owner:       Owner::Wasm {
            action: 9,
            child:  Some(0),
         },
         plugin:      String::new(),
         kind:        MenuTarget::MessageToolbar,
      };
      let target = toolbar_target(900);
      let actions = std::slice::from_ref(&child);
      let click = secondary_click(42, target, actions).unwrap();
      assert_eq!((click.action, click.target), (77, target));
      assert!(secondary_click(41, target, actions).is_none());
      assert!(secondary_click(42, target, &[]).is_none());
      child.kind = MenuTarget::EditBox;
      assert!(secondary_click(42, target, std::slice::from_ref(&child)).is_none());
      child.kind = MenuTarget::Message;
      assert!(secondary_click(42, target, &[child]).is_none());
   }

   #[test]
   fn the_rows_have_the_names_plugins_are_tested_with() {
      let names = ROWS.iter().map(|(name, _)| *name).collect::<Vec<_>>();
      assert_eq!(names, phoenix_runtime::capabilities::DESKTOP_MENU_ROWS);
   }

   #[test]
   fn every_row_is_looked_up_by_the_hash_of_its_key() {
      for label in ROWS.iter().flat_map(|(_, labels)| *labels) {
         assert_eq!(
            label.hash,
            crate::discord_text::xxh64(label.key.as_bytes()),
            "{}",
            label.key
         );
      }
   }

   #[test]
   fn a_row_rebuilt_every_frame_keeps_its_click_token() {
      let mut table = ClickTable::new();
      let row = PendingClick {
         action: 7,
         target: Target::Status(1),
         message: None,
      };
      let token = table.insert(row.clone());
      for n in 0..MAX_PENDING_CLICKS as u64 * 2 {
         assert_eq!(table.insert(row.clone()), token);
         table.insert(PendingClick {
            action: 8 + n % 9,
            target: Target::Status(1),
            message: None,
         });
      }
      assert!(table.map.get(&token) == Some(&row));
      assert!(table.order.len() <= MAX_PENDING_CLICKS);
   }

   #[test]
   fn every_menu_has_a_slot_of_its_own() {
      let menus = [
         MenuTarget::Message,
         MenuTarget::User,
         MenuTarget::Channel,
         MenuTarget::Guild,
         MenuTarget::MessageToolbar,
         MenuTarget::Folder,
         MenuTarget::Status,
         MenuTarget::EditBox,
         MenuTarget::Attach,
      ];
      let mut slots = menus.map(slot);
      slots.sort_unstable();
      assert_eq!(slots, std::array::from_fn::<_, KINDS, _>(|at| at));
   }

   #[test]
   fn a_message_changed_after_its_menu_is_read_from_its_row() {
      let id = 1 << 41;
      let copy = MessageCopy::new("at the menu".to_owned());
      MENU_MESSAGE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .chat = Some(held(id, "at the menu", Instant::now()));
      crate::rows::note(id + 1, 1, Some("another".into()));
      assert_eq!(chat_menu_message(id, false).as_deref(), Some("at the menu"));
      let target = Target::Message { id, channel: 5 };
      assert!(shown(7, target, Some(&copy), || Some(true)));
      crate::rows::note(id, 1, Some("since".into()));
      assert!(chat_menu_message(id, false).is_none());
      assert_eq!(stored_message(id, 5).as_deref(), Some("since"));
      assert!(!shown(7, target, Some(&copy), || Some(false)));
   }

   #[test]
   fn a_submenu_of_discords_takes_our_token_only_where_it_fits() {
      use std::sync::atomic::{
         AtomicUsize,
         Ordering,
      };

      static DROPPED: AtomicUsize = AtomicUsize::new(0);
      unsafe extern "C" fn dropped(_: *mut usize) {
         DROPPED.fetch_add(1, Ordering::Relaxed);
      }
      let ours = RcFnVtbl::sized(ptr::dangling(), 8, 8);
      let vtbl = |size: usize| {
         RcFnVtbl {
            drop_in_place: dropped as *const c_void,
            ..RcFnVtbl::sized(ptr::null(), size, 8)
         }
      };
      let (wide, empty) = (vtbl(16), vtbl(0));
      let mut rc = [1_usize, 1, 7, 8];
      // SAFETY: `rc` is laid out as an `Rc` of a 16-byte closure.
      let made = unsafe { reuse_rc(rc.as_mut_ptr(), &raw const wide, &ours, 42) }.unwrap();
      assert_eq!((made.size, made.align, made.call), (16, 8, ours.call));
      assert!(made.drop_in_place.is_null());
      assert_eq!((rc, DROPPED.load(Ordering::Relaxed)), ([1, 1, 42, 8], 1));
      // Shared, or without room for the token, it stays as it is.
      let mut shared = [2_usize, 1, 7, 8];
      // SAFETY: as above.
      unsafe {
         assert!(reuse_rc(shared.as_mut_ptr(), &raw const wide, &ours, 42).is_none());
         assert!(reuse_rc(rc.as_mut_ptr(), &raw const empty, &ours, 43).is_none());
      }
      assert_eq!((shared[2], rc[2], DROPPED.load(Ordering::Relaxed)), (7, 42, 1));
   }

   #[test]
   fn rebuilding_a_large_menu_keeps_its_parent_and_switching_servers_expires_it() {
      let mut ids = ItemIds::default();
      let target = Target::Guild(42);
      ids.begin(target, &[]);
      let parent = ids.token(1);
      for action in 2..=u64::try_from(MAX_PENDING_CLICKS).unwrap() + 1 {
         ids.token(action);
      }
      assert_eq!(parent, ids.token(1));
      assert!(ids.click(parent) == Some(PendingClick {
         action: 1,
         target,
         message: None,
      }));
      ids.begin(Target::Guild(43), &[]);
      assert!(ids.click(parent).is_none());
      let server = ids.token(1);
      ids.begin(Target::Folder(43), &[]);
      assert!(ids.click(server).is_none());
      let row = ids.token(1);
      assert_eq!(
         ids.click(row).map(|click| click.target),
         Some(Target::Folder(43))
      );
   }
}
