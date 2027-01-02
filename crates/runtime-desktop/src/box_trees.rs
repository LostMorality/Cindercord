//! Trees of a plugin's own nodes drawn in boxes of Discord's the client gives
//! a name, and the `box` listener that says which of those are on screen.
//!
//! As the box's layout begins it gets the tree among its children, in their
//! place or after it, and it is taken off by closing the page the tree is.

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   ffi::c_void,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   BoxPlace,
   BoxSide,
   PageEvent,
   PageNode,
   SurfaceError,
   SurfaceListener,
   UiRefusal,
};

use crate::{
   gpui::{
      self,
      RawAnyElement,
      gpui_px,
   },
   modal,
   surfaces,
};

/// The listener that hears of boxes laid out.
pub const KIND: &str = "box";
/// Boxes a listener was last told of, which it isn't told of again.
const MOST_TOLD: usize = 256;

static WANTED: AtomicBool = AtomicBool::new(false);
static BESIDE: AtomicBool = AtomicBool::new(false);
static ABOVE: AtomicBool = AtomicBool::new(false);
#[cfg(x86_desktop)]
static HELD: AtomicBool = AtomicBool::new(false);
/// What held the row of the box with each name when it was last laid out.
#[cfg(x86_desktop)]
static HOLDERS: LazyLock<Mutex<HashMap<String, Shape>>> = LazyLock::new(Mutex::default);
static TREES: LazyLock<RwLock<Trees>> = LazyLock::new(RwLock::default);
static HEARS: RwLock<Vec<Arc<Hears>>> = RwLock::new(Vec::new());

/// What a `Div` is known by before it lays out its children: the names it is
/// under and the kinds of the elements it holds. Discord makes a new one for
/// each frame.
#[cfg(x86_desktop)]
type Shape = u64;

