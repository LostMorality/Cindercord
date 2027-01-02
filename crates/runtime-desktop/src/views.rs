//! `phoenix.ui.patchView`: plugin rows drawn around a GPUI view Discord
//! renders, found by its Rust type name ([`phoenix_sigs::locate::views`]).
//!
//! Each view renders through a cached-view closure whose entry writes the
//! finished `AnyElement` to its return slot. The entries a patch names are
//! hooked on first use, one detour each from a fixed pool, and the detour
//! wraps the element the original wrote: `[before, view, after]` in a column.

use std::{
   cell::RefCell,
   collections::HashMap,
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_sigs::locate::views::ViewEntry;

use crate::gpui::{
   self,
   Piece,
   RawAnyElement,
   RawDiv,
   SharedString,
};

type RenderFn = unsafe extern "C" fn(*mut RawAnyElement, usize, usize, usize) -> *mut RawAnyElement;

/// One plugin's rows around the views a name matched.
struct Patch {
   id:      u64,
   plugin:  String,
   entries: Vec<usize>,
   before:  Vec<Piece>,
   after:   Vec<Piece>,
   hidden:  bool,
}

/// What a plugin draws around a view.
pub struct Spec {
   pub before: Vec<Piece>,
   pub after:  Vec<Piece>,
   pub hidden: bool,
}

static FOUND: OnceLock<Vec<ViewEntry>> = OnceLock::new();
static PATCHES: Mutex<Vec<Patch>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The views of this build, from `prepare`.
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::VIEWS.get(ix) {
      Ok(found) => {
         log::info!("views: {} named render entries", found.entries.len());
         let _ = FOUND.set(found.entries);
      },
      Err(err) => log::warn!("views: {err}, phoenix.ui.patchView stays off"),
   }
}

/// The render entries of the views `name` names: a full type path, or the
/// path's last segments when they name one type.
fn entries(name: &str) -> Result<Vec<usize>, String> {
   let found = FOUND.get().ok_or("views were not located on this build")?;
   let exact = found
      .iter()
      .filter(|entry| entry.name == name)
      .collect::<Vec<_>>();
   let matched = if exact.is_empty() {
      let suffix = format!("::{name}");
      found
         .iter()
         .filter(|entry| entry.name.ends_with(&suffix))
         .collect::<Vec<_>>()
   } else {
      exact
   };
   let mut types = matched
      .iter()
      .map(|entry| entry.name.as_str())
      .collect::<Vec<_>>();
   types.sort_unstable();
   types.dedup();
   match types.as_slice() {
      [] => Err(format!("no view named {name}")),
      [_] => Ok(matched.iter().map(|entry| entry.render).collect()),
      several => {
         Err(format!(
            "{name} names {} views: {}",
            several.len(),
            several.join(", ")
         ))
      },
   }
}

/// Draws `spec` around the views `name` names and returns the patch's id.
pub fn add(plugin: &str, name: &str, spec: Spec) -> Result<u64, String> {
   let entries = entries(name)?;
   for &entry in &entries {
      hook(entry)?;
   }
   let id = NEXT.fetch_add(1, Ordering::Relaxed);
   let affected = entries.clone();
   PATCHES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(Patch {
         id,
         plugin: plugin.to_owned(),
         entries,
         before: spec.before,
         after: spec.after,
         hidden: spec.hidden,
      });
   invalidate(&affected);
   Ok(id)
}

/// Replaces patch `id`'s rows.
pub fn update(id: u64, spec: Spec) {
   let mut patches = PATCHES.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(patch) = patches.iter_mut().find(|patch| patch.id == id) {
      patch.before = spec.before;
      patch.after = spec.after;
      patch.hidden = spec.hidden;
      let affected = patch.entries.clone();
      drop(patches);
      invalidate(&affected);
   }
}

/// Removes patch `id`, or every patch of `plugin`. The hooks stay, drawing
/// nothing.
pub fn remove(id: Option<u64>, plugin: &str) {
   let mut patches = PATCHES.lock().unwrap_or_else(PoisonError::into_inner);
   let mut affected = Vec::new();
   patches.retain(|patch| {
      let remove = id.map_or_else(|| patch.plugin == plugin, |id| patch.id == id);
      if remove {
         affected.extend_from_slice(&patch.entries);
      }
      !remove
   });
   drop(patches);
   if !affected.is_empty() {
      affected.sort_unstable();
      affected.dedup();
      invalidate(&affected);
   }
}

fn invalidate(entries: &[usize]) {
   #[cfg(any(x86_desktop, target_os = "macos"))]
   for &entry in entries {
      crate::redraw::invalidate_or_fallback(&[crate::redraw::Target::View(entry)]);
   }
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   {
      let _ = entries;
      crate::modal::force_redraw();
   }
}

/// Each hooked entry's slot in [`DETOURS`]: the entry, and its original.
/// ponytail: a fixed pool, so at most `DETOURS.len()` distinct views; grow the
/// list if plugins hit it.
static SLOTS: [(AtomicUsize, AtomicUsize); DETOURS.len()] =
   [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; DETOURS.len()];
static HOOKING: Mutex<()> = Mutex::new(());

