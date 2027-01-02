//! Rows in the menus [`phoenix_sigs::locate::more_menus`] finds: a role's in
//! the server's settings, an emoji's in the emoji picker and a registered
//! game's. They take only the `menus` surface's rows, after Discord's own.
//!
//! The first and the older emoji picker's are made of the server menu's
//! items, whose clicks go to one handler for the whole menu. The newer emoji
//! picker's and the game's are hosted ones, whose items carry a handler each,
//! so a submenu there goes flat.

use std::{
   cell::Cell,
   ffi::c_void,
   hash::{
      BuildHasher as _,
      BuildHasherDefault,
      DefaultHasher,
   },
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   ptr,
   sync::OnceLock,
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::{
   gif_menu::{
      ENTRY_CAP,
      GifMenu,
      ICON_CAP,
      ITEM_CAP,
      MENU_CAP,
   },
   more_menus::CHECKBOX,
};

use super::{
   BuildTargetFn,
   ItemRows,
   ItemStyle,
   MENU_ACTION_VTBL,
   MenuRows,
   ROWS_ITEMS,
   RawMenuVec,
   append_surface_rows,
   child_row,
   holds_menu,
   item_token,
   look,
   read_text,
   row_color,
   surface_rows,
};
use crate::{
   gpui::{
      self,
      RcFnVtbl,
      RcInner,
      Scratch,
      SharedString,
   },
   members::MIN_SNOWFLAKE,
   menus::{
      Opened,
      ShownChild,
   },
};

/// `fn(&mut Vec<Item>) -> Rc<Vec<Item>>`.
type BoxFn = unsafe extern "C" fn(*mut RawMenuVec) -> *mut c_void;
/// `fn(out, page, role: u64, _)`.
type RoleFn = unsafe extern "C" fn(*mut c_void, *mut c_void, u64, usize) -> *mut c_void;
/// `fn(&self, id: &Text, cx)`.
type ClickFn = unsafe extern "C" fn(*const c_void, *const u8, *mut c_void);
type ItemNewFn = unsafe extern "C" fn(*mut u8, *const u8, usize, *const SharedString) -> *mut u8;
type WithIconFn = unsafe extern "C" fn(*mut u8, *mut u8, *const u8) -> *mut u8;
type OnClickFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut RcInner, *const RcFnVtbl) -> *mut u8;
type PushFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8;
type CheckFn = unsafe extern "C" fn(*mut u8, *mut u8, u8, bool) -> *mut u8;

const ROLE: &str = "settings-role";
const EMOJI: &str = "expression-picker";
const GAME: &str = "registered-game";
/// The hosted menus, by their detour.
const HOSTED: [&str; 2] = [EMOJI, GAME];

/// The parts hosted items are made with.
struct Parts {
   found:     GifMenu,
   item_new:  ItemNewFn,
   with_icon: WithIconFn,
   on_click:  OnClickFn,
   push:      PushFn,
   check:     Option<CheckFn>,
}

static ROLE_LOOK: OnceLock<RoleFn> = OnceLock::new();
static ROLE_WHOLE: OnceLock<BoxFn> = OnceLock::new();
static ROLE_CLICK: OnceLock<ClickFn> = OnceLock::new();
static EMOJI_BUILD: OnceLock<BuildTargetFn> = OnceLock::new();
static EMOJI_CLICK: OnceLock<ClickFn> = OnceLock::new();
static BUILD: [OnceLock<BuildTargetFn>; 2] = [const { OnceLock::new() }; 2];
static PARTS: OnceLock<Parts> = OnceLock::new();
/// How rows are pushed into the menus made of items.
static ITEMS: OnceLock<ItemRows> = OnceLock::new();

thread_local! {
   /// The role looked up last, whose menu may be about to be filled.
   static LOOKED: Cell<u64> = const { Cell::new(0) };
}

/// The handler of an emoji's row, whose picker would cover what it opens.
static PICKER_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: ptr::null(),
   size:          size_of::<u64>(),
   align:         align_of::<u64>(),
   call_once:     picker_pressed as *const c_void,
   call_mut:      picker_pressed as *const c_void,
   call:          picker_pressed as *const c_void,
   extra:         ptr::null(),
};