#[cfg(x86_desktop)]
thread_local! {
   /// The `Div`s whose layout is under way, outermost first.
   static AROUND: std::cell::RefCell<Vec<Shape>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct Tree {
   page:     u64,
   place:    BoxPlace,
   ids:      Option<Vec<u64>>,
   without:  Vec<u64>,
   root:     Mutex<Arc<PageNode>>,
   on_event: Arc<dyn Fn(PageEvent) + Send + Sync>,
}

#[derive(Default)]
struct Trees {
   /// Those in the box with one name.
   named:    HashMap<String, Vec<Arc<Tree>>>,
   /// Those in every box whose name starts alike.
   families: Vec<Arc<Tree>>,
}

impl Trees {
   fn is_empty(&self) -> bool {
      self.named.is_empty() && self.families.is_empty()
   }

   fn all(&self) -> impl Iterator<Item = &Arc<Tree>> {
      self.named.values().flatten().chain(&self.families)
   }

   fn on(&self, name: &str) -> impl Iterator<Item = &Arc<Tree>> {
      let families = self
         .families
         .iter()
         .filter(|tree| crate::pins::is(&tree.place.on, name));
      self.named.get(name).into_iter().flatten().chain(families)
   }

   fn add(&mut self, tree: Arc<Tree>) {
      if tree.place.on.ends_with('*') {
         self.families.push(tree);
      } else {
         self.named.entry(tree.place.on.clone()).or_default().push(tree);
      }
   }

   fn remove(&mut self, page: u64) -> bool {
      let before = self.all().count();
      self.families.retain(|tree| tree.page != page);
      self.named.retain(|_, trees| {
         trees.retain(|tree| tree.page != page);
         !trees.is_empty()
      });
      self.all().count() != before
   }
}

impl Tree {
   /// Whether it goes in the box with `names`, from the outermost box around
   /// it to its own, and `ids` beside them.
   fn fits(&self, names: &[&str], ids: &[u64]) -> bool {
      let Some(names) = crate::pins::within(&self.place.on, self.place.under.as_deref(), names)
      else {
         return false;
      };
      let known = |id: &u64| ids.contains(id) || names.iter().any(|name| crate::pins::written(name).any(|written| written == *id));
      self.ids.as_ref().is_none_or(|ids| ids.iter().any(known)) && !self.without.iter().any(known)
   }

   /// Its nodes, with the room around them its place asks for.
   ///
   /// # Safety
   /// `window` and `app` are live and drawing.
   unsafe fn draw(&self, window: *mut c_void, app: *mut c_void) -> Option<RawAnyElement> {
      let root = Arc::clone(&self.root.lock().unwrap_or_else(PoisonError::into_inner));
      modal::begin_panel_actions(self.page);
      // SAFETY: forwarded from the caller.
      let drawn = unsafe { modal::draw_box_nodes(&root, self.page, &self.on_event, window, app) }?;
      gpui::with_app(app, || {
         let mut around = gpui::v_stack(0.0)?;
         gpui::style_div(&mut around, |s| {
            let [top, left] = self.place.margin;
            if top != 0.0 {
               s.length(s.at.margin[0], gpui_px(top));
            }
            if left != 0.0 {
               s.length(s.at.margin[3], gpui_px(left));
            }
            s.length(s.at.min_size[0], gpui_px(0.0));
            if self.place.wrap {
               s.length(s.at.size[0], gpui::W_FULL);
               s.float(s.at.flex_shrink, 0.0);
            }
         });
         modal::swallow_presses(&mut around);
         gpui::div_any(gpui::push_div(around, drawn))
      })
   }
}

fn changed(trees: &Trees) {
   let on = |side| trees.all().any(|tree| tree.place.side == side);
   BESIDE.store(on(BoxSide::After), Ordering::Release);
   ABOVE.store(on(BoxSide::Above), Ordering::Release);
   let hears = HEARS.read().unwrap_or_else(PoisonError::into_inner);
   #[cfg(x86_desktop)]
   {
      let held = hears
         .iter()
         .any(|hears| crate::bodies::is_held(&hears.which.on))
         || trees
            .all()
            .any(|tree| crate::bodies::is_held(&tree.place.on));
      HELD.store(held, Ordering::Release);
   }
   let wanted = !hears.is_empty() || !trees.is_empty();
   drop(hears);
   if WANTED.swap(wanted, Ordering::AcqRel) != wanted {
      // The hook that lays them out goes in, and out, at the next flush.
      crate::mana_theme::request_apply();
   }
   crate::accessories::invalidate_discord_windows();
}

/// Whether any tree is in a box, or a plugin hears of them.
pub fn wanted() -> bool {
   WANTED.load(Ordering::Acquire)
}

/// Whether boxes that are no `Div`s of their own are among those.
#[cfg(x86_desktop)]
pub fn in_held() -> bool {
   HELD.load(Ordering::Acquire)
}

/// Whether a tree is in the box `name`, or a plugin hears of it.
#[cfg(x86_desktop)]
pub fn goes_by(name: &str) -> bool {
   HEARS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .any(|hears| crate::pins::is(&hears.which.on, name))
      || TREES
         .read()
         .unwrap_or_else(PoisonError::into_inner)
         .on(name)
         .next()
         .is_some()
}

/// Whether a tree takes the place of what is in the box with `names`, as
/// [`Tree::fits`] takes them and `ids`.
#[cfg(all(windows, x86_desktop))]
pub fn replaces(names: &[&str], ids: &[u64]) -> bool {
   names.last().is_some_and(|name| {
      TREES
         .read()
         .unwrap_or_else(PoisonError::into_inner)
         .on(name)
         .any(|tree| tree.place.side == BoxSide::Replace && tree.fits(names, ids))
   })
}

/// Whether a tree goes after a box rather than in it.
#[cfg(x86_desktop)]
pub fn beside() -> bool {
   BESIDE.load(Ordering::Acquire)
}

/// Whether a tree goes over the row a box is in.
#[cfg(x86_desktop)]
pub fn above() -> bool {
   ABOVE.load(Ordering::Acquire)
}

/// Whether nodes can be drawn in Discord's boxes.
pub fn ready() -> bool {
   crate::elements::supported() && gpui::layout().is_some() && modal::draws_nodes()
}

/// Whether any tree is in a box, whose nodes then take presses.
pub fn any() -> bool {
   !TREES
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .is_empty()
}

/// The open trees' pages.
pub fn pages() -> Vec<u64> {
   let trees = TREES.read().unwrap_or_else(PoisonError::into_inner);
   trees.all().map(|tree| tree.page).collect()
}

/// Draws `root` where `place` says until [`close`] takes `page` off.
pub fn mount(page: u64, place: &BoxPlace, root: &PageNode) -> Result<(), UiRefusal> {
   if !ready() || (place.side.is_outside() && !cfg!(x86_desktop)) {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   let numbers = |ids: &[String]| ids.iter().filter_map(|id| id.parse().ok()).collect::<Vec<u64>>();
   let tree = Tree {
      page,
      ids: place.ids.as_deref().map(numbers),
      without: numbers(&place.without),
      place: place.clone(),
      root: Mutex::new(Arc::new(root.clone())),
      on_event: Arc::new(move |event| phoenix_runtime::wasm_page_event(page, event)),
   };
   let mut trees = TREES.write().unwrap_or_else(PoisonError::into_inner);
   trees.add(Arc::new(tree));
   changed(&trees);
   drop(trees);
   Ok(())
}

/// Swaps the nodes of `page`, if it is in a box.
pub fn update(page: u64, root: &PageNode) -> bool {
   let trees = TREES.read().unwrap_or_else(PoisonError::into_inner);
   let Some(tree) = trees.all().find(|tree| tree.page == page) else {
      return false;
   };
   *tree.root.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(root.clone());
   drop(trees);
   crate::accessories::invalidate_discord_windows();
   true
}

/// Takes `page` off, if it is in a box.
pub fn close(page: u64) -> bool {
   let mut trees = TREES.write().unwrap_or_else(PoisonError::into_inner);
   if !trees.remove(page) {
      return false;
   }
   changed(&trees);
   drop(trees);
   modal::forget_panel_actions(page);
   modal::reveal::forget(page);
   modal::recycle_page_later(None, &[page]);
   true
}

/// What a listener asks to hear of.
#[derive(Debug, serde::Deserialize)]
struct Which {
   on:    String,
   #[serde(default)]
   under: Option<String>,
}

struct Hears {
   listener: SurfaceListener,
   which:    Which,
   told:     Mutex<VecDeque<String>>,
}

impl Hears {
   /// Whether `payload` is news, which it then no longer is.
   fn is_news(&self, payload: &str) -> bool {
      let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
      let known = told.iter().position(|told| told == payload);
      if let Some(at) = known {
         // Most often the same few are laid out, which stay near the end.
         if at + 1 < told.len()
            && let Some(again) = told.remove(at)
         {
            told.push_back(again);
         }
         return false;
      }
      if told.len() >= MOST_TOLD {
         told.pop_front();
      }
      told.push_back(payload.to_owned());
      true
   }
}

pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if !ready() {
      return Err(surfaces::unhooked(listener.area, KIND));
   }
   let which =
      serde_json::from_str::<Which>(&listener.options).map_err(|_| SurfaceError::Invalid)?;
   if !crate::pins::narrow(&which.on) || !which.under.as_deref().is_none_or(crate::pins::narrow) {
      return Err(SurfaceError::Invalid);
   }
   HEARS
      .write()
      .unwrap_or_else(PoisonError::into_inner)
      .push(Arc::new(Hears {
         listener: listener.clone(),
         which,
         told: Mutex::default(),
      }));
   changed(&TREES.read().unwrap_or_else(PoisonError::into_inner));
   Ok(())
}

pub fn unlistened(listener: &SurfaceListener) {
   let mut hears = HEARS.write().unwrap_or_else(PoisonError::into_inner);
   let before = hears.len();
   hears.retain(|hears| hears.listener.id != listener.id);
   let gone = hears.len() != before;
   drop(hears);
   if gone {
      changed(&TREES.read().unwrap_or_else(PoisonError::into_inner));
   }
}

/// Puts the trees for the box `name` in it, and tells who hears of it.
///
/// # Safety
/// `div` is the live `Div` named `name` whose layout begins in `window`, on
/// the UI thread. `above` answers the names of the boxes it is in and its own,
/// outermost first, and `ids` the ids beside those names.
pub unsafe fn lay_out<'a>(
   name: &[u8],
   div: *mut u8,
   window: usize,
   above: impl Fn() -> Vec<&'a [u8]>,
   ids: impl Fn() -> Vec<u64>,
) {
   let Ok(name) = std::str::from_utf8(name) else {
      return;
   };
   let trees = TREES
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .on(name)
      .filter(|tree| !tree.place.side.is_outside())
      .cloned()
      .collect::<Vec<_>>();
   let hears = HEARS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|hears| crate::pins::is(&hears.which.on, name))
      .cloned()
      .collect::<Vec<_>>();
   if trees.is_empty() && hears.is_empty() {
      return;
   }
   let above = above();
   let names = above
      .iter()
      .filter_map(|name| std::str::from_utf8(name).ok())
      .collect::<Vec<_>>();
   #[cfg_attr(
      not(all(windows, x86_desktop)),
      expect(unused_mut, reason = "only the forwarded footer adds one")
   )]
   let mut ids = ids();
   #[cfg(all(windows, x86_desktop))]
   if let [.., around, crate::forward_footer::NAME] = names[..]
      && let Some(message) = crate::forward_footer::message_in(around)
      && !ids.contains(&message)
   {
      ids.push(message);
   }
   for hears in hears {
      let Some(names) = crate::pins::within(&hears.which.on, hears.which.under.as_deref(), &names)
      else {
         continue;
      };
      let known = names
         .iter()
         .flat_map(|name| crate::pins::written(name))
         .chain(ids.iter().copied())
         .map(|id| id.to_string())
         .collect::<Vec<_>>();
      let payload = serde_json::json!({ "names": names, "ids": known }).to_string();
      if hears.is_news(&payload) {
         surfaces::fire_event(&hears.listener, &payload);
      }
   }
   let app = gpui::known_app();
   if app.is_null() || window == 0 {
      return;
   }
   let window = std::ptr::with_exposed_provenance_mut::<c_void>(window);
   let (mut before, mut after) = (Vec::new(), Vec::new());
   let (mut instead, mut wrap, mut tall) = (false, false, None);
   for tree in trees.iter().filter(|tree| tree.fits(&names, &ids)) {
      // SAFETY: Discord's live window and the app it draws with.
      let Some(drawn) = (unsafe { tree.draw(window, app) }) else {
         continue;
      };
      instead |= tree.place.side == BoxSide::Replace;
      wrap |= tree.place.wrap;
      tall = tree.place.max_height.or(tall);
      if tree.place.side == BoxSide::Start {
         before.push(drawn);
      } else {
         after.push(drawn);
      }
   }
   if before.is_empty() && after.is_empty() {
      return;
   }
   // SAFETY: the caller's live `Div`, before it reads its style and children.
   unsafe {
      gpui::restyle(div, |s| {
         if wrap {
            s.set(s.at.flex_wrap, modal::FLEX_WRAP);
         }
         if let Some(tall) = tall {
            s.length(s.at.max_size[1], gpui_px(tall));
            s.set(s.at.overflow_y, modal::OVERFLOW_SCROLL);
         }
         if instead {
            s.lengths(&s.at.padding, gpui_px(0.0));
            s.solid_background([0.0; 4]);
         }
      });
      if instead {
         crate::elements::unhover(div);
      }
      crate::views::fill(div, before, after, instead);
   }
}

