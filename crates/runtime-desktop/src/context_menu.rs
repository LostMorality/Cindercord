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

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   ffi::c_void,
   ptr,
   sync::{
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
   IconSpec,
   MenuTarget,
   WasmAction,
   WasmTab,
};
use phoenix_sigs::{
   layout,
   locate::menu::{
      ItemMenu,
      MenuLayout,
      MessageExtras,
      MuteLabels,
      ServerHeader,
      SubmenuLayout,
      UserLocation,
      icon_names,
      item_separator,
      message_extras,
      mute_labels,
      server_header,
      user_location,
   },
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
};

/// `Vec<MenuItem>` in Discord's Rust ABI (`[cap, ptr, len]`).
#[repr(C)]
pub struct RawMenuVec {
   cap: usize,
   ptr: *mut c_void,
   len: usize,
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

/// `fn(handler, id, ..)`, with room for every argument it reads.
type HeaderClickFn = unsafe extern "C" fn(
   handler: *const c_void,
   id: *const u8,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
);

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
   /// `MenuItem::Separator`'s tag, `None` when arm64's push doesn't decode.
   separator_tag:     Option<u64>,
   layout:            MenuLayout,
   /// Where `with_id` keeps a short id inline, its length byte first.
   id_offset:         Option<usize>,
   /// Without it, plugin submenus show their items inline.
   submenu:           Option<SubmenuLayout>,
}

// SAFETY: function pointers and plain struct offsets into `Discord.exe`.
unsafe impl Send for MenuSymbols {}
unsafe impl Sync for MenuSymbols {}

static MENU_SYMS: OnceLock<MenuSymbols> = OnceLock::new();

/// Each detour's own original, stored right after the hook that made it: a
/// detour without one has nowhere to send the call.
static ROWS_ORIG: [OnceLock<MenuRowsFn>; 4] = [const { OnceLock::new() }; 4];
static TARGET_ORIG: [OnceLock<BuildTargetFn>; 4] = [const { OnceLock::new() }; 4];
static TARGET_ROWS_SLOT: [OnceLock<usize>; 4] = [const { OnceLock::new() }; 4];
/// Which argument after the return slot each builder takes its id in.
static TARGET_ID_ARG: [OnceLock<usize>; 4] = [const { OnceLock::new() }; 4];
/// The item type each rows step walks, when it isn't the message menu's.
static ROWS_ITEMS: [OnceLock<ItemMenu>; 4] = [const { OnceLock::new() }; 4];
static SELECT_ORIG: OnceLock<(ItemSelectFn, u64)> = OnceLock::new();
/// The tag of a separator between [`ItemMenu`] items.
static ITEM_SEPARATOR: OnceLock<u64> = OnceLock::new();
/// The menu under a server's name: its builder, its items and where one keeps
/// its icon.
static HEADER_MENU: OnceLock<(BuildTargetFn, ItemMenu, usize)> = OnceLock::new();
static HEADER_CLICK: OnceLock<HeaderClickFn> = OnceLock::new();
static MUTE_LABELS: OnceLock<MuteLabels> = OnceLock::new();
/// The id prefix of the rows [`push_item`] adds, short enough that
/// `smol_str` keeps the whole id inline.
const ITEM_ID: &str = "sb-";

thread_local! {
   /// `(rows_slot, target)` of the menu currently being built. Only the
   /// matching rows step consumes it so another menu's step cannot steal it.
   static BUILDING: std::cell::Cell<Option<(usize, Target)>> = const { std::cell::Cell::new(None) };
   /// The `menus` surface targets of the menu [`BUILDING`] holds, when a
   /// plugin listens on menus.
   static OPENED: std::cell::RefCell<Option<crate::menus::Opened>> = const { std::cell::RefCell::new(None) };
}

/// Where the message menu's input holds a link, media and an attachment.
static EXTRAS: OnceLock<MessageExtras> = OnceLock::new();
/// Where the user menu's options hold the list it opened from.
static USER_LOCATION: OnceLock<UserLocation> = OnceLock::new();
/// The search result menu's original builder and `Message::id`'s offset.
static SEARCH_MENU: OnceLock<(BuildMenuFn, usize)> = OnceLock::new();

/// Whether this build hooked the menu for `target`.
pub fn supports(target: MenuTarget) -> bool {
   match target {
      MenuTarget::Message => MENU_SYMS.get().is_some(),
      MenuTarget::User => TARGET_ORIG[0].get().is_some(),
      MenuTarget::Channel => TARGET_ORIG[1].get().is_some() || TARGET_ORIG[3].get().is_some(),
      MenuTarget::Guild => TARGET_ORIG[2].get().is_some(),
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
}

impl Target {
   const fn kind(self) -> MenuTarget {
      match self {
         Self::Message { .. } => MenuTarget::Message,
         Self::User(_) => MenuTarget::User,
         Self::Channel(_) => MenuTarget::Channel,
         Self::Guild(_) => MenuTarget::Guild,
      }
   }

   const fn id(self) -> u64 {
      match self {
         Self::Message { id, .. } | Self::User(id) | Self::Channel(id) | Self::Guild(id) => id,
      }
   }
}

/// One slot per [`MenuTarget`].
const KINDS: usize = 4;

const fn slot(kind: MenuTarget) -> usize {
   match kind {
      MenuTarget::Message => 0,
      MenuTarget::User => 1,
      MenuTarget::Channel => 2,
      MenuTarget::Guild => 3,
   }
}

/// Snapshot of one registered `phoenix.ui.addMessageAction` item, read on the
/// GPUI thread when a message context menu opens.
#[derive(Clone, Debug)]
pub struct ActionMeta {
   pub id:          u64,
   pub label:       String,
   pub icon:        Option<String>,
   pub danger:      bool,
   pub priority:    i32,
   pub has_visible: bool,
   /// The action whose submenu this one sits in.
   pub parent:      Option<u64>,
   pub owner:       Owner,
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

static ACTIVE_COUNT: [AtomicUsize; KINDS] = [
   AtomicUsize::new(0),
   AtomicUsize::new(0),
   AtomicUsize::new(0),
   AtomicUsize::new(0),
];

/// How many rows a menu of this kind would draw.
fn active(kind: MenuTarget) -> usize {
   ACTIVE_COUNT[slot(kind)].load(Ordering::Acquire)
}
static ACTIONS: LazyLock<RwLock<Vec<ActionMeta>>> = LazyLock::new(|| RwLock::new(Vec::new()));
static JS_ACTIONS: RwLock<Vec<ActionMeta>> = RwLock::new(Vec::new());
static WASM_ACTIONS: RwLock<Vec<ActionMeta>> = RwLock::new(Vec::new());

/// Maps an opaque click token stored inside `RcInner::action_id` to the
/// `(action_id, message_id, channel_id)` to invoke when the user clicks it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PendingClick {
   action: u64,
   target: Target,
}

const MAX_PENDING_CLICKS: usize = 512;

struct ClickTable<T = PendingClick> {
   order: VecDeque<u64>,
   map:   HashMap<u64, T>,
}

impl<T: PartialEq> ClickTable<T> {
   /// Keeps `value` under a fresh token, forgetting the oldest past
   /// [`MAX_PENDING_CLICKS`]. A value already held keeps its token and
   /// becomes the newest, since an open menu registers its rows again every
   /// frame while a submenu built once on opening must stay clickable.
   fn insert(&mut self, value: T) -> u64 {
      if let Some(at) = self
         .order
         .iter()
         .rposition(|token| self.map.get(token) == Some(&value))
         && let Some(token) = self.order.remove(at)
      {
         self.order.push_back(token);
         return token;
      }
      let token = NEXT_CLICK_TOKEN.fetch_add(1, Ordering::Relaxed);
      while self.order.len() >= MAX_PENDING_CLICKS {
         if let Some(old) = self.order.pop_front() {
            self.map.remove(&old);
         }
      }
      self.order.push_back(token);
      self.map.insert(token, value);
      token
   }
}

static NEXT_CLICK_TOKEN: AtomicU64 = AtomicU64::new(1);
static CLICKS: LazyLock<Mutex<ClickTable>> = LazyLock::new(|| {
   Mutex::new(ClickTable {
      order: VecDeque::new(),
      map:   HashMap::new(),
   })
});
static WORKER_TX: OnceLock<mpsc::Sender<PendingClick>> = OnceLock::new();

/// A plugin submenu's children, found again when its builder runs.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PendingSubmenu {
   parent: u64,
   target: Target,
}