/// Hooks the menus this build has, once the server menu's items are known.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if let Some(rows) = ROWS_ITEMS.iter().find_map(OnceLock::get) {
      let _ = ITEMS.set(ItemRows {
         menu:         phoenix_sigs::locate::menu::ItemMenu {
            style: ItemStyle {
               submenu: None,
               ..rows.menu.style
            },
            ..rows.menu
         },
         align:        rows.align,
         label_offset: rows.label_offset,
         icons:        true,
      });
      install_role(image, ix);
      install_emoji(image, ix);
   } else {
      log::warn!("more menus: the server menu isn't hooked, no rows on the menus of its items");
   }
   install_hosted(image, ix);
}

fn install_role(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let menu = match crate::located::ROLE_MENU.get(ix) {
      Ok(menu) => menu,
      Err(err) => return log::warn!("more menus: {err}, no rows on roles in server settings"),
   };
   // SAFETY: runs from `prepare` before Discord threads execute, and the
   // locator checked what each function takes. The clicks go first, so that no
   // row is drawn that does nothing.
   unsafe {
      let Some(click) = crate::hook::<ClickFn>(
         image,
         menu.click,
         role_click as *const () as usize,
         "more menus: role click hook failed",
      ) else {
         return;
      };
      let _ = ROLE_CLICK.set(click);
      let Some(look) = crate::hook_call::<RoleFn>(
         image,
         menu.role,
         role_look as *const () as usize,
         "more menus: role hook failed",
      ) else {
         return;
      };
      let _ = ROLE_LOOK.set(look);
      if let Some(whole) = crate::hook_call::<BoxFn>(
         image,
         menu.whole,
         role_whole as *const () as usize,
         "more menus: role menu hook failed",
      ) {
         let _ = ROLE_WHOLE.set(whole);
      }
   }
}

fn install_emoji(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let menu = match crate::located::EMOJI_ITEMS.get(ix) {
      Ok(menu) => menu,
      Err(err) => return log::warn!("more menus: {err}, no rows in the older emoji picker"),
   };
   // SAFETY: as in `install_role`.
   unsafe {
      let Some(click) = crate::hook::<ClickFn>(
         image,
         menu.click,
         emoji_click as *const () as usize,
         "more menus: emoji click hook failed",
      ) else {
         return;
      };
      let _ = EMOJI_CLICK.set(click);
      if let Some(build) = crate::hook::<BuildTargetFn>(
         image,
         menu.build,
         emoji_build as *const () as usize,
         "more menus: emoji menu hook failed",
      ) {
         let _ = EMOJI_BUILD.set(build);
      }
   }
}

fn install_hosted(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let menus = match crate::located::HOSTED_MENUS.get(ix) {
      Ok(menus) => menus,
      Err(err) => return log::warn!("more menus: {err}, no rows in hosted menus"),
   };
   let found = match crate::located::GIF_MENU.get(ix) {
      Ok(found) => found,
      Err(err) => return log::warn!("more menus: {err}, no rows in hosted menus"),
   };
   if let Err(err) = &menus.check {
      log::warn!("more menus: {err}, no checkboxes in hosted menus");
   }
   // SAFETY: the locators decoded each function from Discord's own calls, with
   // these argument orders.
   let _ = PARTS.set(unsafe {
      Parts {
         found,
         item_new: std::mem::transmute::<usize, ItemNewFn>(found.item_new),
         with_icon: std::mem::transmute::<usize, WithIconFn>(found.with_icon),
         on_click: std::mem::transmute::<usize, OnClickFn>(found.on_click),
         push: std::mem::transmute::<usize, PushFn>(found.push),
         check: menus
            .check
            .ok()
            .map(|check| std::mem::transmute::<usize, CheckFn>(check)),
      }
   });
   let detours: [BuildTargetFn; 2] = [hosted_detour::<0>, hosted_detour::<1>];
   for (at, menu) in [menus.emoji, menus.game].into_iter().enumerate() {
      let build = match menu {
         Ok(build) => build,
         Err(err) => {
            log::warn!("more menus: no {} rows: {err}", HOSTED[at]);
            continue;
         },
      };
      // SAFETY: runs from `prepare` before Discord threads execute, and the
      // locator checked that the builder fits the arguments passed on.
      if let Some(orig) = unsafe {
         crate::hook::<BuildTargetFn>(
            image,
            build,
            detours[at] as *const () as usize,
            "more menus: hook failed",
         )
      } {
         let _ = BUILD[at].set(orig);
      }
   }
}