/// Puts the trees that go after one of `div`'s own children there.
///
/// # Safety
/// `div` is the live `Div` whose layout begins in `window`, on the UI thread,
/// `child` reads the name of the `Div` it is given, and `above` and `ids` are
/// as for [`lay_out`], down to `div`.
#[cfg(x86_desktop)]
pub unsafe fn lay_out_beside<'a>(
   div: *mut u8,
   window: usize,
   child: impl Fn(*mut u8) -> Option<Vec<u8>>,
   above: impl Fn() -> Vec<&'a [u8]>,
   ids: impl Fn() -> Vec<u64>,
) {
   // SAFETY: the caller's live `Div`.
   let Some(children) = (unsafe { crate::views::children(div) }) else {
      return;
   };
   let named = children
      .iter()
      .enumerate()
      .filter_map(|(at, held)| {
         // SAFETY: a live child of the caller's.
         let name = child(unsafe { crate::views::named_div(held) }?)?;
         Some((at, String::from_utf8(name).ok()?))
      })
      .collect::<Vec<_>>();
   let trees = TREES.read().unwrap_or_else(PoisonError::into_inner);
   let found = named
      .iter()
      .flat_map(|(at, name)| {
         let trees = trees.on(name).filter(|tree| tree.place.side == BoxSide::After);
         trees.map(move |tree| (*at, name.as_str(), Arc::clone(tree)))
      })
      .collect::<Vec<_>>();
   drop(trees);
   let app = gpui::known_app();
   if found.is_empty() || app.is_null() || window == 0 {
      return;
   }
   let above = above();
   let boxes = above
      .iter()
      .filter_map(|name| std::str::from_utf8(name).ok())
      .collect::<Vec<_>>();
   let ids = ids();
   let window = std::ptr::with_exposed_provenance_mut::<c_void>(window);
   for (added, (at, name, tree)) in found
      .into_iter()
      .filter(|(_, name, tree)| {
         let path = boxes.iter().copied().chain([*name]).collect::<Vec<_>>();
         tree.fits(&path, &ids)
      })
      .enumerate()
   {
      let _ = name;
      // SAFETY: Discord's live window and the app it draws with, then the
      // caller's `Div` before it reads its children.
      unsafe {
         if let Some(drawn) = tree.draw(window, app) {
            crate::views::insert(div, at + 1 + added, drawn);
         }
      }
   }
}