macro_rules! detours {
   ($($slot:literal)*) => {
      const DETOURS: [RenderFn; [$($slot),*].len()] = [$(detour::<$slot>),*];
   };
}
detours!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31);

/// Hooks render entry `entry`, once. A hook goes in while Discord runs, as
/// `phoenix.native.hook` does.
fn hook(entry: usize) -> Result<(), String> {
   let _held = HOOKING.lock().unwrap_or_else(PoisonError::into_inner);
   if SLOTS
      .iter()
      .any(|(hooked, _)| hooked.load(Ordering::Acquire) == entry)
   {
      return Ok(());
   }
   let slot = SLOTS
      .iter()
      .position(|(hooked, _)| hooked.load(Ordering::Acquire) == 0)
      .ok_or("every view hook is taken")?;
   let image = &phoenix_runtime::state()
      .ok_or("Cindercord has not started")?
      .image;
   // SAFETY: `entry` is a render entry `sigs` decoded, with `RenderFn`'s
   // signature, and the detour forwards every argument to the original.
   let orig = unsafe { image.hook_entry(entry, DETOURS[slot] as usize) }
      .map_err(|err| format!("hooking {entry:#x}: {err}"))?;
   SLOTS[slot].1.store(orig, Ordering::Release);
   SLOTS[slot].0.store(entry, Ordering::Release);
   Ok(())
}

unsafe extern "C" fn detour<const SLOT: usize>(
   out: *mut RawAnyElement,
   closure: usize,
   window: usize,
   cx: usize,
) -> *mut RawAnyElement {
   let (entry, orig) = &SLOTS[SLOT];
   // SAFETY: the hook stored the original before routing calls here, and it
   // takes the render's arguments unchanged.
   let ret = unsafe {
      std::mem::transmute::<usize, RenderFn>(orig.load(Ordering::Acquire))(out, closure, window, cx)
   };
   let entry = entry.load(Ordering::Acquire);
   #[cfg(any(x86_desktop, target_os = "macos"))]
   if entry != 0 {
      // SAFETY: the cached-view closure receives the live Window on GPUI's UI thread.
      unsafe {
         crate::redraw::capture(
            crate::redraw::Target::View(entry),
            ptr::with_exposed_provenance_mut(window),
         );
      }
   }
   let _ = panic::catch_unwind(AssertUnwindSafe(|| wrap(entry, out)));
   ret
}

/// Draws the rows of render entry `entry`'s patches into the element it wrote
/// to `out`: into the view's own root when that is a `Div`, which keeps its
/// place and size, else around it in a column.
fn wrap(entry: usize, out: *mut RawAnyElement) {
   let (mut before, mut after, mut hidden, mut any) = (Vec::new(), Vec::new(), false, false);
   for patch in PATCHES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|patch| patch.entries.contains(&entry))
   {
      before.extend(patch.before.iter().cloned());
      after.extend(patch.after.iter().cloned());
      hidden |= patch.hidden;
      any = true;
   }
   if !any {
      return;
   }
   let (Some(before), Some(after)) = (row(&before), row(&after)) else {
      return;
   };
   // SAFETY: `out` holds the element the render entry just wrote.
   if let Some(root) = unsafe { root_div(out) } {
      // SAFETY: `root` is the live `Div` behind that element.
      unsafe { fill(root, before, after, hidden) };
      return;
   }
   let Some(mut column) = gpui::v_stack(0.0) else {
      return;
   };
   for mut row in before {
      gpui::push_any(&mut column, &mut row);
   }
   // SAFETY: the original wrote a whole `AnyElement` to `out`, which moves
   // into the column and comes back as the column's element.
   let mut view = unsafe { ptr::read(out) };
   if hidden {
      view = hide(view);
   }
   if !gpui::push_any(&mut column, &mut view) {
      // SAFETY: the view was not moved; it goes back where it came from.
      unsafe { ptr::write(out, view) };
      return;
   }
   for mut row in after {
      gpui::push_any(&mut column, &mut row);
   }
   gpui::write_any(column, out);
}

/// `pieces` as a row element, none for no pieces, `None` when a row cannot be
/// built.
pub fn row(pieces: &[Piece]) -> Option<Vec<RawAnyElement>> {
   if pieces.is_empty() {
      return Some(Vec::new());
   }
   let mut row = gpui::h_row(4.0, false)?;
   if !gpui::append_pieces((&raw mut row).cast(), pieces, None) {
      return None;
   }
   Some(vec![gpui::div_any(row)?])
}

/// `element` inside a `display: none` holder, so it lays out at no size.
pub fn hide(mut element: RawAnyElement) -> RawAnyElement {
   let Some(mut holder) = gpui::raw_div() else {
      return element;
   };
   gpui::style_div(&mut holder, |s| s.set(s.at.display, gpui::DISPLAY_NONE));
   if !gpui::push_any(&mut holder, &mut element) {
      return element;
   }
   gpui::div_any(holder).unwrap_or(element)
}