static SUBMENUS: LazyLock<Mutex<ClickTable<PendingSubmenu>>> = LazyLock::new(|| {
   Mutex::new(ClickTable {
      order: VecDeque::new(),
      map:   HashMap::new(),
   })
});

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
         icon: match &choice.icon {
            Some(IconSpec::Mana(name)) => Some(name.clone()),
            Some(IconSpec::Svg(_) | IconSpec::Url(_)) | None => None,
         },
         danger: choice.danger,
         priority: action.priority,
         has_visible: action.conditional && parent.is_none(),
         parent,
         owner: Owner::Wasm {
            action: action.id,
            child,
         },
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

/// Wasm profile tab `tab` as a row that opens it for the message's author.
pub fn tab_added(tab: &WasmTab) {
   static NEXT: AtomicU64 = AtomicU64::new(1 << 56);
   let row = ActionMeta {
      id:          NEXT.fetch_add(1, Ordering::Relaxed),
      label:       tab.title.clone(),
      icon:        None,
      danger:      false,
      priority:    tab.priority,
      has_visible: false,
      parent:      None,
      owner:       Owner::Tab(tab.id),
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
   for item in &items {
      counts[slot(item.kind)] += 1;
   }
   let len = items.len();
   if let Ok(mut guard) = ACTIONS.write() {
      *guard = items;
   }
   for (count, held) in counts.into_iter().zip(&ACTIVE_COUNT) {
      held.store(count, Ordering::Release);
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

fn ensure_worker() -> &'static mpsc::Sender<PendingClick> {
   WORKER_TX.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<PendingClick>();
      let _ = std::thread::Builder::new()
         .name("sunbird-msg-act".to_owned())
         .spawn(move || {
            while let Ok(click) = rx.recv() {
               let owner = ACTIONS.read().ok().and_then(|actions| {
                  Some(actions.iter().find(|meta| meta.id == click.action)?.owner)
               });
               let message = match click.target {
                  Target::Message { id, channel } => Some((id, channel)),
                  Target::User(_) | Target::Channel(_) | Target::Guild(_) => None,
               };
               match (owner, message) {
                  (Some(Owner::Wasm { action, child }), Some((id, channel))) => {
                     phoenix_runtime::wasm_action_press(
                        action,
                        child,
                        &message_json(id, channel),
                     );
                  },
                  (Some(Owner::Wasm { action, child }), None) => {
                     phoenix_runtime::wasm_menu_press(
                        action,
                        child,
                        click.target.kind(),
                        click.target.id(),
                     );
                  },
                  (Some(Owner::Tab(tab)), Some((id, channel))) => {
                     match author_of(&message_json(id, channel)) {
                        Some(user) => phoenix_runtime::wasm_tab_opened(tab, user),
                        None => phoenix_ui_desktop::toast("This message has no author to show"),
                     }
                  },
                  (Some(Owner::Js), Some((id, channel))) => {
                     if let Some(engine) = phoenix_runtime::engine() {
                        crate::js::ui::invoke_message_action(&engine, click.action, id, channel);
                     }
                  },
                  (Some(Owner::Js), None) => {
                     if let Some(engine) = phoenix_runtime::engine() {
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
               let on = click.target.id();
               LABELS
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .invalidate_target(on);
               ASKED
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .invalidate_target(on);
            }
         });
      tx
   })
}

fn register_click(click: PendingClick) -> u64 {
   CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(click)
}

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
   let token = unsafe { ptr::read_unaligned(data) };
   if crate::menus::press(token) {
      return;
   }
   let click = CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .map
      .get(&token)
      .copied();
   if let Some(click) = click {
      let _ = ensure_worker().send(click);
   }
}

/// Message `message_id` as the menu or Phoenix's cache has it, or only its
/// ids when neither does.
fn message_json(message_id: u64, channel_id: u64) -> String {
   menu_message(message_id)
      .or_else(|| crate::rows::json(message_id).map(|json| json.to_string()))
      .unwrap_or_else(|| {
         #[derive(serde::Serialize)]
         struct Ids {
            id:         String,
            channel_id: String,
         }
         serde_json::to_string(&Ids {
            id:         message_id.to_string(),
            channel_id: channel_id.to_string(),
         })
         .unwrap_or_default()
      })
}

/// Mana's icon names in id order, from [`icon_names`].
static ICON_NAMES: OnceLock<Vec<String>> = OnceLock::new();

/// `icon`'s name in the running build's Mana set, as [`map_icon`] reads it.
pub fn mana_name(icon: &str) -> Option<&'static str> {
   let id = map_icon(Some(icon))?;
   ICON_NAMES.get()?.get(usize::from(id)).map(String::as_str)
}

/// A plugin's icon as a Mana icon id: `res://ic_mana_angle_brackets` is
/// `AngleBrackets`. Without an icon, the puzzle piece mobile shows too.
pub fn map_icon(icon: Option<&str>) -> Option<u16> {
   let Some(names) = ICON_NAMES.get() else {
      return legacy_icon(icon?);
   };
   let id = |name: &str| {
      names
         .binary_search_by(|probe| probe.as_str().cmp(name))
         .ok()
         .and_then(|at| u16::try_from(at).ok())
   };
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
         separator_tag:     Some(layout::MENU_ITEM_SEPARATOR_TAG),
         layout:            menu.layout,
         id_offset:         None,
         submenu:           submenu(ix),
      }
   };
   let syms = MenuSymbols {
      id_offset: inline_id_offset(&syms),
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
   install_search_menu(image, ix);
   crate::menus::set_hooked(crate::menus::Hooked {
      message:       true,
      extras:        EXTRAS.get().is_some(),
      user:          TARGET_ORIG[0].get().is_some(),
      user_location: USER_LOCATION.get().is_some(),
      channel:       TARGET_ORIG[1].get().is_some(),
      guild:         TARGET_ORIG[2].get().is_some(),
      guild_header:  HEADER_MENU.get().is_some(),
      search_result: SEARCH_MENU.get().is_some(),
   });
}