/// Whether this build draws rows for `target`, one of this module's.
pub fn hooked(target: &str) -> bool {
   match target {
      ROLE => ROLE_WHOLE.get().is_some(),
      EMOJI => EMOJI_BUILD.get().is_some() || BUILD[0].get().is_some(),
      GAME => BUILD[1].get().is_some(),
      _ => false,
   }
}

unsafe extern "C" fn role_look(
   out: *mut c_void,
   page: *mut c_void,
   role: u64,
   a3: usize,
) -> *mut c_void {
   LOOKED.set(role);
   // SAFETY: forwards the call's arguments.
   unsafe { ROLE_LOOK.wait()(out, page, role, a3) }
}

unsafe extern "C" fn role_whole(vec: *mut RawMenuVec) -> *mut c_void {
   let role = LOOKED.take();
   if !vec.is_null() && role >= MIN_SNOWFLAKE && crate::menus::wanted_on(ROLE) {
      let _ = catch_unwind(|| add(vec, &role_opened(role)));
   }
   // SAFETY: forwards the call's argument.
   unsafe { ROLE_WHOLE.wait()(vec) }
}

fn role_opened(role: u64) -> Opened {
   Opened {
      targets: vec![ROLE],
      key:     role,
      context: serde_json::json!({ "role_id": role.to_string() }).to_string(),
   }
}

/// Adds the rows for the menu `opened` describes to the items in `vec`.
fn add(vec: *mut RawMenuVec, opened: &Opened) {
   let Some(rows) = ITEMS.get() else {
      return;
   };
   if holds_menu(vec, rows.menu.size) {
      let menu = MenuRows::Items(rows);
      let left = surface_rows(menu, vec, Some(opened));
      append_surface_rows(menu, vec, &left);
   }
}

unsafe extern "C" fn role_click(handler: *const c_void, id: *const u8, cx: *mut c_void) {
   // SAFETY: Discord passes the clicked row's id.
   if unsafe { item_token(id) }.is_some_and(crate::menus::press) {
      return;
   }
   // SAFETY: forwards all arguments to Discord's handler.
   unsafe { ROLE_CLICK.wait()(handler, id, cx) }
}

unsafe extern "C" fn emoji_click(handler: *const c_void, id: *const u8, cx: *mut c_void) {
   // SAFETY: Discord passes the clicked row's id.
   if let Some(token) = unsafe { item_token(id) }.filter(|&token| crate::menus::holds(token)) {
      press_in_picker(token);
      return;
   }
   // SAFETY: forwards all arguments to Discord's handler.
   unsafe { EMOJI_CLICK.wait()(handler, id, cx) }
}

/// Runs the row `token` stands for once the picker is closed, through
/// Discord's own Ctrl+E (`nav::EmojiPicker`), which toggles it. GPUI draws it
/// over everything, a modal the row opens included.
fn press_in_picker(token: u64) {
   crate::gpui_shortcuts::press_after_input(&[b"e"]);
   let spawned = std::thread::Builder::new()
      .name("sunbird-emoji-press".to_owned())
      .spawn(move || {
         std::thread::sleep(std::time::Duration::from_millis(150));
         crate::menus::press(token);
      });
   if let Err(err) = spawned {
      log::warn!("more menus: starting the press thread: {err}");
   }
}

unsafe extern "C" fn picker_pressed(
   data: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if !data.is_null() {
      // SAFETY: `data` points to the token `alloc_rc_u64` was given.
      press_in_picker(unsafe { data.read_unaligned() });
   }
}