/// What a `Div` element looks like: its element vtable, and where the `Div`
/// sits in the arena allocation the element points at. Read off a `Div` built
/// here, by where its `Interactivity` box lands.
fn div_shape() -> Option<(usize, usize)> {
   static SHAPE: OnceLock<Option<(usize, usize)>> = OnceLock::new();
   *SHAPE.get_or_init(|| {
      let layout = gpui::layout()?;
      let mut div = gpui::raw_div()?;
      // SAFETY: a `RawDiv` holds its `Box<Interactivity>` at the decoded
      // offset.
      let boxed = unsafe {
         div.as_mut_ptr()
            .add(layout.div.interactivity)
            .cast::<usize>()
            .read_unaligned()
      };
      let element = gpui::div_any(div)?;
      let [_, data, vtable, _] = words(&element);
      // SAFETY: `data` is the element's live arena allocation, which holds the
      // moved `Div` within a few of its own sizes.
      let at = (0..layout.div.size * 4 / 8).find(|word| unsafe {
         ptr::with_exposed_provenance::<usize>(data)
            .add(*word)
            .read_unaligned()
            == boxed
      })?;
      Some((vtable, (at * 8).checked_sub(layout.div.interactivity)?))
   })
}

/// What a `SharedString` element looks like: its element vtable, and where
/// the string sits in the arena allocation the element points at.
fn text_shape() -> Option<(usize, usize)> {
   const PROBE: &str = "cindercord letters";
   static SHAPE: OnceLock<Option<(usize, usize)>> = OnceLock::new();
   *SHAPE.get_or_init(|| {
      let probe = SharedString::from_static(PROBE);
      let element = gpui::shared_to_any(SharedString::from_static(PROBE))?;
      let [_, data, vtable, _] = words(&element);
      let want = [probe.ptr.addr(), probe.len];
      // SAFETY: `data` is the element's live arena allocation, which holds the
      // moved string at its start, past a few words of the element's own.
      let at = (0..16).find(|word| unsafe {
         ptr::with_exposed_provenance::<usize>(data)
            .add(*word)
            .cast::<[usize; 2]>()
            .read_unaligned()
            == want
      })?;
      Some((
         vtable,
         (at * 8).checked_sub(std::mem::offset_of!(SharedString, ptr))?,
      ))
   })
}

/// Swaps each plain text among the children of the `Div` at `div` for what
/// `with` makes of it, in a `Div` that `made` sees. A text one of Discord's
/// own components holds counts, up to the next `Div`, with an ID or without.
/// How many were swapped.
///
/// # Safety
///
/// `div` is a live `Div` no one else touches during the call.
pub unsafe fn swap_text(
   div: *mut u8,
   with: &dyn Fn(&str) -> Option<RawAnyElement>,
   made: &dyn Fn(&mut gpui::RawDiv),
) -> usize {
   let (Some(layout), Some((text, offset)), Some((div_vtable, _))) =
      (gpui::layout(), text_shape(), div_shape())
   else {
      return 0;
   };
   let swap = Swap {
      text,
      offset,
      div: div_vtable,
      with,
      made,
   };
   // SAFETY: the caller's guarantee, at the decoded children offset.
   swap.among(unsafe { items(div.add(layout.div.children)) }, 0)
}

/// What [`swap_text`] looks for, and what it does with it.
struct Swap<'a> {
   text:   usize,
   offset: usize,
   div:    usize,
   with:   &'a dyn Fn(&str) -> Option<RawAnyElement>,
   made:   &'a dyn Fn(&mut gpui::RawDiv),
}

impl Swap<'_> {
   /// Components in components are followed this far.
   const DEEPEST: usize = 4;

   fn among(&self, items: &mut [RawAnyElement], depth: usize) -> usize {
      items.iter_mut().map(|item| self.one(item, depth)).sum()
   }

   fn one(&self, item: &mut RawAnyElement, depth: usize) -> usize {
      let [arena, data, held, _] = words(item);
      if data == 0 || held == self.div {
         return 0;
      }
      if held == self.text {
         return usize::from(self.swap(item, data));
      }
      // SAFETY: a live element.
      if depth >= Self::DEEPEST || unsafe { named_div(item) }.is_some() {
         return 0;
      }
      // SAFETY: an element's vtable has the size of its allocation second.
      let size = unsafe {
         ptr::with_exposed_provenance::<usize>(held)
            .add(1)
            .read_unaligned()
      };
      let mut swapped = 0;
      let mut word = 0;
      while (word + 9) * 8 <= size {
         // SAFETY: inside the element's allocation, word-aligned as it is.
         let at = unsafe { ptr::with_exposed_provenance_mut::<usize>(data).add(word) };
         match holds_children(at, arena) {
            Some(children) => {
               swapped += self.among(children, depth + 1);
               word += 9;
            },
            None => word += 1,
         }
      }
      swapped
   }

   /// Swaps `item`, whatever holds `text` in it.
   fn replace(&self, item: &mut RawAnyElement, text: &str) -> bool {
      let (Some(mut set), Some(mut holder)) = ((self.with)(text), gpui::raw_div()) else {
         return false;
      };
      (self.made)(&mut holder);
      gpui::push_any(&mut holder, &mut set);
      // The old element goes along unseen, for the arena to drop as ever.
      // SAFETY: the child is moved out, and its place written again.
      let mut old = hide(unsafe { ptr::read(item) });
      gpui::push_any(&mut holder, &mut old);
      let Some(whole) = gpui::div_any(holder) else {
         return false;
      };
      // SAFETY: as above.
      unsafe { ptr::write(item, whole) };
      true
   }

   fn swap(&self, item: &mut RawAnyElement, data: usize) -> bool {
      let string = ptr::with_exposed_provenance::<u8>(data).wrapping_add(self.offset);
      // SAFETY: a live element of the vtable the probe has, which keeps its
      // string at the same place, valid until the element goes.
      let text = unsafe {
         SharedString::text_at(string).map(|(at, len)| std::slice::from_raw_parts(at, len))
      };
      text
         .and_then(|text| std::str::from_utf8(text).ok())
         .is_some_and(|text| self.replace(item, text))
   }
}

