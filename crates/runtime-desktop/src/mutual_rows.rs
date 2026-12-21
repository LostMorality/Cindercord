//! The full profile's "Mutual Servers" tab: the `server-rows` filter's line of
//! text and roles under each server's name.
//!
//! [`phoenix_sigs::locate::profile_tabs::server_row`] finds the row and the
//! column in it. Newer builds make the rows from leyline nodes, which take the
//! line as a component of ours. Plugins answer on a worker thread, and the last answer stays
//! up until the next is in.

use std::{
   cell::Cell,
   collections::HashMap,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicIsize,
         AtomicU64,
         Ordering,
      },
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::profile_tabs::{
   ItemRow,
   NodeRow,
   ServerRow,
};
use serde::Deserialize;

use crate::{
   component::{
      self,
      Components,
   },
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
   },
   popout::{
      Colors,
      dot,
      text,
      with_tip,
   },
};

/// `(out, iter) -> out`, the next row of the list.
type NextFn = unsafe extern "C" fn(*mut u8, *mut u8) -> *mut u8;
/// `(out: &mut Div, node, &name, &extra) -> out`.
type ColumnFn = unsafe extern "C" fn(*mut u8, usize, usize, usize) -> *mut u8;
/// `(&{ &profile, .. }, bool) -> node`, the newer profile's tabs.
type TabsFn = unsafe extern "C" fn(*const *const u8, usize) -> usize;
/// `(column, Option<node>) -> column`.
type AddFn = unsafe extern "C" fn(usize, usize) -> usize;

const KIND: &str = crate::profile::SERVER_ROWS;
const MAX_LINES: usize = 4096;
/// How long a line stays before the plugins are asked again.
const KEPT: Duration = Duration::from_secs(30);
const MAX_ROLES: usize = 8;
const PX: f32 = 12.0;
const WEIGHT: f32 = 500.0;
/// Where the iterator keeps its end, off its current item.
const END: usize = 0x10;

static NEXT: OnceLock<NextFn> = OnceLock::new();
static COLUMN: OnceLock<ColumnFn> = OnceLock::new();
static CURSOR: AtomicIsize = AtomicIsize::new(0);
static GUILD: AtomicIsize = AtomicIsize::new(0);
static TABS: OnceLock<TabsFn> = OnceLock::new();
static ADD: OnceLock<AddFn> = OnceLock::new();
static COMPONENTS: OnceLock<Components> = OnceLock::new();
/// The shown user's id in the newer profile.
static USER: AtomicIsize = AtomicIsize::new(0);
/// The user whose newer profile was built last.
static SHOWN: AtomicU64 = AtomicU64::new(0);
static LINE_VTBL: RcFnVtbl = component::vtable(draw_line);
/// Each user and server's line.
static LINES: LazyLock<Mutex<HashMap<(u64, u64), Entry>>> = LazyLock::new(Mutex::default);
static WORKER: OnceLock<mpsc::Sender<(u64, u64)>> = OnceLock::new();
/// Held while the worker starts, so only one does.
static STARTING: Mutex<()> = Mutex::new(());
/// Whether a worker that would not start was logged.
static WARNED: AtomicBool = AtomicBool::new(false);

thread_local! {
   /// The server whose row is being built on this thread, 0 outside one.
   static ROW: Cell<u64> = const { Cell::new(0) };
}