/// Puts the trees that go over the row at the foot of `div` there, and finds
/// out from a box in such a row what holds it, for the next frame. Has
/// [`leave`] called when the layout of `div` ends.
///
/// The row is built by an element that says nothing of what it holds before
/// its own layout, by when `div` is reading its children.
///
/// # Safety
/// As for [`lay_out_beside`], before anything else is put in `div`. `name` is
/// its own name.
#[cfg(x86_desktop)]
pub unsafe fn lay_out_around<'a>(
   name: Option<&[u8]>,
   div: *mut u8,
   window: usize,
   above: impl Fn() -> Vec<&'a [u8]>,
   ids: impl Fn() -> Vec<u64>,
) {
   use std::hash::{
      DefaultHasher,
      Hash as _,
      Hasher as _,
   };
   let path = above();
   // SAFETY: the caller's live `Div`.
   let children = unsafe { crate::views::children(div) }.unwrap_or_default();
   let count = children.len();
   let mut hasher = DefaultHasher::new();
   path.hash(&mut hasher);
   for child in children {
      crate::views::words(child)[2].hash(&mut hasher);
   }
   let shape = hasher.finish();
   // The row's own box is between the box and what holds the row.
   let holder = AROUND.with_borrow_mut(|around| {
      around.push(shape);
      around.iter().rev().nth(2).copied()
   });
   let trees = TREES
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .all()
      .filter(|tree| tree.place.side == BoxSide::Above)
      .cloned()
      .collect::<Vec<_>>();
   let name = name.and_then(|name| std::str::from_utf8(name).ok());
   if let (Some(name), Some(holder)) = (name, holder) {
      let names = path
         .iter()
         .filter_map(|name| std::str::from_utf8(name).ok())
         .collect::<Vec<_>>();
      let ids = ids();
      for tree in trees
         .iter()
         .filter(|tree| crate::pins::is(&tree.place.on, name) && tree.fits(&names, &ids))
      {
         let known = HOLDERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(tree.place.on.clone(), holder);
         if known != Some(holder) {
            crate::accessories::invalidate_discord_windows();
         }
      }
   }
   let app = gpui::known_app();
   if app.is_null() || window == 0 {
      return;
   }
   let here = |tree: &&Arc<Tree>| {
      let holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
      holders.get(&tree.place.on) == Some(&shape)
   };
   let window = std::ptr::with_exposed_provenance_mut::<c_void>(window);
   for (added, tree) in trees.iter().filter(here).enumerate() {
      // SAFETY: Discord's live window and the app it draws with, then the
      // caller's `Div` before it reads its children.
      unsafe {
         if let Some(drawn) = tree.draw(window, app) {
            let row = count.saturating_sub(1 + usize::from(tree.place.below));
            crate::views::insert(div, row + added, drawn);
         }
      }
   }
}