/// Hooks the menu message search results open, for the `search-result`
/// target. Its rows are the message menu's `MenuItem`s, so the message menu's
/// constructors make the added ones.
fn install_search_menu(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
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
      let _ = SEARCH_MENU.set((orig, menu.message_id_offset));
      log::info!(
         "desktop context menu: hooked the search result menu @ {:#x} (id +{:#x})",
         menu.build,
         menu.message_id_offset,
      );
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
   let Some(&(orig, id_at)) = SEARCH_MENU.get() else {
      return sret;
   };
   // The message is read before the builder runs, which may drop it.
   let opened = (crate::menus::wanted_on("search-result") && !message.is_null())
      .then(|| {
         MENU_SYMS.get().and_then(|syms| {
            // SAFETY: `message` is the live `Message` the result is for; both
            // offsets were decoded from builders that read them off it.
            unsafe { search_opened(message.cast(), id_at, syms.channel_id_offset) }
         })
      })
      .flatten();
   // SAFETY: forwards all arguments verbatim to the original menu builder.
   let out = unsafe { orig(sret, message, a2, a3, s0, s1, s2, s3) };
   if let (Some(opened), Some(syms)) = (&opened, MENU_SYMS.get())
      && holds_menu(sret, syms.layout.size)
   {
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         let menu = MenuRows::Native(syms);
         let left = surface_rows(menu, sret, Some(opened));
         append_surface_rows(menu, sret, &left);
      }));
   }
   out
}