unsafe extern "C" fn emoji_build(
   out: *mut c_void,
   emoji: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   let opened = crate::menus::wanted_on(EMOJI)
      // SAFETY: the locator checked that this is the emoji's description.
      .then(|| unsafe { emoji_opened(described(emoji)) })
      .flatten();
   // SAFETY: forwards every argument to Discord's builder.
   let returned = unsafe { EMOJI_BUILD.wait()(out, emoji, a2, a3, s0, s1, s2, s3) };
   if let Some(opened) = opened {
      let _ = catch_unwind(AssertUnwindSafe(|| add(out.cast(), &opened)));
   }
   returned
}

unsafe extern "C" fn hosted_detour<const AT: usize>(
   out: *mut c_void,
   on: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   // Read first, as the builder may drop what its arguments point at.
   let opened = crate::menus::wanted_on(HOSTED[AT])
      .then(|| {
         // SAFETY: the locator checked what each builder is given.
         unsafe {
            if AT == 0 {
               emoji_opened(described(on))
            } else {
               game_opened(described(on))
            }
         }
      })
      .flatten();
   // SAFETY: forwards every argument to Discord's builder.
   let returned = unsafe { BUILD[AT].wait()(out, on, a2, a3, s0, s1, s2, s3) };
   if let (Some(opened), Some(parts)) = (opened, PARTS.get()) {
      let _ = catch_unwind(AssertUnwindSafe(|| append(parts, out.cast(), &opened)));
   }
   returned
}

fn described(on: u64) -> *const u8 {
   usize::try_from(on).map_or(ptr::null(), ptr::with_exposed_provenance)
}

/// The text a `String` or an `Option<String>` at `at` holds.
///
/// # Safety
///
/// Three words are readable at `at`, of a live one.
unsafe fn text_at(at: *const u8) -> Option<String> {
   // SAFETY: the caller's words. `None` has a capacity no `String` has.
   unsafe {
      let [cap, text, len] = at.cast::<[usize; 3]>().read_unaligned();
      (cap.cast_signed() >= 0 && len <= cap)
         .then(|| read_text(ptr::with_exposed_provenance(text), len))
         .flatten()
   }
}

/// The menu on the emoji described at `on`, `None` on a sticker.
///
/// # Safety
///
/// `on` is null or what the emoji picker's menus are built from.
unsafe fn emoji_opened(on: *const u8) -> Option<Opened> {
   if on.is_null() {
      return None;
   }
   // SAFETY: the places the locator found in the description.
   let (written, marked) = unsafe {
      if *on.add(0x60) != 0 {
         return None;
      }
      (text_at(on), text_at(on.add(0x30)))
   };
   let emoji = emoji_context(written.as_deref(), marked.as_deref())?;
   Some(Opened {
      targets: vec![EMOJI],
      key:     hash(marked.as_deref().or(written.as_deref())?),
      context: serde_json::json!({ "emoji": emoji }).to_string(),
   })
}

/// An emoji as the other menus say it: a custom one from how it is `marked`,
/// `<a:name:id>`, any other as it is `written`.
fn emoji_context(written: Option<&str>, marked: Option<&str>) -> Option<serde_json::Value> {
   if let Some(marked) = marked {
      let mut parts = marked.strip_prefix('<')?.strip_suffix('>')?.split(':');
      let animated = match parts.next()? {
         "" => false,
         "a" => true,
         _ => return None,
      };
      let (name, id) = (parts.next()?, parts.next()?);
      let whole = parts.next().is_none() && !name.is_empty();
      return (whole && id.parse::<u64>().is_ok()).then(|| {
         serde_json::json!({ "id": id, "name": name, "animated": animated })
      });
   }
   written
      .filter(|text| !text.is_empty())
      .map(|text| serde_json::json!({ "text": text }))
}

/// The menu on the game described at `on`.
///
/// # Safety
///
/// `on` is null or what the registered game's menu is built from.
unsafe fn game_opened(on: *const u8) -> Option<Opened> {
   if on.is_null() {
      return None;
   }
   // SAFETY: the places the locator found in the description.
   let (id, name, program) = unsafe {
      let [has, id] = on.cast::<[u64; 2]>().read_unaligned();
      (
         (has == 1 && id >= MIN_SNOWFLAKE).then_some(id),
         text_at(on.add(0x10)),
         text_at(on.add(0x28)),
      )
   };
   game_context(id, name.as_deref(), program.as_deref())
}

