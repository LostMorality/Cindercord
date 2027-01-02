//! Rows in the menus [`phoenix_sigs::locate::menu_places`] finds: the message
//! box's right-click and plus menus, the ones on a stream, a channel mention
//! and a role mention, and the one on the picture open in the media viewer,
//! which is on `image` as the message menu on a picture is, with `viewer` in
//! its context. They take only the `menus` surface's rows.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   ffi::c_void,
   fmt::Write as _,
   hash::{
      BuildHasher as _,
      BuildHasherDefault,
      DefaultHasher,
   },
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   sync::{
      Once,
      OnceLock,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;

use super::{
   BuildTargetFn,
   MENU_SYMS,
   MenuRows,
   ON_POPOUT_MENU,
   RawMenuVec,
   append_surface_rows,
   holds_menu,
   menu_items,
   place_surface_rows,
   read_text,
   surface_rows,
   with_handler,
};
use crate::{
   members::MIN_SNOWFLAKE,
   menus::{
      Opened,
      Shown,
   },
};

/// `fn(&mut Vec<MenuItem>) -> Rc<Vec<MenuItem>>`.
type BoxFn = unsafe extern "C" fn(*mut RawMenuVec) -> *mut c_void;
/// `fn(out, groups, viewer, url: &String) -> out`, the text's words its
/// capacity, address and length.
type GroupsFn =
   unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const [usize; 3]) -> *mut c_void;

/// The message box's menus, by their detour.
const BOXED: [&str; 2] = ["textarea", "channel-attach"];
/// The menus their builders return, by their detour.
const RETURNED: [&str; 3] = ["stream", "channel-mention", "role"];
/// Longer than any stream's key.
const KEY_MAX: usize = 96;
/// Bytes of an id a row keeps in itself.
const INLINE_MAX: usize = 23;

static BOX: [OnceLock<BoxFn>; 2] = [const { OnceLock::new() }; 2];
static BUILD: [OnceLock<BuildTargetFn>; 3] = [const { OnceLock::new() }; 3];
static PANE_MENU: OnceLock<BuildTargetFn> = OnceLock::new();
static VIEWER_GROUPS: OnceLock<GroupsFn> = OnceLock::new();
static VIEWER_WHOLE: OnceLock<BoxFn> = OnceLock::new();
/// How many lists of rows each of the message box's menus is made of.
static LISTS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

thread_local! {
   /// The chat pane whose menu is being built.
   static PANE: Cell<usize> = const { Cell::new(0) };
   /// The rows no list of that menu had a place for yet, and the lists done.
   static WAITING: RefCell<Option<(usize, Vec<Shown>)>> = const { RefCell::new(None) };
   /// The address of the picture whose menu the media viewer is building.
   static VIEWED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Hooks the menus this build has, once the message menu's constructors are
/// known.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if MENU_SYMS.get().is_none() {
      log::warn!("menu places: the message menu isn't hooked, no rows on the menus built like it");
      return;
   }
   match crate::located::BOX_MENUS.get(ix) {
      Ok(menus) => {
         // SAFETY: runs from `prepare` before Discord threads execute, and the
         // locator checked that the function fits the arguments passed on.
         if let Some(orig) = unsafe {
            crate::hook::<BuildTargetFn>(
               image,
               menus.pane,
               pane_detour as *const () as usize,
               "menu places: pane menu hook failed",
            )
         } {
            let _ = PANE_MENU.set(orig);
            hook_sites(image, 0, &menus.textarea, box_detour::<0>);
            hook_sites(image, 1, &menus.attach, box_detour::<1>);
         }
      },
      Err(err) => log::warn!("menu places: {err}, no rows on the message box's menus"),
   }
   install_viewer(image, ix);
   let menus = match crate::located::RETURNED_MENUS.get(ix) {
      Ok(menus) => menus,
      Err(err) => {
         log::warn!("menu places: {err}, no rows on streams or mentions");
         return;
      },
   };
   let menus = [menus.stream, menus.channel_mention, menus.role_mention];
   let detours: [BuildTargetFn; 3] = [
      returned_detour::<0>,
      returned_detour::<1>,
      returned_detour::<2>,
   ];
   for (at, menu) in menus.into_iter().enumerate() {
      let build = match menu {
         Ok(build) => build,
         Err(err) => {
            log::warn!("menu places: no {} rows: {err}", RETURNED[at]);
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
            "menu places: hook failed",
         )
      } {
         let _ = BUILD[at].set(orig);
      }
   }
}