#[derive(Default)]
struct Entry {
   line:  Option<Arc<Line>>,
   /// When the plugins were last asked, `None` once they changed something.
   asked: Option<Instant>,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
struct Line {
   #[serde(default)]
   text:  String,
   #[serde(default)]
   roles: Vec<Role>,
   #[serde(default)]
   more:  Option<More>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Role {
   name:  String,
   /// 0xRRGGBB.
   #[serde(default)]
   color: Option<u32>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct More {
   text:    String,
   #[serde(default)]
   tooltip: Option<String>,
}

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if gpui::layout().is_none() {
      log::warn!("mutual server rows: this build's element layout is not known");
      return;
   }
   let found = match crate::located::get("profile_tabs::server_row", || {
      phoenix_sigs::locate::profile_tabs::server_row(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("mutual server rows: {err}");
         return;
      },
   };
   let hooked = match &found {
      ServerRow::Item(row) => install_items(image, row),
      ServerRow::Node(row) => install_nodes(image, ix, row),
   };
   if hooked.is_some() {
      log::info!("mutual server rows: hooked {found:x?}");
   }
}

fn install_items(image: &Image<'static>, found: &ItemRow) -> Option<()> {
   CURSOR.store(found.cursor, Ordering::Release);
   GUILD.store(found.guild, Ordering::Release);
   // SAFETY: both run before Discord's threads, and each detour takes what the
   // locator read off its target.
   unsafe {
      let original = crate::hook::<ColumnFn>(
         image,
         found.column,
         column as *const () as usize,
         "mutual server name",
      )?;
      let _ = COLUMN.set(original);
      let original = crate::hook::<NextFn>(
         image,
         found.next,
         next as *const () as usize,
         "mutual server row",
      )?;
      let _ = NEXT.set(original);
   }
   Some(())
}

fn install_nodes(
   image: &Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
   found: &NodeRow,
) -> Option<()> {
   let components = match Components::locate(ix) {
      Ok(components) => components,
      Err(err) => {
         log::warn!("mutual server rows: {err}");
         return None;
      },
   };
   let _ = COMPONENTS.set(components);
   USER.store(found.user, Ordering::Release);
   GUILD.store(found.guild, Ordering::Release);
   let island = found
      .frame
      .island(phoenix_hook::x86::Abi::of(image).arg(2));
   // SAFETY: both run before Discord's threads. The detours take what the
   // locator read off their targets, and the island only sets the third
   // argument register, which the two-argument call does not read.
   unsafe {
      let original = crate::hook::<TabsFn>(
         image,
         found.tabs,
         tabs as *const () as usize,
         "mutual servers' profile",
      )?;
      let _ = TABS.set(original);
      match image.hook_call(found.call, &island, add as *const () as usize) {
         Ok(target) => {
            let _ = ADD.set(std::mem::transmute::<usize, AddFn>(target));
         },
         Err(err) => {
            log::warn!("mutual server rows: name column hook failed: {err}");
            return None;
         },
      }
   }
   Some(())
}

/// Whether the rows are hooked.
pub fn hooked() -> bool {
   NEXT.get().is_some() || ADD.get().is_some()
}

/// Asks again for `user`'s lines, or everyone's, when they next draw.
pub fn stale(user: Option<u64>) {
   for (key, entry) in &mut *LINES.lock().unwrap_or_else(PoisonError::into_inner) {
      if user.is_none_or(|user| user == key.0) {
         entry.asked = None;
      }
   }
}

unsafe extern "C" fn next(out: *mut u8, iter: *mut u8) -> *mut u8 {
   struct Guard;
   impl Drop for Guard {
      fn drop(&mut self) {
         ROW.set(0);
      }
   }
   let original = *NEXT.wait();
   if crate::surfaces::any(phoenix_runtime::Surface::Profile, KIND) {
      // SAFETY: the list's own iterator.
      ROW.set(unsafe { guild(iter) }.unwrap_or(0));
   }
   let _guard = Guard;
   // SAFETY: the original with Discord's own arguments.
   unsafe { original(out, iter) }
}

/// The server of the item `iter` is at.
///
/// # Safety
/// `iter` is the iterator the located function takes.
unsafe fn guild(iter: *const u8) -> Option<u64> {
   if iter.is_null() {
      return None;
   }
   // SAFETY: the current item and the end sit where the locator read them.
   unsafe {
      let cursor = iter.offset(CURSOR.load(Ordering::Acquire));
      let item = cursor.cast::<*const u8>().read_unaligned();
      if item.is_null() || item == cursor.add(END).cast::<*const u8>().read_unaligned() {
         return None;
      }
      let guild = item
         .offset(GUILD.load(Ordering::Acquire))
         .cast::<u64>()
         .read_unaligned();
      (guild != 0).then_some(guild)
   }
}

unsafe extern "C" fn column(out: *mut u8, node: usize, name: usize, extra: usize) -> *mut u8 {
   let original = *COLUMN.wait();
   // SAFETY: the original with Discord's own arguments.
   let returned = unsafe { original(out, node, name, extra) };
   let guild = ROW.replace(0);
   if guild != 0 {
      let _ = std::panic::catch_unwind(|| {
         let user = crate::profile::on_screen();
         if let Some(line) = known(user, guild)
            && let Some(row) = draw(user, guild, &line)
         {
            // SAFETY: `out` holds the `Div` the original just made.
            unsafe { gpui::push_into(out, row) };
         }
      });
   }
   returned
}

unsafe extern "C" fn tabs(view: *const *const u8, open: usize) -> usize {
   // SAFETY: the tabs' own first argument, whose first field is the profile,
   // which keeps its user's id at the decoded field.
   let user = unsafe {
      view
         .as_ref()
         .filter(|profile| !profile.is_null())
         .map_or(0, |profile| {
            profile
               .offset(USER.load(Ordering::Acquire))
               .cast::<u64>()
               .read_unaligned()
         })
   };
   SHOWN.store(user, Ordering::Release);
   let original = *TABS.wait();
   // SAFETY: the original with Discord's own arguments.
   unsafe { original(view, open) }
}

unsafe extern "C" fn add(column: usize, child: usize, frame: *const u8) -> usize {
   let original = *ADD.wait();
   // SAFETY: the original with Discord's own arguments.
   let column = unsafe { original(column, child) };
   if column == 0
      || frame.is_null()
      || !crate::surfaces::any(phoenix_runtime::Surface::Profile, KIND)
   {
      return column;
   }
   std::panic::catch_unwind(|| {
      // SAFETY: the island hands over the row's frame, whose slot holds the
      // server's id for the whole row.
      let guild = unsafe {
         frame
            .offset(GUILD.load(Ordering::Acquire))
            .cast::<u64>()
            .read_unaligned()
      };
      let user = SHOWN.load(Ordering::Acquire);
      let components = COMPONENTS.get()?;
      known(user, guild)?;
      let key = format!("sunbird-mutual-line-{user}-{guild}");
      // SAFETY: the node Discord's call just handed back, on the render
      // thread, which gets the returned one in its place.
      Some(unsafe { components.push(column, &key, guild, &LINE_VTBL) })
   })
   .ok()
   .flatten()
   .unwrap_or(column)
}

unsafe extern "C" fn draw_line(
   out: *mut RawAnyElement,
   slot: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: GPUI calls the closure with its slot and a return slot.
   unsafe {
      component::draw(out, slot, app, |guild| {
         let user = SHOWN.load(Ordering::Acquire);
         draw(user, guild, &*known(user, guild)?)
      })
   }
}

/// What the plugins last said, asking them when it may have changed.
fn known(user: u64, guild: u64) -> Option<Arc<Line>> {
   if user == 0 {
      return None;
   }
   let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
   if lines.len() >= MAX_LINES && !lines.contains_key(&(user, guild)) {
      lines.clear();
   }
   let entry = lines.entry((user, guild)).or_default();
   if entry.asked.is_none_or(|at| at.elapsed() > KEPT)
      && worker().is_some_and(|tx| tx.send((user, guild)).is_ok())
   {
      entry.asked = Some(Instant::now());
   }
   let line = entry.line.clone();
   drop(lines);
   line
}

/// The thread plugins answer on, started the first time it is needed.
fn worker() -> Option<&'static mpsc::Sender<(u64, u64)>> {
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let _starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let (tx, rx) = mpsc::channel();
   match std::thread::Builder::new()
      .name("sunbird-mutual-servers".to_owned())
      .spawn(move || answer_requests(&rx))
   {
      Ok(_) => Some(WORKER.get_or_init(|| tx)),
      Err(err) => {
         if !WARNED.swap(true, Ordering::Relaxed) {
            log::warn!("mutual server rows: no thread to ask plugins on: {err}");
         }
         None
      },
   }
}

/// Keeps what the plugins say. A line stays up when they answer nothing that
/// can be read.
fn answer_requests(rx: &mpsc::Receiver<(u64, u64)>) {
   while let Ok((user, guild)) = rx.recv() {
      let line = match std::panic::catch_unwind(|| ask(user, guild)) {
         Ok(Ok(line)) => line.map(Arc::new),
         Ok(Err(err)) => {
            log::warn!("mutual server rows: a plugin's answer does not fit: {err}");
            continue;
         },
         Err(_) => {
            log::warn!("mutual server rows: asking the plugins panicked");
            continue;
         },
      };
      let changed = LINES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get_mut(&(user, guild))
         .is_some_and(|entry| {
            let changed = entry.line != line;
            entry.line = line;
            changed
         });
      if changed {
         crate::profile::invalidate();
      }
   }
}

/// The first plugin's line for `user` in `guild`. Blocks on the plugins.
fn ask(user: u64, guild: u64) -> serde_json::Result<Option<Line>> {
   let payload =
      serde_json::json!({ "user": user.to_string(), "guild": guild.to_string() }).to_string();
   first(&crate::profile::answers(KIND, &payload))
}

/// The first line in `answers`, or why the last could not be read when none
/// could.
fn first(answers: &[String]) -> serde_json::Result<Option<Line>> {
   let (mut read, mut unread) = (false, None);
   for answer in answers {
      match parse(answer) {
         Ok(Some(line)) => return Ok(Some(line)),
         Ok(None) => read = true,
         Err(err) => unread = Some(err),
      }
   }
   unread.filter(|_| !read).map_or(Ok(None), Err)
}

fn parse(answer: &str) -> serde_json::Result<Option<Line>> {
   let lines = serde_json::from_str::<Option<Vec<Line>>>(answer)?;
   Ok(lines
      .and_then(|lines| lines.into_iter().next())
      .map(|mut line| {
         line.roles.truncate(MAX_ROLES);
         line
      }))
}

fn draw(user: u64, guild: u64, line: &Line) -> Option<RawDiv> {
   let muted = Colors::now().muted;
   let shrinks = |div: &mut RawDiv| {
      gpui::style_div(div, |s| s.length(s.at.min_size[0], gpui::gpui_px(0.0)));
   };
   let mut row = gpui::h_row(8.0, false)?;
   shrinks(&mut row);
   if !line.text.is_empty() {
      row = gpui::push_div(row, text(&line.text, PX, WEIGHT, muted, false)?);
   }
   for (index, role) in line.roles.iter().enumerate() {
      let mut cell = gpui::h_row(4.0, false)?;
      shrinks(&mut cell);
      cell = gpui::push_div(cell, dot(role.color, 8.0, muted)?);
      cell = gpui::push_div(cell, text(&role.name, PX, WEIGHT, muted, false)?);
      let id = format!("sunbird-mutual-role-{user}-{guild}-{index}");
      if let Some(mut any) = with_tip(cell, &id, Some(&role.name)) {
         gpui::push_any(&mut row, &mut any);
      }
   }
   if let Some(more) = &line.more {
      let cell = text(&more.text, PX, WEIGHT, muted, false)?;
      let id = format!("sunbird-mutual-more-{user}-{guild}");
      if let Some(mut any) = with_tip(cell, &id, more.tooltip.as_deref()) {
         gpui::push_any(&mut row, &mut any);
      }
   }
   Some(row)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_line_reads_its_roles() {
      let line = parse(
         r#"[{"text":"Joined Apr 1, 2023","roles":[{"name":"Mod","color":255},{"name":"x"}],
            "more":{"text":"+3","tooltip":"a, b, and c"}}]"#,
      )
      .unwrap()
      .unwrap();
      assert_eq!(line.text, "Joined Apr 1, 2023");
      assert_eq!(
         (line.roles[0].color, line.roles[1].color),
         (Some(255), None)
      );
      assert_eq!(line.more.unwrap().tooltip.as_deref(), Some("a, b, and c"));
   }

   #[test]
   fn only_a_readable_answer_clears_a_line() {
      let first = |answers: &[&str]| {
         let answers: Vec<_> = answers.iter().map(ToString::to_string).collect();
         super::first(&answers).map(|line| line.map(|line| line.text))
      };
      assert!(first(&[]).unwrap().is_none());
      assert!(first(&["[]", "null"]).unwrap().is_none());
      assert!(first(&["[]", "{"]).unwrap().is_none());
      assert!(first(&["{"]).is_err());
      assert_eq!(
         first(&["{", r#"[{"text":"a"}]"#]).unwrap().as_deref(),
         Some("a")
      );
   }
}