fn game_context(id: Option<u64>, name: Option<&str>, program: Option<&str>) -> Option<Opened> {
   let mut context = serde_json::Map::new();
   if let Some(id) = id {
      context.insert("id".to_owned(), id.to_string().into());
   }
   for (key, text) in [("name", name), ("exe_path", program)] {
      if let Some(text) = text.filter(|text| !text.is_empty()) {
         context.insert(key.to_owned(), text.into());
      }
   }
   // What tells one game from another.
   let key = id.or_else(|| program.or(name).map(hash))?;
   Some(Opened {
      targets: vec![GAME],
      key,
      context: serde_json::Value::Object(context).to_string(),
   })
}

fn hash(text: &str) -> u64 {
   BuildHasherDefault::<DefaultHasher>::default().hash_one(text)
}

/// A row of a hosted menu.
struct Row<'a> {
   token:   u64,
   label:   &'a str,
   checked: Option<bool>,
   icon:    Option<u16>,
}

/// Pushes the rows for the menu `opened` describes into the hosted menu at
/// `out`.
fn append(parts: &Parts, out: *mut u8, opened: &Opened) {
   if out.is_null() {
      return;
   }
   let picker = opened.targets.contains(&EMOJI);
   for row in crate::menus::rows(opened) {
      if row.children.is_empty() {
         let color = row_color(row.color, row.disabled);
         let (label, icon) = crate::mana_icons::or_in_label(&row.label, row.icon.as_deref());
         push(parts, out, picker, &Row {
            token:   row.token,
            label:   &label,
            checked: row.checked,
            icon:    look(icon.as_deref(), color),
         });
      } else {
         push_children(parts, out, picker, &row.children);
      }
   }
}

fn push_children(parts: &Parts, out: *mut u8, picker: bool, children: &[ShownChild]) {
   for child in children.iter().filter(|child| !child.separator) {
      if child.children.is_empty() {
         let row = child_row(child, true);
         let (label, icon) = crate::mana_icons::or_in_label(row.label, row.icon);
         push(parts, out, picker, &Row {
            token:   row.token,
            label:   &label,
            checked: row.checked,
            icon:    look(icon.as_deref(), row.color),
         });
      } else {
         push_children(parts, out, picker, &child.children);
      }
   }
}

