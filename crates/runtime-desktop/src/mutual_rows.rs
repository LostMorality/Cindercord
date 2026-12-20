//! The full profile's "Mutual Servers" tab: the `server-rows` filter's line of
//! text and roles under each server's name.
//!
//! [`phoenix_sigs::locate::profile_tabs::server_row`] finds the row and the
//! column in it. Plugins answer on a worker thread, and the last answer stays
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
         AtomicIsize,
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
use serde::Deserialize;

use crate::{
   gpui::{
      self,
      RawDiv,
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
/// Each user and server's line.
static LINES: LazyLock<Mutex<HashMap<(u64, u64), Entry>>> = LazyLock::new(Mutex::default);
static WORKER: LazyLock<Option<mpsc::Sender<(u64, u64)>>> = LazyLock::new(worker);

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
   CURSOR.store(found.cursor, Ordering::Release);
   GUILD.store(found.guild, Ordering::Release);
   // SAFETY: both run before Discord's threads, and each detour takes what the
   // locator read off its target.
   unsafe {
      let Some(original) = crate::hook::<ColumnFn>(
         image,
         found.column,
         column as *const () as usize,
         "mutual server name",
      ) else {
         return;
      };
      let _ = COLUMN.set(original);
      let Some(original) = crate::hook::<NextFn>(
         image,
         found.next,
         next as *const () as usize,
         "mutual server row",
      ) else {
         return;
      };
      let _ = NEXT.set(original);
   }
   log::info!("mutual server rows: hooked {found:x?}");
}

/// Whether the rows are hooked.
pub fn hooked() -> bool {
   NEXT.get().is_some()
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
      && WORKER
         .as_ref()
         .is_some_and(|tx| tx.send((user, guild)).is_ok())
   {
      entry.asked = Some(Instant::now());
   }
   let line = entry.line.clone();
   drop(lines);
   line
}

fn worker() -> Option<mpsc::Sender<(u64, u64)>> {
   let (tx, rx) = mpsc::channel::<(u64, u64)>();
   std::thread::Builder::new()
      .name("sunbird-mutual-servers".to_owned())
      .spawn(move || {
         while let Ok((user, guild)) = rx.recv() {
            let line = std::panic::catch_unwind(|| ask(user, guild))
               .ok()
               .flatten()
               .map(Arc::new);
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
      })
      .map_err(|err| log::warn!("mutual server rows: {err}"))
      .ok()?;
   Some(tx)
}

/// The first plugin's line for `user` in `guild`. Blocks on the plugins.
fn ask(user: u64, guild: u64) -> Option<Line> {
   let payload =
      serde_json::json!({ "user": user.to_string(), "guild": guild.to_string() }).to_string();
   crate::profile::answers(KIND, &payload)
      .iter()
      .find_map(|answer| parse(answer))
}

fn parse(answer: &str) -> Option<Line> {
   let mut line = serde_json::from_str::<Vec<Line>>(answer)
      .ok()?
      .into_iter()
      .next()?;
   line.roles.truncate(MAX_ROLES);
   Some(line)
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
      .unwrap();
      assert_eq!(line.text, "Joined Apr 1, 2023");
      assert_eq!(
         (line.roles[0].color, line.roles[1].color),
         (Some(255), None)
      );
      assert_eq!(line.more.unwrap().tooltip.as_deref(), Some("a, b, and c"));
      assert!(parse("[]").is_none() && parse("null").is_none());
   }
}