/// As [`swap_text`], for the `Div` of one of Discord's own texts, whose only
/// child is an element that keeps its string in itself. Nothing is swapped
/// unless that holds one string alone, which then is what it shows.
///
/// # Safety
///
/// `div` is a live `Div` no one else touches during the call.
pub unsafe fn swap_styled_text(
   div: *mut u8,
   with: &dyn Fn(&str) -> Option<RawAnyElement>,
   made: &dyn Fn(&mut gpui::RawDiv),
) -> bool {
   const MOST: usize = 0x1000;
   let (Some(layout), Some((text, offset)), Some((div_vtable, _))) =
      (gpui::layout(), text_shape(), div_shape())
   else {
      return false;
   };
   // SAFETY: the caller's guarantee, at the decoded children offset.
   let [item] = (unsafe { items(div.add(layout.div.children)) }) else {
      return false;
   };
   let words = words(item);
   let [arena, data, vtable, _] = words;
   if vtable == div_vtable || vtable == text {
      return false;
   }
   let read = |at: usize, len: usize| {
      phoenix_hook::x86::read_memory(at, len).filter(|seen| seen.len() == len)
   };
   let Some(said) = element_size(&words, arena)
      .filter(|&size| size <= MOST)
      .and_then(|size| read(data, size))
      .and_then(|seen| only_string(&seen, read))
   else {
      return false;
   };
   let swap = Swap {
      text,
      offset,
      div: div_vtable,
      with,
      made,
   };
   swap.replace(item, &said)
}

/// The one string among the words of the element copied to `seen`, but for the
/// names of fonts and components, which a text keeps beside its own. `None` for several.
/// `read` copies what a pointer leads to, which may be anything.
fn only_string(seen: &[u8], read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> Option<String> {
   const LONGEST: usize = 200;
   const WHOLE: usize = size_of::<SharedString>();
   /// What the names of Discord's fonts and those behind them start with, and
   /// the IDs of its components.
   const NAMES: [&str; 5] = ["gg sans", "ABC Ginto", "Noto ", ".", "mana-"];
   let mut found: Option<String> = None;
   let mut at = 0;
   while let Some(string) = seen.get(at..at + WHOLE) {
      let said = match string[0] {
         len @ 2..SharedString::STATIC => string.get(1..=usize::from(len)).map(<[u8]>::to_vec),
         SharedString::STATIC | SharedString::ARC => {
            // SAFETY: a `SharedString`'s bytes, of which only the words are read.
            unsafe { SharedString::text_at(string.as_ptr()) }
               .filter(|(_, len)| (1..=LONGEST).contains(len))
               .and_then(|(text, len)| read(text.addr(), len))
         },
         _ => None,
      };
      let said = said
         .and_then(|said| String::from_utf8(said).ok())
         .filter(|said| !said.contains(char::is_control));
      let Some(said) = said else {
         at += 8;
         continue;
      };
      at += WHOLE;
      if NAMES.iter().any(|name| said.starts_with(name)) {
         continue;
      }
      if found.as_ref().is_some_and(|found| *found != said) {
         return None;
      }
      found = Some(said);
   }
   found
}

/// Swaps the elements in the `Div` at `div` whose ID starts with a prefix for
/// what `with` makes of the ID. One that Discord's own components hold counts,
/// up to the next `Div`. Whether any was. `learning` where one is likely:
/// elsewhere only components that were seen to hold one are followed.
///
/// # Safety
///
/// `div` is a live `Div` no one else touches during the call.
pub unsafe fn swap_named(
   div: *mut u8,
   prefixes: &[&[u8]],
   learning: bool,
   with: &dyn Fn(&[u8]) -> Option<Put>,
) -> bool {
   let (Some(layout), Some((vtable, _))) = (gpui::layout(), div_shape()) else {
      return false;
   };
   let named = Named {
      div: vtable,
      prefixes,
      learning,
      with,
   };
   // SAFETY: the caller's guarantee, at the decoded children offset.
   let items = unsafe { items(div.add(layout.div.children)) };
   let mut swapped = false;
   for item in items {
      swapped |= named.one(item, 0).swapped;
   }
   swapped
}

/// What becomes of a named element.
pub enum Put {
   /// This goes in its place.
   Over(RawAnyElement),
   /// This goes above it.
   Above(RawAnyElement),
   /// It goes in this.
   #[cfg(x86_desktop)]
   In(Box<RawDiv>),
}

/// What [`swap_named`] looks for, and what it does with it.
struct Named<'a> {
   div:      usize,
   prefixes: &'a [&'a [u8]],
   learning: bool,
   with:     &'a dyn Fn(&[u8]) -> Option<Put>,
}