fn push(parts: &Parts, out: *mut u8, picker: bool, row: &Row<'_>) {
   let found = &parts.found;
   let Some(rc) = gpui::alloc_rc_u64(row.token) else {
      return;
   };
   let vtable = if picker { &PICKER_VTBL } else { &MENU_ACTION_VTBL };
   let label = SharedString::from_str(row.label);
   let id = gpui::intern_str(&format!("sunbird-menu-{}", row.token));
   let mut item = Scratch::<ITEM_CAP>::zeroed();
   // SAFETY: each constructor builds one item, `item_size` bytes that
   // `ITEM_CAP` holds, taking the previous one, the label and the `Rc` by
   // value; the entry is `entry_size` bytes at `entry` inside the item, and
   // `push` moves the `menu_size` bytes at `out` and the item into `moved`.
   unsafe {
      (parts.item_new)(item.as_mut_ptr(), id.as_ptr(), id.len(), &raw const label);
      if let Some(icon) = row.icon {
         let mut spec = Scratch::<ICON_CAP>::zeroed();
         spec.put(0, found.icon_tag);
         spec.put(found.icon, icon);
         let mut next = Scratch::<ITEM_CAP>::zeroed();
         (parts.with_icon)(next.as_mut_ptr(), item.as_mut_ptr(), spec.as_ptr());
         item = next;
      }
      let at = item.as_mut_ptr().add(found.entry);
      if let (Some(check), Some(checked)) = (parts.check, row.checked) {
         let mut entry = Scratch::<ENTRY_CAP>::zeroed();
         check(entry.as_mut_ptr(), at, CHECKBOX, checked);
         ptr::copy_nonoverlapping(entry.as_ptr(), at, found.entry_size);
      }
      let mut entry = Scratch::<ENTRY_CAP>::zeroed();
      (parts.on_click)(entry.as_mut_ptr(), at, rc, vtable);
      ptr::copy_nonoverlapping(entry.as_ptr(), at, found.entry_size);
      let mut moved = Scratch::<MENU_CAP>::zeroed();
      (parts.push)(moved.as_mut_ptr(), out, item.as_mut_ptr());
      ptr::copy_nonoverlapping(moved.as_ptr(), out, found.menu_size);
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn an_emoji_is_read_from_how_it_is_marked() {
      assert_eq!(
         emoji_context(None, Some("<:blob:41771983423143937>")),
         Some(serde_json::json!({"id": "41771983423143937", "name": "blob", "animated": false}))
      );
      assert_eq!(
         emoji_context(None, Some("<a:wave:7>")),
         Some(serde_json::json!({"id": "7", "name": "wave", "animated": true}))
      );
      for wrong in ["", "<b:wave:7>", "<:wave:x>", "<::7>", "<:a:1:2>", "wave"] {
         assert_eq!(emoji_context(Some("x"), Some(wrong)), None, "{wrong}");
      }
      assert_eq!(
         emoji_context(Some("\u{1F98A}"), None),
         Some(serde_json::json!({"text": "\u{1F98A}"}))
      );
      assert_eq!(emoji_context(Some(""), None), None);
      assert_eq!(emoji_context(None, None), None);
   }

   /// A description laid out as the builders read it.
   fn option(text: Option<&'static str>) -> [usize; 3] {
      text.map_or([usize::MAX, 8, 0], |text| {
         [text.len(), text.as_ptr().expose_provenance(), text.len()]
      })
   }

   #[test]
   fn a_picker_emoji_is_read_and_a_sticker_is_not() {
      let mut words = [0_usize; 14];
      words[..3].copy_from_slice(&option(None));
      words[3..6].copy_from_slice(&option(Some("7")));
      words[6..9].copy_from_slice(&option(Some("<a:wave:7>")));
      // SAFETY: laid out as the menus' builders read it.
      let opened = unsafe { emoji_opened(words.as_ptr().cast()) }.expect("an emoji");
      assert_eq!(opened.targets, ["expression-picker"]);
      assert_eq!(
         serde_json::from_str::<serde_json::Value>(&opened.context).ok(),
         Some(serde_json::json!({"emoji": {"id": "7", "name": "wave", "animated": true}}))
      );
      words[12] = 1;
      // SAFETY: as above.
      assert!(unsafe { emoji_opened(words.as_ptr().cast()) }.is_none());
   }

   #[test]
   fn a_registered_game_is_read_with_and_without_an_id() {
      let mut words = [0_usize; 22];
      words[0] = 1;
      words[1] = usize::try_from(MIN_SNOWFLAKE).unwrap_or_default() + 5;
      words[2..5].copy_from_slice(&option(Some("Doom")));
      words[5..8].copy_from_slice(&option(Some("c:/doom.exe")));
      // SAFETY: laid out as the menu's builder reads it.
      let known = unsafe { game_opened(words.as_ptr().cast()) }.expect("a game");
      assert_eq!(known.key, MIN_SNOWFLAKE + 5);
      words[0] = 0;
      // SAFETY: as above.
      let added = unsafe { game_opened(words.as_ptr().cast()) }.expect("a game");
      assert_eq!(
         serde_json::from_str::<serde_json::Value>(&added.context).ok(),
         Some(serde_json::json!({"name": "Doom", "exe_path": "c:/doom.exe"}))
      );
      assert_ne!(known.key, added.key);
      assert!(game_context(None, None, None).is_none());
   }

   #[test]
   fn a_role_is_named_by_its_id() {
      let opened = role_opened(MIN_SNOWFLAKE);
      assert_eq!(opened.targets, ["settings-role"]);
      assert_eq!(opened.context, format!(r#"{{"role_id":"{MIN_SNOWFLAKE}"}}"#));
   }
}