/// Points the media viewer's two calls to the detours.
fn install_viewer(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   const FAILED: &str = "menu places: media viewer hook failed";
   let menu = match crate::located::VIEWER_MENU.get(ix) {
      Ok(menu) => menu,
      Err(err) => {
         log::warn!("menu places: {err}, no rows on the picture in the media viewer");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute, and the
   // locator checked what each call hands over.
   unsafe {
      let groups = viewer_groups_detour as *const () as usize;
      let whole = viewer_detour as *const () as usize;
      let Some(orig) = crate::hook_call::<GroupsFn>(image, menu.groups, groups, FAILED) else {
         return;
      };
      let _ = VIEWER_GROUPS.set(orig);
      if let Some(orig) = crate::hook_call::<BoxFn>(image, menu.whole, whole, FAILED) {
         let _ = VIEWER_WHOLE.set(orig);
      }
   }
}

/// Whether the menu on the picture in the media viewer takes rows.
pub fn viewer() -> bool {
   VIEWER_WHOLE.get().is_some()
}

/// Points every call at `sites` to `detour`. Without the first none is, so a
/// menu Discord builds in two ways never has rows in only one.
fn hook_sites(image: &Image<'static>, at: usize, sites: &[usize], detour: BoxFn) {
   for &site in sites {
      // SAFETY: runs from `prepare` before Discord threads execute, and the
      // call's target takes the one argument the detour does.
      let Some(orig) = (unsafe {
         crate::hook_call::<BoxFn>(
            image,
            site,
            detour as *const () as usize,
            "menu places: call hook failed",
         )
      }) else {
         return;
      };
      let _ = BOX[at].set(orig);
      LISTS[at].fetch_add(1, Ordering::Relaxed);
   }
}

/// Whether this build draws rows for `target`, one of this module's.
pub fn hooked(target: &str) -> bool {
   let at = |targets: &[&str]| targets.iter().position(|known| *known == target);
   at(&BOXED).is_some_and(|at| BOX[at].get().is_some())
      || at(&RETURNED).is_some_and(|at| BUILD[at].get().is_some())
}

/// The ids of Discord's own rows in `vec`.
fn own_rows(vec: *const RawMenuVec) -> Option<Vec<String>> {
   let syms = MENU_SYMS.get()?;
   if !holds_menu(vec, syms.layout.size) {
      return None;
   }
   Some(ids(
      menu_items(vec, syms.layout.size)?,
      syms.layout.size,
      syms.id_offset?,
   ))
}

/// The ids `items`, `size` bytes each, keep inline at `at`.
fn ids(items: &[u8], size: usize, at: usize) -> Vec<String> {
   items
      .chunks_exact(size)
      .filter_map(|item| {
         let len = usize::from(*item.get(at)?);
         let id = item
            .get(at + 1..at + 1 + len)
            .filter(|_| (1..=INLINE_MAX).contains(&len))?;
         id.iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(byte))
            .then(|| String::from_utf8_lossy(id).into_owned())
      })
      .collect()
}

/// Adds the rows for the menu made of `lists` lists that `opened` describes to
/// `vec`, the next of them. Those whose place none of the lists has go last.
fn add_to_list(vec: *mut RawMenuVec, lists: usize, opened: impl FnOnce() -> Opened) {
   let Some(syms) = MENU_SYMS
      .get()
      .filter(|syms| holds_menu(vec, syms.layout.size))
   else {
      return;
   };
   let menu = MenuRows::Native(syms);
   // Asked only once, as asking again forgets the submenus of the first list.
   let (done, left) = match WAITING.take() {
      Some((done, rows)) => (done + 1, place_surface_rows(menu, vec, rows)),
      None => (1, surface_rows(menu, vec, Some(&opened()))),
   };
   if done < lists {
      WAITING.set(Some((done, left)));
   } else {
      append_surface_rows(menu, vec, &left);
   }
}

/// Adds the rows for the menu `opened` describes to `vec`.
fn add(vec: *mut RawMenuVec, opened: &Opened) {
   let Some(syms) = MENU_SYMS.get() else {
      return;
   };
   if holds_menu(vec, syms.layout.size) {
      let menu = MenuRows::Native(syms);
      let left = surface_rows(menu, vec, Some(opened));
      append_surface_rows(menu, vec, &left);
   }
}

/// Adds which of Discord's own rows `vec` has to `opened`, as some come and go
/// with what the account may do or what the menu is on.
fn with_own_rows(mut opened: Opened, vec: *const RawMenuVec) -> Opened {
   if let Some(own) = own_rows(vec) {
      opened.context.pop();
      let comma = if opened.context.len() > 1 { "," } else { "" };
      let own = serde_json::Value::from(own);
      let _ = write!(opened.context, r#"{comma}"rows":{own}}}"#);
   }
   opened
}

/// Notes the picture the media viewer's menu is built for.
unsafe extern "C" fn viewer_groups_detour(
   out: *mut c_void,
   groups: *mut c_void,
   viewer: *mut c_void,
   url: *const [usize; 3],
) -> *mut c_void {
   let picture = (!url.is_null() && crate::menus::wanted_on("image"))
      .then(|| {
         // SAFETY: the locator checked that the words are the text's.
         unsafe {
            let [_, at, len] = url.read();
            read_text(std::ptr::with_exposed_provenance(at), len)
         }
      })
      .flatten();
   VIEWED.set(picture);
   // SAFETY: forwards every argument to Discord's function.
   unsafe { VIEWER_GROUPS.wait()(out, groups, viewer, url) }
}

unsafe extern "C" fn viewer_detour(vec: *mut RawMenuVec) -> *mut c_void {
   if let Some(url) = VIEWED.take()
      && !vec.is_null()
   {
      let _ = catch_unwind(|| {
         let opened = with_own_rows(viewer_opened(&url), vec);
         with_handler(ON_POPOUT_MENU, || add(vec, &opened));
      });
   }
   // SAFETY: forwards the call's argument.
   unsafe { VIEWER_WHOLE.wait()(vec) }
}

/// The menu on the picture at `url` in the media viewer.
fn viewer_opened(url: &str) -> Opened {
   Opened {
      targets: vec!["image"],
      key:     BuildHasherDefault::<DefaultHasher>::default().hash_one(url),
      context: serde_json::json!({ "src": url, "viewer": true }).to_string(),
   }
}

/// Notes the chat pane a menu is built for.
unsafe extern "C" fn pane_detour(
   out: *mut c_void,
   pane: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   let before = PANE.replace(usize::try_from(pane).unwrap_or_default());
   WAITING.set(None);
   // SAFETY: forwards every argument to Discord's function.
   let out = unsafe { PANE_MENU.wait()(out, pane, a2, a3, s0, s1, s2, s3) };
   PANE.set(before);
   if WAITING.take().is_some_and(|(_, rows)| !rows.is_empty()) {
      static SAID: Once = Once::new();
      SAID.call_once(|| {
         log::warn!("menu places: a menu was built of fewer lists than usual, rows are left out");
      });
   }
   out
}

unsafe extern "C" fn box_detour<const AT: usize>(vec: *mut RawMenuVec) -> *mut c_void {
   if !vec.is_null() && crate::menus::wanted_on(BOXED[AT]) {
      let _ = catch_unwind(|| {
         add_to_list(vec, LISTS[AT].load(Ordering::Relaxed), || {
            let channel = crate::composer::input::pane_channel(PANE.get()).unwrap_or_default();
            let mut opened = opened(BOXED[AT], channel, [("channel_id", channel)]);
            if AT == 0
               && let Some(emoji) = crate::emoji_press::told(channel, None)
               && let Ok(mut context) = serde_json::from_str::<serde_json::Value>(&opened.context)
            {
               context["emoji"] = emoji;
               opened.context = context.to_string();
            }
            with_own_rows(opened, vec)
         });
      });
   }
   // SAFETY: forwards the call's argument.
   unsafe { BOX[AT].wait()(vec) }
}

unsafe extern "C" fn returned_detour<const AT: usize>(
   out: *mut c_void,
   a1: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   // Read first, as the builder may drop what its arguments point at.
   let opened = crate::menus::wanted_on(RETURNED[AT])
      .then(|| {
         match RETURNED[AT] {
            // SAFETY: the locator checked that these are the key's address and
            // length.
            "stream" => unsafe {
               (a2 <= KEY_MAX)
                  .then(|| {
                     read_text(
                        std::ptr::with_exposed_provenance(usize::try_from(a1).ok()?),
                        a2,
                     )
                  })
                  .flatten()
                  .and_then(|key| stream_opened(&key))
            },
            "channel-mention" => {
               (a1 >= MIN_SNOWFLAKE).then(|| opened("channel-mention", a1, [("channel_id", a1)]))
            },
            _ => role_opened((a1 & 1 != 0).then_some(a2 as u64), a3 as u64),
         }
      })
      .flatten();
   // SAFETY: forwards every argument to Discord's builder.
   let returned = unsafe { BUILD[AT].wait()(out, a1, a2, a3, s0, s1, s2, s3) };
   if let Some(opened) = opened {
      let vec = out.cast::<RawMenuVec>();
      // SAFETY: the builder filled its return slot, a `Vec` or, with a
      // capacity none has, `None`.
      if built(unsafe { &*vec }) {
         let _ = catch_unwind(AssertUnwindSafe(|| add(vec, &opened)));
      }
   }
   returned
}

/// Whether a builder returned a menu. One without rows counts, as Discord opens
/// a role's that way for who may not edit it.
const fn built(vec: &RawMenuVec) -> bool {
   vec.cap.cast_signed() >= 0
}

fn opened<const N: usize>(target: &'static str, key: u64, ids: [(&str, u64); N]) -> Opened {
   let context = ids
      .into_iter()
      .filter(|&(_, id)| id != 0)
      .map(|(name, id)| (name.to_owned(), id.to_string().into()))
      .collect::<serde_json::Map<_, _>>();
   Opened {
      targets: vec![target],
      key,
      context: serde_json::Value::Object(context).to_string(),
   }
}

fn role_opened(guild: Option<u64>, role: u64) -> Option<Opened> {
   (role >= MIN_SNOWFLAKE).then(|| {
      opened("role", role, [
         ("role_id", role),
         ("guild_id", guild.unwrap_or_default()),
      ])
   })
}

/// The menu on the stream with `key`, `guild:<server>:<channel>:<user>` or
/// `call:<channel>:<user>`.
fn stream_opened(key: &str) -> Option<Opened> {
   let mut parts = key.split(':');
   let kind = parts.next()?;
   let ids = parts
      .map(|id| id.parse().ok())
      .collect::<Option<Vec<u64>>>()?;
   let (guild, channel, user) = match (kind, ids.as_slice()) {
      ("guild", &[guild, channel, user]) => (guild, channel, user),
      ("call", &[channel, user]) => (0, channel, user),
      _ => return None,
   };
   Some(opened("stream", user, [
      ("user_id", user),
      ("channel_id", channel),
      ("guild_id", guild),
   ]))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_stream_is_read_from_its_key() {
      let context = |key: &str| {
         stream_opened(key).map(|opened| {
            serde_json::from_str::<serde_json::Value>(&opened.context).expect("a JSON object")
         })
      };
      assert_eq!(
         context("guild:1:2:3"),
         Some(serde_json::json!({"user_id": "3", "channel_id": "2", "guild_id": "1"}))
      );
      assert_eq!(
         context("call:2:3"),
         Some(serde_json::json!({"user_id": "3", "channel_id": "2"}))
      );
      assert_eq!(context("guild:1:2"), None);
      assert_eq!(context("call:a:3"), None);
      assert_eq!(context(""), None);
   }

   #[test]
   fn the_viewer_says_its_picture() {
      let opened = viewer_opened("https://example.com/a \"b\".png");
      assert_eq!(opened.targets, ["image"]);
      assert_eq!(
         serde_json::from_str::<serde_json::Value>(&opened.context).ok(),
         Some(serde_json::json!({"src": "https://example.com/a \"b\".png", "viewer": true}))
      );
      assert_ne!(opened.key, viewer_opened("https://example.com/b.png").key);
   }

   #[test]
   fn ids_are_read_out_of_the_rows() {
      let mut items = [0_u8; 96];
      items[4..10].copy_from_slice(b"\x05paste");
      items[36] = 40;
      items[68..72].copy_from_slice(b"\x03A b");
      assert_eq!(ids(&items, 32, 4), ["paste"]);
   }

   #[test]
   fn a_menu_without_rows_is_still_one() {
      assert!(built(&RawMenuVec::empty(8)));
      let none = RawMenuVec {
         cap: usize::MAX,
         ..RawMenuVec::empty(8)
      };
      assert!(!built(&none));
   }

   #[test]
   fn a_role_needs_its_id() {
      assert!(role_opened(None, 0).is_none());
      let opened = role_opened(Some(MIN_SNOWFLAKE), MIN_SNOWFLAKE).expect("a role");
      assert!(opened.context.contains("guild_id"));
   }
}