/// What looking through one element found.
#[derive(Clone, Copy, Default)]
struct Found {
   /// It is of a kind that keeps such an ID, or holds one that is.
   leads:   bool,
   swapped: bool,
}

/// Where elements of one kind keep what [`swap_named`] looks for.
#[derive(Clone, Default)]
struct Kind {
   /// A named ID.
   id:    Option<usize>,
   /// Elements of their own, and whether one there ever led to an ID.
   held:  Vec<(usize, bool)>,
   tries: u16,
}

thread_local! {
   /// By vtable.
   static KINDS: RefCell<HashMap<usize, Kind>> = RefCell::default();
}

impl Named<'_> {
   /// Components in components are followed this far.
   const DEEPEST: usize = 4;
   /// As much of an element as is looked through.
   const MOST: usize = 0x4000;
   /// How many elements of one kind are looked through before only what led to
   /// an ID is followed.
   const TRIES: u16 = 4096;
   /// No ID it looks for is longer.
   const LONGEST: usize = 64;

   fn one(&self, item: &mut RawAnyElement, depth: usize) -> Found {
      let words = words(item);
      let [arena, data, vtable, _] = words;
      if vtable == self.div {
         return Found::default();
      }
      let Some(size) = element_size(&words, arena) else {
         return Found::default();
      };
      let Some(mut kind) = KINDS
         .try_with(|kinds| kinds.borrow().get(&vtable).cloned())
         .ok()
      else {
         return Found::default();
      };
      let learning = self.learning
         && kind
            .as_ref()
            .is_none_or(|kind| kind.id.is_none() && kind.tries < Self::TRIES);
      let known = kind.get_or_insert_default();
      if !learning && known.id.is_none() && known.held.iter().all(|(_, leads)| !leads) {
         return Found::default();
      }
      // An element a component holds may be what is left of an older one, so
      // it is copied where it may be gone.
      let size = size.min(Self::MOST);
      let Some(seen) = phoenix_hook::x86::read_memory(data, size).filter(|seen| seen.len() == size)
      else {
         return Found::default();
      };
      if learning {
         known.tries += 1;
         self.learn(known, &seen, arena);
      }
      let mut found = Found::default();
      if let Some(name) = known.id.and_then(|at| self.id_at(&seen, at)) {
         found.swapped = (self.with)(&name).is_some_and(|put| {
            match put {
               Put::Over(drawn) => put_over(item, drawn),
               Put::Above(drawn) => put_above(item, drawn),
               #[cfg(x86_desktop)]
               Put::In(holder) => put_in(item, *holder, std::convert::identity),
            }
         });
      } else if depth < Self::DEEPEST {
         for (at, leads) in known
            .held
            .iter_mut()
            .filter(|(_, leads)| learning || *leads)
         {
            if word_at(&seen, *at).is_none_or(|words| element_size(&words, arena).is_none()) {
               continue;
            }
            let held = ptr::with_exposed_provenance_mut::<RawAnyElement>(data + *at);
            // SAFETY: inside an element of the frame being laid out, where the
            // words are one of its arena's own.
            let inner = self.one(unsafe { &mut *held }, depth + 1);
            *leads |= inner.leads;
            found.swapped |= inner.swapped;
         }
      }
      found.leads = known.id.is_some() || known.held.iter().any(|(_, leads)| *leads);
      if learning || found.leads {
         let _ = KINDS.try_with(|kinds| {
            if let Ok(mut kinds) = kinds.try_borrow_mut() {
               kinds.extend(kind.map(|kind| (vtable, kind)));
            }
         });
      }
      found
   }

   /// Notes where the element copied to `seen` keeps an ID, or elements.
   fn learn(&self, kind: &mut Kind, seen: &[u8], arena: usize) {
      for at in (0..seen.len()).step_by(8) {
         if self.id_at(seen, at).is_some() {
            kind.id = Some(at);
            return;
         }
         if kind.held.iter().all(|(held, _)| *held != at)
            && word_at(seen, at).is_some_and(|words| element_size(&words, arena).is_some())
         {
            kind.held.push((at, false));
         }
      }
   }

   /// The ID at `at` in a copy of an element: an `Arc<str>` that starts with
   /// a prefix and goes on with a message, and maybe what of it.
   fn id_at(&self, seen: &[u8], at: usize) -> Option<Vec<u8>> {
      let string = seen.get(at..at + size_of::<SharedString>())?;
      if string[0] != SharedString::ARC {
         return None;
      }
      // SAFETY: a `SharedString`'s bytes, of which only the words are read.
      let (text, len) = unsafe { SharedString::text_at(string.as_ptr()) }?;
      let shortest = self.prefixes.iter().map(|prefix| prefix.len()).min()?;
      if !(shortest + 15..=Self::LONGEST).contains(&len) {
         return None;
      }
      // The words may be anything, so the text is read where it may be none.
      let text =
         phoenix_hook::x86::read_memory(text.addr(), len).filter(|text| text.len() == len)?;
      self
         .prefixes
         .iter()
         .filter_map(|prefix| text.strip_prefix(*prefix))
         .any(goes_by_message)
         .then_some(text)
   }
}