/// The `search-result` target of the search result menu opened on `message`.
///
/// # Safety
///
/// `message` is a live `Message` with its id at `id_at` and its channel id at
/// `channel_at`.
unsafe fn search_opened(
   message: *const u8,
   id_at: usize,
   channel_at: usize,
) -> Option<crate::menus::Opened> {
   // SAFETY: the caller's guarantee.
   let (id, channel) = unsafe {
      (
         message.add(id_at).cast::<u64>().read_unaligned(),
         message.add(channel_at).cast::<u64>().read_unaligned(),
      )
   };
   if id == 0 {
      return None;
   }
   // SAFETY: the caller's guarantee.
   unsafe { remember_message(message, id) };
   let message = serde_json::from_str::<serde_json::Value>(&message_json(id, channel))
      .unwrap_or(serde_json::Value::Null);
   let mut context = serde_json::Map::new();
   context.insert("message_id".to_owned(), id.to_string().into());
   context.insert("channel_id".to_owned(), channel.to_string().into());
   if let Some(author) = message.pointer("/author/id").filter(|id| id.is_string()) {
      context.insert("author_id".to_owned(), author.clone());
   }
   context.insert("message".to_owned(), message);
   Some(crate::menus::Opened {
      targets: vec!["search-result"],
      key:     id,
      context: serde_json::Value::Object(context).to_string(),
   })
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
   let (message_id, channel_id) = if wanted && !input.is_null() {
      // SAFETY: `input` is a live `MessageContextMenuInput`; offsets were
      // decoded from `MessageContextMenu` and its permission check callee.
      unsafe {
         let bytes = input.cast::<u8>();
         let mid = bytes.add(syms.msg_id_offset).cast::<u64>().read_unaligned();
         let msg_ptr = bytes
            .add(syms.msg_ptr_offset)
            .cast::<*const u8>()
            .read_unaligned();
         let cid = if msg_ptr.is_null() {
            0
         } else {
            remember_message(msg_ptr, mid);
            msg_ptr
               .add(syms.channel_id_offset)
               .cast::<u64>()
               .read_unaligned()
         };
         (mid, cid)
      }
   } else {
      (0, 0)
   };
   let opened = (surface && message_id != 0 && !input.is_null()).then(|| {
      // SAFETY: `input` is still live here, as above.
      unsafe { message_opened(input.cast(), message_id, channel_id) }
   });

   let Some(orig_build) = syms.orig_build else {
      return sret;
   };
   // SAFETY: forwards all arguments verbatim to the original menu builder.
   let out = unsafe { orig_build(sret, input, a2, a3, s0, s1, s2, s3) };

   if !sret.is_null()
      && let Some(press) = double_click::take_press(message_id)
      && std::panic::catch_unwind(|| press_item(syms, sret, &press.item, press.window, press.app))
         .unwrap_or(false)
   {
      double_click::pressed(message_id);
      return out;
   }
   if !sret.is_null() && double_click::hidden(message_id) {
      // SAFETY: `sret` is the builder's `Vec<MenuItem>`; see `press_item`.
      unsafe { (*sret).len = 0 };
      return out;
   }

   if message_id == 0 || !holds_menu(sret, syms.layout.size) {
      return out;
   }

   let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      let left = surface_rows(MenuRows::Native(syms), sret, opened.as_ref());
      if active(MenuTarget::Message) > 0 {
         append_plugin_actions(syms, sret, Target::Message {
            id:      message_id,
            channel: channel_id,
         });
      }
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
unsafe fn message_opened(input: *const u8, message_id: u64, channel_id: u64) -> crate::menus::Opened {
   let mut targets = vec!["message"];
   let mut context = serde_json::Map::new();
   context.insert("message_id".to_owned(), message_id.to_string().into());
   context.insert("channel_id".to_owned(), channel_id.to_string().into());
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
   let message = serde_json::from_str::<serde_json::Value>(&message_json(message_id, channel_id))
      .unwrap_or(serde_json::Value::Null);
   context.insert("message".to_owned(), message);
   crate::menus::Opened {
      targets,
      key: message_id,
      context: serde_json::Value::Object(context).to_string(),
   }
}

/// The `menus` targets of the user, channel or server menu `KIND` builds on
/// `id`; `options` is the user menu's options.
fn target_opened(kind: usize, id: u64, options: u64) -> crate::menus::Opened {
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
      1 => {
         targets.push("channel");
         context.insert("channel_id".to_owned(), id.to_string().into());
         let typed = ["thread", "dm", "gdm", "category"]
            .iter()
            .any(|target| crate::menus::wanted_on(target));
         if typed && let Some(channel_type) = crate::menus::channel_type(id) {
            targets.extend(crate::menus::channel_target(channel_type));
            context.insert("type".to_owned(), channel_type.into());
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

/// Hooks the menus on a person, a channel and a server, which need the
/// message menu's item constructors, so this runs after them.
#[expect(clippy::too_many_lines, reason = "one pass over every target menu and its hooks")]
fn install_target_menus(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let menus = match crate::located::TARGET_MENUS.get(ix) {
      Ok(menus) => menus,
      Err(err) => {
         log::warn!("desktop context menu: {err}, no rows on people or channels");
         return;
      },
   };
   // Read before the user menu's builder is hooked: the locator decodes its
   // code, which the hook overwrites.
   let user_location = match &menus.user {
      Ok(user) => crate::located::get("menu::user_location", || user_location(ix, user.build)),
      Err(err) => Err(err.clone()),
   };
   // As above: both read the server menu's code.
   if let Ok(guild) = &menus.guild
      && let Some(items) = guild.items
   {
      match crate::located::get("menu::item_separator", || {
         item_separator(ix, guild.build, &items)
      }) {
         Ok(tag) => {
            let _ = ITEM_SEPARATOR.set(tag);
         },
         Err(err) => log::warn!("desktop context menu: {err}, plugin rows get no separator"),
      }
      match crate::located::get("menu::server_header", || server_header(ix, &items)) {
         Ok(header) => install_header_menu(image, &header, &items),
         Err(err) => log::warn!("desktop context menu: {err}, no rows under a server's name"),
      }
   }
   let menus = [
      ("person", &menus.user),
      ("channel", &menus.channel),
      ("server", &menus.guild),
      ("group dm", &menus.group_dm),
   ]
   .map(|(what, menu)| {
      menu
         .as_ref()
         .inspect_err(|err| log::warn!("desktop context menu: no rows on the {what} menu: {err}"))
         .ok()
         .map(|menu| (what, *menu))
   });
   // The rows steps come first: without one a builder's detour has nothing to
   // append to. Windows shares one or two steps across the three menus while
   // Linux can compile one per menu, and ShadowHook refuses a second hook on
   // one address, so each distinct step is hooked once.
   let mut unique = menus.iter().flatten().map(|(_, menu)| menu.rows).collect::<Vec<_>>();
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
         .find(|(_, menu)| menu.rows == step)
         .and_then(|(_, menu)| menu.items)
   };
   for (slot, &step) in unique.iter().enumerate() {
      if let Some(items) = items_of(step) {
         let (Ok(new), Ok(text)) = (crate::sret_wrap(items.new), crate::sret_wrap(items.text))
         else {
            continue;
         };
         if !hook_select(image, &items) {
            continue;
         }
         let _ = ROWS_ITEMS[slot].set(ItemMenu { new, text, ..items });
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
   let builder_detours = [
      target_detour::<0> as *const () as usize,
      target_detour::<1> as *const () as usize,
      target_detour::<2> as *const () as usize,
      target_detour::<3> as *const () as usize,
   ];
   for (kind_idx, menu) in menus.into_iter().enumerate() {
      let Some((what, menu)) = menu else {
         continue;
      };
      let Some(&(_, rows_slot)) = hooked_rows.iter().find(|&&(addr, _)| addr == menu.rows) else {
         continue;
      };
      // SAFETY: as above; each builder takes its target's id by value in the
      // first argument after the return slot, which `menu::target_menus`
      // checked, and the detour forwards all eight.
      if let Some(build_fn) = unsafe {
         crate::hook_sret::<BuildTargetFn>(
            image,
            menu.build,
            builder_detours[kind_idx],
            &format!("desktop context menu: {what} menu hook failed"),
         )
      } {
         let _ = TARGET_ROWS_SLOT[kind_idx].set(rows_slot);
         let _ = TARGET_ID_ARG[kind_idx].set(menu.id_arg);
         let _ = TARGET_ORIG[kind_idx].set(build_fn);
         log::info!("desktop context menu: hooked the {what} menu @ {:#x}", menu.build);
      }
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

/// Hooks the menu under a server's name, whose rows are the server menu's
/// `items` and whose clicks go through a handler of its own.
fn install_header_menu(image: &Image<'static>, header: &ServerHeader, items: &ItemMenu) {
   let (Ok(new), Ok(text)) = (crate::sret_wrap(items.new), crate::sret_wrap(items.text)) else {
      return;
   };
   // SAFETY: runs from `prepare` before Discord threads execute; the detour
   // forwards every argument the handler reads.
   let Some(click) = (unsafe {
      crate::hook::<HeaderClickFn>(
         image,
         header.click,
         header_click_detour as *const () as usize,
         "desktop context menu: server name menu click hook failed",
      )
   }) else {
      return;
   };
   let _ = HEADER_CLICK.set(click);
   // SAFETY: as above; the builder fills a `Vec` of `items` and takes the
   // server's id second after the return slot, which `menu::server_header`
   // checked, and the detour forwards all eight arguments.
   if let Some(build) = unsafe {
      crate::hook_sret::<BuildTargetFn>(
         image,
         header.build,
         header_detour as *const () as usize,
         "desktop context menu: server name menu hook failed",
      )
   } {
      let _ = HEADER_MENU.set((
         build,
         ItemMenu {
            new,
            text,
            ..*items
         },
         header.icon,
      ));
      log::info!(
         "desktop context menu: hooked the server name menu @ {:#x}",
         header.build
      );
   }
}

/// Adds the `guild-header` rows to the items Discord just made.
unsafe extern "C" fn header_detour(
   sret: *mut c_void,
   a1: u64,
   guild: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   let Some((build, items, icon)) = HEADER_MENU.get() else {
      return sret;
   };
   // SAFETY: forwards all arguments verbatim to the original builder.
   let out = unsafe { build(sret, a1, guild, a3, s0, s1, s2, s3) };
   let vec = sret.cast::<RawMenuVec>();
   if crate::menus::wanted_on("guild-header") && holds_menu(vec, items.size) {
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         let opened = crate::menus::Opened {
            targets: vec!["guild-header"],
            key:     guild as u64,
            context: serde_json::json!({ "guild_id": guild.to_string() }).to_string(),
         };
         let menu = MenuRows::Items(items, Some(*icon));
         let left = place_surface_rows(menu, vec, crate::menus::rows(&opened));
         append_surface_rows(menu, vec, &left);
      }));
   }
   out
}

/// Sends a click on a row [`push_item`] added to its plugin, and every other
/// to Discord.
unsafe extern "C" fn header_click_detour(
   handler: *const c_void,
   id: *const u8,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) {
   // SAFETY: `id` points to the clicked row's id.
   if let Some(token) = unsafe { item_token(id) }
      && crate::menus::press(token)
   {
      return;
   }
   if let Some(&click) = HEADER_CLICK.get() {
      // SAFETY: forwards all arguments verbatim to Discord's handler.
      unsafe { click(handler, id, a2, a3, s0, s1, s2, s3) };
   }
}

/// Hooks the handler [`ItemMenu`] rows get their clicks from, once.
fn hook_select(image: &Image<'static>, items: &ItemMenu) -> bool {
   if SELECT_ORIG.get().is_some() {
      return true;
   }
   // SAFETY: runs from `prepare` before Discord threads execute; the detour
   // forwards every argument the handler reads.
   let Some(select) = (unsafe {
      crate::hook_sret::<ItemSelectFn>(
         image,
         items.select,
         select_detour as *const () as usize,
         "desktop context menu: server menu click hook failed",
      )
   }) else {
      return false;
   };
   SELECT_ORIG.set((select, items.action_tag)).is_ok()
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
   let (Some(&build), Some(&rows_slot)) = (TARGET_ORIG[KIND].get(), TARGET_ROWS_SLOT[KIND].get())
   else {
      return sret;
   };
   let id = match TARGET_ID_ARG[KIND].get() {
      Some(1) => a2 as u64,
      Some(2) => a3 as u64,
      _ => a1,
   };
   let target = match KIND {
      0 => Target::User(id),
      1 | 3 => Target::Channel(id),
      _ => Target::Guild(id),
   };
   let opened = crate::menus::wanted()
      .then(|| std::panic::catch_unwind(|| target_opened(KIND, id, s0)).ok())
      .flatten();
   let building = active(target.kind()) > 0 || opened.is_some();
   let held = BUILDING.replace(building.then_some((rows_slot, target)));
   let held_opened = OPENED.replace(opened);
   // SAFETY: forwards all arguments verbatim to the original builder.
   let out = unsafe { build(sret, a1, a2, a3, s0, s1, s2, s3) };
   BUILDING.set(held);
   OPENED.set(held_opened);
   out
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
      && let Some((expected, target)) = BUILDING.get()
      && expected == SLOT
   {
      BUILDING.set(None);
      let opened = OPENED.take();
      {
         let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // The two item types differ in size, so a menu only ever gets rows
            // of its own.
            if let Some(layout) = ROWS_ITEMS[SLOT].get() {
               if !holds_menu(items, layout.size) {
                  return;
               }
               let menu = MenuRows::Items(layout, None);
               let left = surface_rows(menu, items, opened.as_ref());
               append_item_rows(layout, items, target);
               append_surface_rows(menu, items, &left);
            } else if let Some(menu) = MENU_SYMS.get()
               && holds_menu(items, menu.layout.size)
            {
               let left = surface_rows(MenuRows::Native(menu), items, opened.as_ref());
               if active(target.kind()) > 0 {
                  append_plugin_actions(menu, items, target);
               }
               append_surface_rows(MenuRows::Native(menu), items, &left);
            }
         }));
      }
   }
   // SAFETY: forwards all arguments verbatim to the original rows step.
   unsafe { rows(sret, items, a2, a3, s0, s1, s2, s3) }
}

/// The JSON of the message the last menu opened on, read from Discord's memory
/// while the menu's input still holds it.
static MENU_MESSAGE: Mutex<Option<(u64, std::time::Instant, String)>> = Mutex::new(None);
/// GPUI rebuilds an open menu every frame, so its message is serialized again
/// only past this age, which still catches an edit before the next menu.
const MENU_MESSAGE_FRESH: std::time::Duration = std::time::Duration::from_millis(500);

/// Serializes the message at `message` for the menu built for it.
///
/// # Safety
///
/// `message` points to the live `Message` the menu is built for.
unsafe fn remember_message(message: *const u8, id: u64) {
   if MENU_MESSAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|(held, at, _)| *held == id && at.elapsed() < MENU_MESSAGE_FRESH)
   {
      return;
   }
   // SAFETY: the caller's `message` is live for this call.
   if let Some(json) = unsafe { crate::message::json(message, id) } {
      *MENU_MESSAGE.lock().unwrap_or_else(PoisonError::into_inner) =
         Some((id, std::time::Instant::now(), json));
   }
}