/// The layout of the last `Div` given to [`lay_out_around`] ended.
#[cfg(x86_desktop)]
pub fn leave() {
   let _ = AROUND.try_with(|around| around.try_borrow_mut().map(|mut around| around.pop()));
}

#[cfg(test)]
mod tests {
   use super::*;

   fn tree(on: &str, under: Option<&str>, ids: Option<Vec<u64>>, without: Vec<u64>) -> Tree {
      Tree {
         page: 1,
         place: BoxPlace {
            on: on.to_owned(),
            under: under.map(str::to_owned),
            ..BoxPlace::default()
         },
         ids,
         without,
         root: Mutex::new(Arc::new(PageNode {
            key:      0,
            kind:     phoenix_runtime::PageKind::Divider,
            children: Vec::new(),
            extras:   phoenix_runtime::NodeExtras::NONE,
         })),
         on_event: Arc::new(|_| {}),
      }
   }

   #[test]
   fn a_tree_goes_by_the_names_and_ids_of_its_box() {
      let card = tree("file-card-*", None, Some(vec![22]), Vec::new());
      assert!(card.fits(&["msg", "file-card-11-22"], &[]));
      assert!(!card.fits(&["msg", "file-card-11-23"], &[]));
      assert!(!card.fits(&["file-card-11-22", "name"], &[]));
      let footer = tree("forward-footer", Some("chat-*"), Some(vec![7]), vec![9]);
      assert!(footer.fits(&["chat-rows", "forward-footer"], &[7]));
      assert!(!footer.fits(&["forward-footer"], &[7]));
      assert!(!footer.fits(&["chat-rows", "forward-footer"], &[7, 9]));
   }