/// Whether `rest` is the ID of a message, or that and another after a dash.
fn goes_by_message(rest: &[u8]) -> bool {
   let mut ids = rest.split(|byte| *byte == b'-');
   ids.clone().count() <= 2
      && ids.all(|id| (15..=20).contains(&id.len()) && id.iter().all(u8::is_ascii_digit))
}

/// The four words at `at` in `seen`.
fn word_at(seen: &[u8], at: usize) -> Option<[usize; 4]> {
   let bytes = seen.get(at..at + size_of::<RawAnyElement>())?;
   let (words, _) = bytes.as_chunks::<8>();
   Some(std::array::from_fn(|word| {
      usize::from_ne_bytes(words[word])
   }))
}

/// The size of the element whose words are `words`, when they are one's of
/// `arena`: its data, and a vtable of Discord's.
fn element_size(words: &[usize; 4], arena: usize) -> Option<usize> {
   const HEAD: usize = size_of::<[usize; 3]>();
   let &[held, data, vtable, zero] = words;
   let whole = held == arena
      && zero == 0
      && data != 0
      && data.is_multiple_of(8)
      && vtable.is_multiple_of(8)
      && crate::elements::in_image(ptr::with_exposed_provenance(vtable), HEAD);
   if !whole {
      return None;
   }
   // SAFETY: readable bytes of Discord's image.
   let [_, size, align] = unsafe { ptr::with_exposed_provenance::<[usize; 3]>(vtable).read() };
   (size != 0 && size < 1 << 20 && align.is_power_of_two() && align <= 64).then_some(size)
}

/// Whether the first and the last of the `size` bytes at `at` can be read.
fn is_there(at: usize, size: usize) -> bool {
   [Some(at), at.checked_add(size - 1)].into_iter().all(|at| {
      at.and_then(|at| phoenix_hook::x86::read_memory(at, 1))
         .is_some_and(|seen| seen.len() == 1)
   })
}

/// Puts `drawn` in the place of `item`, which goes along unseen, for the arena
/// to drop as ever.
fn put_over(item: &mut RawAnyElement, drawn: RawAnyElement) -> bool {
   put_with(item, drawn, hide)
}

/// Puts `drawn` above `item`, both in one box.
fn put_above(item: &mut RawAnyElement, drawn: RawAnyElement) -> bool {
   put_with(item, drawn, std::convert::identity)
}

fn put_with(
   item: &mut RawAnyElement,
   mut drawn: RawAnyElement,
   leave: impl FnOnce(RawAnyElement) -> RawAnyElement,
) -> bool {
   let Some(mut holder) = gpui::raw_div() else {
      return false;
   };
   gpui::push_any(&mut holder, &mut drawn) && put_in(item, holder, leave)
}

/// Puts `item` last in `holder`, which takes its place.
fn put_in(
   item: &mut RawAnyElement,
   mut holder: RawDiv,
   leave: impl FnOnce(RawAnyElement) -> RawAnyElement,
) -> bool {
   let Some(layout) = gpui::layout() else {
      return false;
   };
   gpui::style_div(&mut holder, |s| {
      s.length(s.at.min_size[0], gpui::gpui_px(0.0));
   });
   let Some(mut whole) = gpui::div_any(holder) else {
      return false;
   };
   std::mem::swap(item, &mut whole);
   let mut old = leave(whole);
   // SAFETY: the `Div` built above, at the decoded children offset.
   unsafe {
      if let Some(root) = root_div(item) {
         gpui::push_child(root.add(layout.div.children).cast(), &mut old);
      }
   }
   true
}

/// The one or two elements of `arena` at `at`, when a `SmallVec` of children
/// is there with them inline: every word of theirs and its length say so. A
/// component also has bytes no one cleared, where old words may be half
/// written over, so the data has to be there as well.
fn holds_children<'a>(at: *mut usize, arena: usize) -> Option<&'a mut [RawAnyElement]> {
   // SAFETY: the caller has nine words at `at`.
   let seen = unsafe { &*at.cast::<[usize; 9]>() };
   let count = seen[8];
   let whole = matches!(count, 1 | 2)
      && seen[..count * 4]
         .as_chunks::<4>()
         .0
         .iter()
         .all(|item| element_size(item, arena).is_some_and(|size| is_there(item[1], size)));
   // SAFETY: `count` live elements of the arena the component is in.
   whole.then(|| unsafe { std::slice::from_raw_parts_mut(at.cast::<RawAnyElement>(), count) })
}

/// An `AnyElement`'s words: arena, data, element vtable, and a zero.
pub const fn words(element: &RawAnyElement) -> [usize; 4] {
   // SAFETY: an `AnyElement` is four words.
   unsafe { ptr::from_ref(element).cast::<[usize; 4]>().read_unaligned() }
}

/// The `Div` behind the element at `out`, when it is one.
///
/// # Safety
///
/// `out` holds a live `AnyElement`.
pub unsafe fn root_div(out: *const RawAnyElement) -> Option<*mut u8> {
   let (vtable, offset) = div_shape()?;
   // SAFETY: the caller's guarantee.
   let [_, data, held, _] = words(unsafe { &*out });
   (held == vtable && data != 0)
      .then(|| ptr::with_exposed_provenance_mut::<u8>(data).wrapping_add(offset))
}