/// The JSON of message `id`, when the last menu was opened on it.
pub fn menu_message(id: u64) -> Option<String> {
   MENU_MESSAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|(held, ..)| *held == id)
      .map(|(.., json)| json.clone())
}

/// GPUI rebuilds an open menu every frame, so cached visibility and submenu
/// labels are reused across frames for this window without re-querying the
/// guest on every frame.
const ASKED_FRESH: std::time::Duration = std::time::Duration::from_millis(500);

/// Hard cap on cached `(action_id, target_id)` entries.
const ASKED_MAX: usize = 256;

/// Short-lived cache keyed by `(action_id, target_id)` with an invalidation
/// epoch so an unlocked guest call that raced with a click or action change
/// cannot write stale state back.
struct MenuCache<V> {
   epoch: u64,
   map:   HashMap<(u64, u64), (V, std::time::Instant)>,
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
      self.map.retain(|key, _| key.1 != target_id);
   }

   fn fresh(&self, key: &(u64, u64), now: std::time::Instant) -> Option<&V> {
      self
         .map
         .get(key)
         .filter(|(_, at)| now.duration_since(*at) < ASKED_FRESH)
         .map(|(val, _)| val)
   }

   fn insert_if_current(
      &mut self,
      epoch: u64,
      key: (u64, u64),
      value: V,
      now: std::time::Instant,
   ) {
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
fn shown(action: u64, target: Target, ask: impl FnOnce() -> Option<bool>) -> bool {
   let key = (action, target.id());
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

/// Whether `action`, a row or a submenu row, shows on `target`'s menu.
fn is_action_visible(action: &ActionMeta, target: Target) -> bool {
   if !action.has_visible {
      return true;
   }
   let kind = target.kind();
   match (action.owner, target) {
      (Owner::Wasm { action: id, .. }, Target::Message { id: message, channel }) => {
         shown(action.id, target, || {
            phoenix_runtime::wasm_action_asked(id, &message_json(message, channel))
         })
      },
      (Owner::Wasm { action: id, .. }, _) => {
         shown(action.id, target, || {
            phoenix_runtime::wasm_menu_asked(id, kind, target.id())
         })
      },
      (Owner::Tab(_), _) => true,
      (Owner::Js, Target::Message { id, channel }) => shown(action.id, target, || {
         phoenix_runtime::try_engine().map(|engine| {
            crate::js::ui::check_action_visible(&engine, action.id, id, channel)
         })
      }),
      (Owner::Js, _) => shown(action.id, target, || {
         phoenix_runtime::try_engine().map(|engine| {
            crate::js::ui::check_menu_visible(&engine, action.id, kind, target.id())
         })
      }),
   }
}

/// The actions registered for `target`'s menu, and the top-level ones it
/// shows.
fn menu_actions(target: Target) -> (Vec<ActionMeta>, Vec<ActionMeta>) {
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
      .filter(|action| is_action_visible(action, target))
      .cloned()
      .collect();
   (actions, visible)
}

fn append_plugin_actions(syms: &MenuSymbols, vec: *mut RawMenuVec, target: Target) {
   let (actions, visible) = menu_actions(target);
   if visible.is_empty() {
      return;
   }

   // Push a native separator first if the menu already has Discord's own items.
   // SAFETY: `vec` is the live `Vec<MenuItem>` just returned by `orig_build`.
   let has_existing = unsafe { (*vec).len > 0 };
   if has_existing && let Some(tag) = syms.separator_tag {
      let mut sep = RawMenuItem::zeroed();
      sep.put(0, tag);
      // SAFETY: `vec_push` copies one `MenuItem`, which fits `sep`.
      unsafe { syms.vec_push.push(vec.cast(), sep.as_mut_ptr()) };
   }

   for action in &visible {
      let mut children = actions
         .iter()
         .filter(|child| child.parent == Some(action.id))
         .peekable();
      if children.peek().is_none() {
         if let Some(mut item) = action_item(syms, action, target) {
            // SAFETY: `vec_push` copies one `MenuItem`, which fits `item`.
            unsafe { syms.vec_push.push(vec.cast(), item.as_mut_ptr()) };
         }
      } else if let Some(mut item) = syms
         .submenu
         .and_then(|submenu| submenu_item(syms, &submenu, action, target))
      {
         // SAFETY: `vec_push` copies one `MenuItem`, which fits `item`.
         unsafe { syms.vec_push.push(vec.cast(), item.as_mut_ptr()) };
      } else {
         // Without one of Discord's submenus to copy, the children go flat.
         let mut inline: Vec<ActionMeta> = children.cloned().collect();
         submenu_rows(&mut inline, PendingSubmenu {
            parent: action.id,
            target,
         });
         for child in &inline {
            if let Some(mut item) = action_item(syms, child, target) {
               // SAFETY: `vec_push` copies one `MenuItem`, which fits `item`.
               unsafe { syms.vec_push.push(vec.cast(), item.as_mut_ptr()) };
            }
         }
      }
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

/// Appends `target`'s plugin rows as [`ItemMenu`] items. Their ids carry a
/// click token, which [`select_detour`] turns into the row's handler. These
/// items have no submenus to copy, so children go flat.
fn append_item_rows(layout: &ItemMenu, vec: *mut RawMenuVec, target: Target) {
   let (actions, visible) = menu_actions(target);
   let mut rows = Vec::new();
   for action in &visible {
      let mut children = actions
         .iter()
         .filter(|child| child.parent == Some(action.id))
         .cloned()
         .collect::<Vec<_>>();
      if children.is_empty() {
         rows.push(action.clone());
      } else {
         submenu_rows(&mut children, PendingSubmenu {
            parent: action.id,
            target,
         });
         rows.extend(children);
      }
   }
   for action in rows {
      let token = register_click(PendingClick {
         action: action.id,
         target,
      });
      push_item(layout, vec, token, &action.label);
   }
}

/// Pushes one [`ItemMenu`] row whose click carries `token`.
fn push_item(layout: &ItemMenu, vec: *mut RawMenuVec, token: u64, label: &str) {
   // SAFETY: `sigs` found each as the function of this shape.
   let (push, new, text) = unsafe {
      (
         VecPusher::new(layout.push),
         std::mem::transmute::<usize, ItemNewFn>(layout.new),
         std::mem::transmute::<usize, TextFn>(layout.text),
      )
   };
   let id = format!("{ITEM_ID}{token}");
   let mut built: Text = [0; 3];
   let mut item = RawMenuItem::zeroed();
   // SAFETY: `text` fills the 24-byte `built` from the string; `new` builds a
   // `layout.size`-byte item in `item`, which `SCRATCH_CAP` fits, taking the
   // label; `push` moves the item into the live `Vec` the rows step was
   // handed.
   unsafe {
      text(&raw mut built, label.as_ptr(), label.len());
      new(&raw mut item, id.as_ptr(), id.len(), &raw const built);
      push.push(vec.cast(), item.as_mut_ptr());
   }
}

/// Where `item` keeps `id` inline, its length byte first.
fn inline_id_at(item: &[u8], id: &str) -> Option<usize> {
   let len = u8::try_from(id.len()).ok()?;
   item
      .windows(id.len() + 1)
      .position(|at| at[0] == len && &at[1..] == id.as_bytes())
}

/// The token the id of a row [`push_item`] added carries, `None` for
/// Discord's own.
///
/// # Safety
///
/// `id` points to a row's 24-byte id.
unsafe fn item_token(id: *const u8) -> Option<u64> {
   // SAFETY: the caller's guarantee; the id's first byte is its length when
   // `smol_str` keeps it inline, as every id `push_item` makes is.
   let bytes = unsafe {
      let len = usize::from(*id);
      if len >= size_of::<Text>() {
         return None;
      }
      std::slice::from_raw_parts(id.add(1), len)
   };
   std::str::from_utf8(bytes)
      .ok()?
      .strip_prefix(ITEM_ID)?
      .parse()
      .ok()
}

/// Answers a row [`push_item`] added with its own click handler, and
/// every other row with Discord's.
unsafe extern "C" fn select_detour(
   out: *mut [usize; 3],
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut [usize; 3] {
   let Some(&(select, tag)) = SELECT_ORIG.get() else {
      return out;
   };
   // SAFETY: `id` points to the row's id.
   let token = unsafe { item_token(id) };
   let ours = token.filter(|&token| {
      crate::menus::holds(token)
         || CLICKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map
            .contains_key(&token)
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
) -> RawMenuItem {
   let label_ss = SharedString::from_str(&action.label);
   let id_str = gpui::intern_str(&format!("sunbird-msg-action-{}", action.id));
   // SAFETY: `props_new` fills `props_size` bytes at `props`, inside the item;
   // the builders take the item by value and return it through buffers that
   // fit it.
   unsafe {
      (syms.props_new)(item.as_mut_ptr().add(props), &raw const label_ss, 0, 0);

      let mut next = RawMenuItem::zeroed();
      (syms.with_id)(&raw mut next, &raw mut item, id_str.as_ptr(), id_str.len());
      let mut item = next;

      // A row its plugin gave no icon draws none, as Discord's own do.
      if let Some(icon_id) = action.icon.as_deref().and_then(|icon| map_icon(Some(icon))) {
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
fn action_item(syms: &MenuSymbols, action: &ActionMeta, target: Target) -> Option<RawMenuItem> {
   let token = register_click(PendingClick {
      action: action.id,
      target,
   });
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let at = &syms.layout;
   let mut item = RawMenuItem::zeroed();
   item.put(0, at.action_tag);
   item.put(at.on_click_tag, 0u64);
   item.put(at.on_click, rc_ptr);
   item.put(at.on_click + 8, &raw const MENU_ACTION_VTBL);
   Some(finish_item(syms, item, at.props, action))
}

/// The kind of items a menu being filled holds, and how to add more.
#[derive(Clone, Copy)]
enum MenuRows<'a> {
   Native(&'a MenuSymbols),
   /// With where an item keeps its icon, in the menu that draws them.
   Items(&'a ItemMenu, Option<usize>),
}

impl MenuRows<'_> {
   const fn size(self) -> usize {
      match self {
         Self::Native(syms) => syms.layout.size,
         Self::Items(items, _) => items.size,
      }
   }

   fn separator(self) -> Option<u64> {
      match self {
         Self::Native(syms) => syms.separator_tag,
         Self::Items(..) => ITEM_SEPARATOR.get().copied(),
      }
   }

   /// The index of the row Discord gave id `id` in `vec`.
   fn find(self, vec: *const RawMenuVec, id: &str) -> Option<usize> {
      match self {
         Self::Native(syms) => {
            native_index(syms, vec, id).or_else(|| self.unnamed(syms.layout.size, vec, id))
         },
         // Read whole, as these items' id has no located offset.
         Self::Items(items, _) => {
            menu_items(vec, items.size)?
               .chunks_exact(items.size)
               .position(|item| inline_id_at(item, id).is_some())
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
         _ => None,
      }
   }

   /// The index of the first separator of `vec` at or after `from`.
   fn next_separator(self, vec: *const RawMenuVec, from: usize) -> Option<usize> {
      let tags = item_tags(vec, self.size())?;
      let separator = self.separator()?;
      (from..tags.len()).find(|&at| tags[at] == separator)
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
         Self::Items(items, _) => unsafe { VecPusher::new(items.push) },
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
         // These have no submenus to copy, so children go flat.
         Self::Items(items, icon) if row.children.is_empty() => {
            push_item(items, vec, row.token, &row.label);
            if let Some((at, name)) = icon.zip(row.icon.as_deref())
               && let Some(id) = map_icon(Some(name))
            {
               // SAFETY: the push left the item last in `vec`, and `sigs`
               // found `at` inside an item, where its two-byte icon is.
               unsafe {
                  let held = &*vec;
                  if held.len > before {
                     held
                        .ptr
                        .cast::<u8>()
                        .add((held.len - 1) * items.size + at)
                        .cast::<u16>()
                        .write_unaligned(id);
                  }
               }
            }
         },
         Self::Items(items, _) => {
            for child in &row.children {
               push_item(items, vec, child.token, &child.label);
            }
         },
      }
      // SAFETY: as above; the pushes only appended.
      unsafe { (*vec).len }.saturating_sub(before)
   }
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
      place_surface_rows(menu, vec, crate::menus::rows(opened))
   })
}

/// Puts each row that names a place among Discord's own rows there: right
/// after the row in `after`, else last in the group holding one of `group`,
/// else, for an `alone` row, in a group of its own above the last one.
/// Returns the rows this menu has no such place for.
fn place_surface_rows(
   menu: MenuRows<'_>,
   vec: *mut RawMenuVec,
   rows: Vec<crate::menus::Shown>,
) -> Vec<crate::menus::Shown> {
   // Rows already placed after each native row, so the next one goes below
   // them.
   let mut below = HashMap::<String, usize>::new();
   let mut left = Vec::new();
   for row in rows {
      // SAFETY: `vec` is the live `Vec` the builder filled.
      let before = unsafe { (*vec).len };
      let after = row
         .after
         .as_deref()
         .and_then(|id| Some((id, menu.find(vec, id)?)));
      let group = || row.group.iter().find_map(|id| menu.find(vec, id));
      let (to, alone) = if let Some((id, at)) = after {
         (at + 1 + below.get(id).copied().unwrap_or_default(), false)
      } else if let Some(at) = group() {
         (menu.next_separator(vec, at).unwrap_or(before), false)
      } else if row.alone
         && let Some(at) = menu.last_separator(vec)
      {
         (at + 1, true)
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
      if alone {
         menu.push_separator(vec);
         pushed += 1;
      }
      // SAFETY: as above, and the target is within the items that were there
      // before the pushes.
      unsafe { move_tail(vec, menu.size(), to.min(before), pushed) };
   }
   left
}

/// Appends `rows` at the menu's end, after a separator unless it ends on one.
fn append_surface_rows(menu: MenuRows<'_>, vec: *mut RawMenuVec, rows: &[crate::menus::Shown]) {
   if rows.is_empty() {
      return;
   }
   // SAFETY: `vec` is the live `Vec` the builder filled.
   let held = unsafe { (*vec).len };
   if held > 0 && menu.last_separator(vec) != Some(held - 1) {
      menu.push_separator(vec);
   }
   for row in rows {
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
   let item = if row.children.is_empty() {
      token_item(syms, &TokenRow {
         token:  row.token,
         label:  &row.label,
         danger: row.danger,
         icon:   row.icon.as_deref(),
         child:  false,
      })
   } else if let Some(item) = syms
      .submenu
      .and_then(|submenu| surface_submenu_item(syms, &submenu, row))
   {
      Some(item)
   } else {
      // Without one of Discord's submenus to copy, the children go flat,
      // drawn as the menu's own rows.
      for child in &row.children {
         let flat = TokenRow {
            token:  child.token,
            label:  &child.label,
            danger: row.danger,
            icon:   child.icon.as_deref(),
            child:  false,
         };
         if let Some(mut item) = token_item(syms, &flat) {
            // SAFETY: `vec_push` copies one `MenuItem`, which fits `item`.
            unsafe { syms.vec_push.push(vec.cast(), item.as_mut_ptr()) };
         }
      }
      None
   };
   if let Some(mut item) = item {
      // SAFETY: `vec_push` copies one `MenuItem`, which fits `item`.
      unsafe { syms.vec_push.push(vec.cast(), item.as_mut_ptr()) };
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
   token:  u64,
   label:  &'a str,
   danger: bool,
   icon:   Option<&'a str>,
   /// Whether it sits in a submenu, where a row without an icon shows none
   /// instead of the puzzle piece.
   child:  bool,
}

/// What [`finish_item`] needs of a `menus` row.
fn token_meta(row: &TokenRow<'_>) -> ActionMeta {
   ActionMeta {
      id: row.token,
      label: row.label.to_owned(),
      icon: row.icon.map(str::to_owned),
      danger: row.danger,
      priority: 0,
      has_visible: false,
      // Only read by `finish_item` to tell submenu rows apart.
      parent: row.child.then_some(row.token),
      owner: Owner::Js,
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
   item.put(at.on_click_tag, 0u64);
   item.put(at.on_click, rc_ptr);
   item.put(at.on_click + 8, &raw const MENU_ACTION_VTBL);
   Some(finish_item(syms, item, at.props, &token_meta(row)))
}

/// A `menus` submenu's child row, kept until the submenu opens.
#[derive(Clone, PartialEq, Eq)]
struct SurfaceChild {
   token:  u64,
   label:  String,
   danger: bool,
   icon:   Option<String>,
}

/// `menus` submenus' children by submenu token.
static SURFACE_SUBMENUS: LazyLock<Mutex<ClickTable<Vec<SurfaceChild>>>> =
   LazyLock::new(|| {
      Mutex::new(ClickTable {
         order: VecDeque::new(),
         map:   HashMap::new(),
      })
   });

/// `menus` submenus' builder vtable, entering [`build_surface_submenu`].
static SURFACE_SUBMENU_VTBL: OnceLock<Option<RcFnVtbl>> = OnceLock::new();

/// A native submenu listing `row`'s children when it opens.
fn surface_submenu_item(
   syms: &MenuSymbols,
   submenu: &SubmenuLayout,
   row: &crate::menus::Shown,
) -> Option<RawMenuItem> {
   if submenu.props_size != syms.layout.props_size {
      return None;
   }
   let vtbl = SURFACE_SUBMENU_VTBL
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
      .as_ref()?;
   let children = row
      .children
      .iter()
      .map(|child| {
         SurfaceChild {
            token:  child.token,
            label:  child.label.clone(),
            danger: row.danger,
            icon:   child.icon.clone(),
         }
      })
      .collect();
   let token = SURFACE_SUBMENUS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(children);
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let mut item = RawMenuItem::zeroed();
   item.put(0, submenu.tag);
   item.put(submenu.builder, rc_ptr);
   item.put(submenu.builder + 8, ptr::from_ref(vtbl));
   item.put(submenu.kind, submenu.kind_value);
   Some(finish_item(
      syms,
      item,
      submenu.props,
      &token_meta(&TokenRow {
         token:  row.token,
         label:  &row.label,
         danger: row.danger,
         icon:   row.icon.as_deref(),
         child:  false,
      }),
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
      let Some(children) = SURFACE_SUBMENUS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .map
         .get(&token)
         .cloned()
      else {
         return;
      };
      for child in &children {
         let row = TokenRow {
            token:  child.token,
            label:  &child.label,
            danger: child.danger,
            icon:   child.icon.as_deref(),
            child:  true,
         };
         if let Some(mut item) = token_item(syms, &row) {
            // SAFETY: `out` is the empty `Vec<MenuItem>` written above, grown
            // by Discord's own push.
            unsafe { syms.vec_push.push(out.cast(), item.as_mut_ptr()) };
         }
      }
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
      });
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let mut item = RawMenuItem::zeroed();
   item.put(0, submenu.tag);
   item.put(submenu.builder, rc_ptr);
   item.put(submenu.builder + 8, ptr::from_ref(vtbl));
   item.put(submenu.kind, submenu.kind_value);
   Some(finish_item(syms, item, submenu.props, action))
}

/// A submenu's rows as the plugin labels them now, by parent row and the id
/// of the thing the menu is on.
static LABELS: LazyLock<Mutex<MenuCache<Vec<ChoiceSpec>>>> =
   LazyLock::new(|| Mutex::new(MenuCache::new()));

/// A submenu's rows as they show: relabeled, then without those whose
/// `visible` says no, so a relabel answer still lines up with every row.
fn submenu_rows(children: &mut Vec<ActionMeta>, pending: PendingSubmenu) {
   relabel(children, pending);
   children.retain(|child| is_action_visible(child, pending.target));
}

/// Gives `children` the labels the plugin would write for the thing this menu
/// is on, so a row can read "Unfavorite" rather than "Favorite".
///
/// Discord rebuilds an open submenu as often as an open menu, so the answer
/// is kept briefly the way [`shown`] keeps its own, and the rows the plugin
/// registered stand whenever it answers nothing, answers an empty list, or
/// answers a list of another length.
fn relabel(children: &mut [ActionMeta], pending: PendingSubmenu) {
   let (target, key) = (pending.target, (pending.parent, pending.target.id()));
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
   let fresh = ask_children(owner, pending.parent, target);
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
      child.icon = match &row.icon {
         Some(IconSpec::Mana(name)) => Some(name.clone()),
         Some(IconSpec::Svg(_) | IconSpec::Url(_)) | None => None,
      };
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

/// A plugin submenu's builder, `fn(&self) -> Vec<MenuItem>`, which Discord
/// runs when the submenu opens.
unsafe extern "C" fn build_submenu(out: *mut RawMenuVec, data: *const u64) -> *mut RawMenuVec {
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
      let Some(pending) = SUBMENUS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .map
         .get(&token)
         .copied()
      else {
         return;
      };
      let mut children: Vec<ActionMeta> = ACTIONS.read().map_or_else(
         |_| Vec::new(),
         |guard| {
            guard
               .iter()
               .filter(|child| child.parent == Some(pending.parent))
               .cloned()
               .collect()
         },
      );
      submenu_rows(&mut children, pending);
      for child in &children {
         if let Some(mut item) = action_item(syms, child, pending.target) {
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
/// [`append_plugin_actions`] calls them the x86 way.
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
      append_plugin_actions,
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
            separator_tag:     menu.separator_tag,
            layout:            menu.layout,
            id_offset:         None,
            submenu:           super::submenu(ix),
         }
      };
      syms.id_offset = super::inline_id_offset(&syms);
      let _ = MENU_SYMS.set(syms);
      let _ = IDS.set((menu.message_id_offset, menu.channel_id_offset, menu.message));
      log::info!("desktop context menu: hooked MessageContextMenu {menu:x?}");
      super::install_target_menus(image, ix);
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
      let ids = match (IDS.get(), input.is_null(), wanted) {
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
            if active && snowflake(id) && !message.is_null() {
               // SAFETY: the input holds the live `&Message` the menu is for.
               unsafe { super::remember_message(message, id) };
            }
            (snowflake(id) && snowflake(channel)).then_some((id, channel))
         },
         _ => None,
      };
      // SAFETY: forwards every register to the original builder.
      let mut out = unsafe { orig(input, a1, a2, a3, a4, a5, a6, a7, f0, f1, f2, f3) };
      if let (Some((message, channel)), Some(syms)) = (ids, MENU_SYMS.get()) {
         if let Some(press) = crate::double_click::take_press(message)
            && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
               super::press_item(syms, &raw mut out, &press.item, press.window, press.app)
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
         if active {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
               append_plugin_actions(syms, &raw mut out, Target::Message {
                  id:      message,
                  channel,
               });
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
   inline_id_at(bytes, PROBE)
}

/// Runs the click handler of the item with id `id` in the menu `vec`, with
/// the click's window and app, and empties the menu so it never shows.
/// Whether it pressed.
fn press_item(
   syms: &MenuSymbols,
   vec: *mut RawMenuVec,
   id: &str,
   window: *mut c_void,
   app: *mut c_void,
) -> bool {
   type CallFn = unsafe extern "C" fn(*const u8, *const u8, *mut c_void, *mut c_void);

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
   let mut app = app;
   // SAFETY: an `Rc<dyn Fn>` Discord built, whose value follows the two counts
   // at the vtable's alignment.
   unsafe {
      let align = (*vtbl).align.max(1);
      let value = (rc + 16usize.div_ceil(align) * align) as *const u8;
      let call = std::mem::transmute::<*const c_void, CallFn>((*vtbl).call);
      call(value, ptr::null(), window, (&raw mut app).cast());
   }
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
   use super::*;

   #[test]
   fn a_row_registered_again_keeps_its_token() {
      let mut table = ClickTable {
         order: VecDeque::new(),
         map:   HashMap::new(),
      };
      let row = |action| PendingClick {
         action,
         target: Target::Guild(7),
      };
      let child = table.insert(row(1));
      for _ in 0..MAX_PENDING_CLICKS * 2 {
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
   fn a_label_is_found_outside_separators() {
      let row =
         |tag: usize, ptr: usize, len: usize| [tag, 7, ptr, len].map(usize::to_ne_bytes).concat();
      let items = [row(4, 0x1000, 12), row(2, 0x1000, 11), row(0, 0x1000, 12)].concat();
      assert_eq!(labelled_row(&items, 32, 4, (0x1000, 12)), Some(2));
      assert_eq!(labelled_row(&items, 32, 4, (0x2000, 12)), None);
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
         assert_eq!(inline_id_at(item, id), Some(ID_AT));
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
}