   #[test]
   fn trees_are_found_by_name_and_family() {
      let mut trees = Trees::default();
      assert!(trees.is_empty());
      trees.add(Arc::new(tree("forward-footer", None, None, Vec::new())));
      trees.add(Arc::new(Tree {
         page: 2,
         ..tree("file-card-*", None, None, Vec::new())
      }));
      let pages = |trees: &Trees, name: &str| trees.on(name).map(|tree| tree.page).collect::<Vec<_>>();
      assert_eq!(pages(&trees, "forward-footer"), [1]);
      assert_eq!(pages(&trees, "file-card-1-2"), [2]);
      assert!(trees.remove(1) && !trees.remove(1));
      assert!(!trees.is_empty() && trees.remove(2) && trees.is_empty());
      assert_eq!(pages(&trees, "forward-footer"), [0; 0]);
   }

   #[test]
   fn a_box_is_told_of_until_many_others_were() {
      let hears = Hears {
         listener: SurfaceListener {
            id:      1,
            owner:   phoenix_runtime::SurfaceOwner::Wasm,
            plugin:  "a".to_owned(),
            area:    phoenix_runtime::Surface::Decorations,
            kind:    KIND.to_owned(),
            options: String::new(),
         },
         which:    serde_json::from_str(r#"{"on":"file-card-*"}"#).unwrap(),
         told:     Mutex::default(),
      };
      assert!(hears.is_news("one") && !hears.is_news("one"));
      for other in 0..MOST_TOLD {
         assert!(hears.is_news(&other.to_string()));
      }
      assert!(hears.is_news("one"));
   }
}