/// The `Div` behind the element at `out`, when it is one or one given an ID: a
/// `Stateful<Div>` is that `Div`, with an element vtable of its own.
///
/// # Safety
///
/// `out` holds a live `AnyElement`.
pub unsafe fn named_div(out: *const RawAnyElement) -> Option<*mut u8> {
   let (vtable, offset) = div_shape()?;
   // SAFETY: the caller's guarantee.
   let [_, data, held, _] = words(unsafe { &*out });
   // How a value is dropped, its size and its alignment.
   let kind = |vtable: usize| {
      // SAFETY: a live element's vtable begins with these.
      unsafe { ptr::with_exposed_provenance::<[usize; 3]>(vtable).read() }
   };
   (data != 0 && held != 0 && (held == vtable || kind(held) == kind(vtable)))
      .then(|| ptr::with_exposed_provenance_mut::<u8>(data).wrapping_add(offset))
}

/// The `Interactivity` box of the `Div` at `div`, which moves along with it.
///
/// # Safety
///
/// `div` is a live `Div`.
pub unsafe fn interactivity(div: *const u8) -> Option<usize> {
   let at = gpui::layout()?.div.interactivity;
   // SAFETY: the caller's live `Div`, at the decoded field.
   Some(unsafe { div.add(at).cast::<usize>().read_unaligned() }).filter(|&id| id != 0)
}

/// The elements of the children `SmallVec` at `children`, of two inline
/// elements: the elements, or a heap pointer and length, then the capacity,
/// which is the length while inline.
///
/// # Safety
///
/// `children` is a live `Div`'s children, no one else touches while the slice
/// lives.
#[expect(
   clippy::cast_ptr_alignment,
   reason = "a Div's children sit word-aligned in it"
)]
const unsafe fn items<'a>(children: *mut u8) -> &'a mut [RawAnyElement] {
   const INLINE: usize = 2;
   // SAFETY: the caller's `SmallVec`; the elements it holds are live.
   unsafe {
      let capacity = children.add(8 * 8).cast::<usize>().read_unaligned();
      if capacity <= INLINE {
         std::slice::from_raw_parts_mut(children.cast::<RawAnyElement>(), capacity)
      } else {
         let [heap, len] = children.cast::<[usize; 2]>().read_unaligned();
         std::slice::from_raw_parts_mut(
            ptr::with_exposed_provenance_mut::<RawAnyElement>(heap),
            len,
         )
      }
   }
}

/// The children of the `Div` at `div`, unless it is null.
///
/// # Safety
///
/// `div` is null or a live `Div` whose children no one changes while the
/// slice lives.
pub unsafe fn children<'a>(div: *mut u8) -> Option<&'a [RawAnyElement]> {
   let layout = gpui::layout()?;
   // SAFETY: the caller's live `Div`, at the decoded children offset.
   (!div.is_null()).then(|| &*unsafe { items(div.add(layout.div.children)) })
}

/// Where each of `children` keeps its `Div`, if it is one, a `Stateful<Div>`
/// included.
pub fn places(children: &[RawAnyElement]) -> Option<Vec<usize>> {
   let (_, offset) = div_shape()?;
   let place = |child| words(child)[1].wrapping_add(offset);
   Some(children.iter().map(place).collect())
}

/// Hides the children of the `Div` at `root` but the one at `kept`.
///
/// # Safety
///
/// `root` is a live `Div` no one else touches during the call.
pub unsafe fn hide_beside(root: *mut u8, kept: usize) {
   let Some(layout) = gpui::layout() else {
      return;
   };
   // SAFETY: the caller's guarantee, at the decoded children offset.
   let children = unsafe { items(root.add(layout.div.children)) };
   for (index, item) in children.iter_mut().enumerate() {
      if index != kept {
         // SAFETY: each element is moved out and its holder written back.
         unsafe { ptr::write(item, hide(ptr::read(item))) };
      }
   }
}

/// Swaps the children of the `Div`s at `a` and `b`. `None` before the layout is
/// known, when it swaps nothing.
///
/// # Safety
///
/// `a` and `b` are two live `Div`s no one else touches during the call.
pub unsafe fn swap_children(a: *mut u8, b: *mut u8) -> Option<()> {
   // What `items` reads: two inline elements, then the capacity.
   const SIZE: usize = 9 * 8;
   let at = gpui::layout()?.div.children;
   // SAFETY: the caller's `Div`s, at the decoded children offset.
   unsafe { ptr::swap_nonoverlapping(a.add(at), b.add(at), SIZE) };
   Some(())
}

/// Which of `children` holds the `Div` at `div` in its arena allocation, where
/// a `Div` element keeps it: a `Stateful<Div>` is that `Div` and keeps it in
/// the same place. A `Div` a component renders is in an allocation of its own.
pub fn holding(children: &[RawAnyElement], div: *const u8) -> Option<usize> {
   places(children)?.iter().position(|&at| at == div.addr())
}

/// Puts `element` at `at` among `root`'s children, or last when it has fewer.
///
/// # Safety
///
/// `root` is a live `Div` no one else touches during the call.
pub unsafe fn insert(root: *mut u8, at: usize, mut element: RawAnyElement) {
   let Some(layout) = gpui::layout() else {
      return;
   };
   // SAFETY: the caller's guarantee, at the decoded children offset.
   let children = unsafe { root.add(layout.div.children) };
   if !gpui::push_child(children.cast(), &mut element) {
      return;
   }
   // SAFETY: `children` is the `SmallVec` of the caller's `Div`.
   let items = unsafe { items(children) };
   let at = at.min(items.len() - 1);
   items[at..].rotate_right(1);
}

/// Swaps `root`'s last child for what `with` makes of it. `with` gives the
/// child back in its error when it did not take it, or `None` when it is
/// gone, which leaves an empty `Div`.
///
/// # Safety
///
/// `root` is a live `Div` no one else touches during the call.
#[cfg(x86_desktop)]
pub unsafe fn replace_last(
   root: *mut u8,
   with: impl FnOnce(RawAnyElement) -> Result<RawAnyElement, Option<RawAnyElement>>,
) {
   let (Some(layout), Some(spare)) = (gpui::layout(), gpui::raw_div().and_then(gpui::div_any))
   else {
      return;
   };
   // SAFETY: the caller's guarantee, at the decoded children offset.
   let items = unsafe { items(root.add(layout.div.children)) };
   let Some(last) = items.last_mut() else {
      return;
   };
   // SAFETY: the child is moved out and its place written again before
   // anyone reads it.
   unsafe {
      let made = with(ptr::read(last)).unwrap_or_else(|kept| kept.unwrap_or(spare));
      ptr::write(last, made);
   }
}

/// Puts `before` first and `after` last among `root`'s children, the rest
/// hidden when `hidden`.
///
/// # Safety
///
/// `root` is a live `Div` no one else touches during the call.
pub unsafe fn fill(
   root: *mut u8,
   before: Vec<RawAnyElement>,
   after: Vec<RawAnyElement>,
   hidden: bool,
) {
   let Some(layout) = gpui::layout() else {
      return;
   };
   // SAFETY: the caller's guarantee, at the decoded children offset.
   let children = unsafe { root.add(layout.div.children) };
   // SAFETY: `children` is the `SmallVec` of the caller's `Div`.
   let items = || unsafe { items(children) };
   if hidden {
      for item in items() {
         // SAFETY: each element is moved out and its holder written back.
         unsafe { ptr::write(item, hide(ptr::read(item))) };
      }
   }
   let (existing, lead) = (items().len(), before.len());
   for mut element in before.into_iter().chain(after) {
      if !gpui::push_child(children.cast(), &mut element) {
         return;
      }
   }
   // `[view.., before.., after..]` to `[before.., view.., after..]`.
   items()[..existing + lead].rotate_right(lead);
}

#[cfg(test)]
mod tests {
   use super::*;

   /// The bytes of an inline `SharedString`.
   fn inline(text: &str) -> [u8; 24] {
      let mut bytes = [0; 24];
      bytes[0] = u8::try_from(text.len()).expect("short");
      bytes[1..=text.len()].copy_from_slice(text.as_bytes());
      bytes
   }

   /// The words of a `SharedString` that holds a pointer.
   fn pointing(tag: u8, at: usize, len: usize) -> [u8; 24] {
      let words = [usize::from(tag), at, len].map(usize::to_ne_bytes);
      words.concat().try_into().expect("three words")
   }

   #[test]
   fn a_text_is_found_when_it_is_the_only_one() {
      let read = |at: usize, len: usize| {
         let said: &[u8] = match at {
            0x1000 => b"gg sans",
            0x2010 => b"A heading longer than an inline string",
            0x3000 => &[0xFF; 64],
            _ => return None,
         };
         said.get(..len).map(<[u8]>::to_vec)
      };
      let find = |parts: &[&[u8]]| only_string(&parts.concat(), read);
      let font = pointing(SharedString::STATIC, 0x1000, 7);
      let long = pointing(SharedString::ARC, 0x2000, 38);
      let noise = [7_u64.to_ne_bytes(), u64::MAX.to_ne_bytes()].concat();
      let title = inline("Billing");
      assert_eq!(find(&[&noise, &title, &font]).as_deref(), Some("Billing"));
      assert_eq!(
         find(&[&font, &noise, &long]).as_deref(),
         Some("A heading longer than an inline string")
      );
      assert_eq!(find(&[&title, &font, &title]).as_deref(), Some("Billing"), "said twice");
      assert_eq!(find(&[&title, &long]), None, "either could be it");
      assert_eq!(find(&[&font, &noise]), None);
      assert_eq!(
         find(&[&pointing(SharedString::STATIC, 0x3000, 8), &pointing(SharedString::ARC, 0x9000, 8)]),
         None,
         "no text, and nothing there"
      );
   }

   #[test]
   fn bytes_are_there_only_where_all_can_be_read() {
      let held = [7_u8; 16];
      assert!(is_there(held.as_ptr().addr(), held.len()));
      assert!(!is_there(0x28, 16));
      assert!(!is_there(usize::MAX - 3, 16));
   }
}
