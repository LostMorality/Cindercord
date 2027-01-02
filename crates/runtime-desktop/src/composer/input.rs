//! Edits run while the active window renders the selected channel's message
//! box.

use std::{
   cell::Cell,
   ffi::c_void,
   ptr,
   sync::{
      Arc,
      Mutex,
      Once,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
   thread::{
      self,
      ThreadId,
   },
   time::Duration,
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   Platform,
   UiRefusal,
};
use phoenix_sigs::locate::gpui::composer_input::{
   ComposerInput,
   Insert,
};

use crate::{
   Desktop,
   gpui::RawAnyElement,
   located,
};

thread_local! {
   pub(super) static FIELD_DRAWN: Cell<bool> = const { Cell::new(false) };
   /// Whether this thread is inside the message box's own render.
   static IN_FIELD: Cell<bool> = const { Cell::new(false) };
   /// Whether the bar drew its suggestion list, which takes Enter.
   #[cfg(any(x86_desktop, target_os = "macos"))]
   pub(super) static LIST_DRAWN: Cell<bool> = const { Cell::new(false) };
}

/// The message box render's arguments match the button row's: pane, channel,
/// one more, Window and Context, with the element returned through its slot.
type RenderFn = unsafe extern "C" fn(usize, usize, usize, usize, usize) -> RawAnyElement;

static INPUT: OnceLock<ComposerInput> = OnceLock::new();
static ORIG_FIELD: OnceLock<RenderFn> = OnceLock::new();
static UI_THREAD: OnceLock<ThreadId> = OnceLock::new();
static PENDING: Mutex<Vec<Edit>> = Mutex::new(Vec::new());
/// The channel whose message box the active window drew last, 0 before one
/// is drawn. Linux and macOS read the store without its WAL, where the
/// `selected` row lags until Phoenix checkpoints.
static DRAWN: AtomicU64 = AtomicU64::new(0);
/// The channel whose message box each window drew last, active or not, by the
/// window's address. A press on a chat bar button names its window, so it acts
/// on that bar's channel even while Discord is in the background, where
/// [`DRAWN`] keeps the channel from before.
static BY_WINDOW: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
/// The channel of each chat pane whose message box was drawn, by the pane's
/// address. Two panes side by side, a channel and its thread, both draw every
/// frame, so [`DRAWN`] says nothing about which one a menu is in.
static BY_PANE: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
/// The pane that message box is in, by address.
static PANE: AtomicUsize = AtomicUsize::new(0);

/// Reads of a message box's text, answered before the edits of the same draw.
static READS: Mutex<Vec<Read>> = Mutex::new(Vec::new());
static NEXT_READ: AtomicU64 = AtomicU64::new(0);

struct Read {
   id:      u64,
   channel: u64,
   /// The account in front as it was asked for. It is answered only when the
   /// box may be taken for that account's.
   front:   Option<u64>,
   wants:   Wants,
}

enum Wants {
   Text(mpsc::Sender<String>),
   /// Only that the box was drawn, whether or not its text can be read.
   Drawn(mpsc::Sender<()>),
}

struct Edit {
   channel: u64,
   /// The account in front as it was asked for, as [`Read::front`]. One that
   /// takes the focus comes from the user's own press and goes in anyway.
   front:   Option<u64>,
   change:  Arc<Change>,
   done:    mpsc::Sender<bool>,
   /// Whether the message box takes the focus once it holds the text.
   focus:   bool,
}

/// An edit of a message box's draft. Offsets are UTF-16, as plugins give
/// them.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
   /// Replaces the selection, as typing does.
   Insert(String),
   /// Replaces `start..end`.
   Replace {
      start: usize,
      end:   usize,
      text:  String,
   },
   /// Replaces the whole draft, then selects `selection` when given.
   Set {
      text:      String,
      selection: Option<(usize, usize)>,
   },
   /// Closes or changes the reply the box has open.
   #[cfg(x86_desktop)]
   Reply(crate::reply_commands::Change),
}

pub(super) fn install(image: &Image<'static>, ix: &located::LazyIndex<'_>) {
   let input = match located::COMPOSER_INPUT.get(ix) {
      Ok(input) => input,
      Err(err) => {
         log::warn!("composer insertion: {err}");
         return;
      },
   };
   if let Some(field) = input.field {
      // SAFETY: runs from `prepare` before Discord's threads, and the
      // locator checked the render's Window and Context slots.
      let Some(orig) = (unsafe {
         crate::hook::<RenderFn>(
            image,
            field,
            field_detour as *const () as usize,
            "composer insertion: message box hook failed",
         )
      }) else {
         return;
      };
      let _ = ORIG_FIELD.set(orig);
   }
   let _ = INPUT.set(input);
}

/// Whether the message box is drawn inside its own render, which the button
/// row's render then leaves to [`field_detour`].
pub(super) fn in_field() -> bool {
   IN_FIELD.get()
}

/// Whether the button row's render draws the message box with its channel.
pub(super) fn bar_draws_field() -> bool {
   INPUT.get().is_some_and(|input| input.field.is_none())
}

/// Has [`super::room`] place the message box of `pane` in the render about to
/// run, while plugins have buttons beside it.
///
/// # Safety
///
/// Called on GPUI's thread ahead of the render that draws the box, with its
/// live pane and Context.
pub(super) unsafe fn make_room(pane: usize, cx: usize) -> Option<super::room::Drawing> {
   static UNREAD: Once = Once::new();
   if !super::room::active() || !crate::elements::supported() {
      return None;
   }
   let input = INPUT.get()?;
   let editor = ptr::with_exposed_provenance::<u8>(pane).wrapping_add(input.editor);
   // SAFETY: the pane owns this editor entity, which no lease holds before
   // its render, and the Context borrows the App, all on GPUI's thread.
   let text = unsafe {
      let app = ptr::with_exposed_provenance::<*mut c_void>(cx).read();
      crate::modal::editor_text(app, editor)
   };
   // Text that cannot be read is no empty box, which would move back.
   let Some(text) = text else {
      UNREAD.call_once(|| {
         log::warn!("composer room: the message box's text cannot be read, it stays in place");
      });
      return None;
   };
   Some(super::room::begin(pane, &text))
}

unsafe extern "C" fn field_detour(
   a0: usize,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
) -> RawAnyElement {
   let orig = *ORIG_FIELD
      .get()
      .expect("the detour only runs once ORIG_FIELD is set");
   let in_field = IN_FIELD.replace(true);
   let previous_field = FIELD_DRAWN.replace(false);
   #[cfg(any(x86_desktop, target_os = "macos"))]
   let previous_list = LIST_DRAWN.replace(false);
   // SAFETY: the render's own pane and Context, before it runs.
   let drawing = super::room::DRAWING.replace(unsafe { make_room(a0, a4) });
   #[cfg(x86_desktop)]
   let channel = super::mark::CHANNEL.replace(a1 as u64);
   // SAFETY: forwards every argument to the render.
   let mut out = unsafe { orig(a0, a1, a2, a3, a4) };
   #[cfg(x86_desktop)]
   super::mark::CHANNEL.set(channel);
   super::room::DRAWING.set(drawing);
   IN_FIELD.set(in_field);
   if FIELD_DRAWN.replace(previous_field) {
      // SAFETY: the render has released its child borrows. Its pane,
      // Window and Context stay live until this detour returns.
      unsafe { apply(a0, a1, a3, a4) };
   }
   #[cfg(any(x86_desktop, target_os = "macos"))]
   LIST_DRAWN.set(previous_list);
   let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      super::popup::decorate(&raw mut out, a1 as u64);
   }));
   out
}

/// Whether this is GPUI's own thread, or it is not known yet which is.
pub fn on_ui_thread() -> bool {
   UI_THREAD
      .get()
      .is_none_or(|id| *id == thread::current().id())
}

/// `channel` or else the open one, for a caller that waits on its message box's
/// next draw, which GPUI's own thread can't.
fn waited_channel(desktop: &Desktop, channel: Option<u64>) -> Result<u64, UiRefusal> {
   INPUT.get().ok_or(UiRefusal::NotFoundInThisBuild)?;
   if on_ui_thread() {
      return Err(UiRefusal::Failed);
   }
   channel
      .or_else(|| desktop.here().channel.and_then(|id| id.parse().ok()))
      .ok_or(UiRefusal::Failed)
}

/// What the message box of `channel`, or else the open one's, holds.
pub fn text(desktop: &Desktop, channel: Option<u64>) -> Option<String> {
   let channel = waited_channel(desktop, channel).ok()?;
   read(channel, Wants::Text)
}

/// Whether `channel`'s message box is on screen. The channel drawn last can
/// outlive its pane, so this waits for a draw.
pub fn visible(desktop: &Desktop, channel: u64) -> bool {
   waited_channel(desktop, Some(channel)).is_ok() && read(channel, Wants::Drawn).is_some()
}

/// Has the next draw of `channel`'s message box answer.
fn read<T>(channel: u64, wants: impl FnOnce(mpsc::Sender<T>) -> Wants) -> Option<T> {
   let id = NEXT_READ.fetch_add(1, Ordering::Relaxed);
   let (done, reply) = mpsc::channel();
   READS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(Read {
         id,
         channel,
         front: phoenix_runtime::account::current_user(),
         wants: wants(done),
      });
   super::buttons::invalidate_composers();
   let answer = reply.recv_timeout(Duration::from_secs(1)).ok();
   if answer.is_none() {
      READS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .retain(|read| read.id != id);
   }
   answer
}

pub fn insert(desktop: &Desktop, channel: Option<u64>, text: &str) -> Result<(), UiRefusal> {
   let channel = waited_channel(desktop, channel)?;
   request(
      channel,
      Change::Insert(text.to_owned()),
      Duration::from_secs(1),
      super::buttons::invalidate_composers,
   )
}

/// Runs `change` on the message box the active window drew last, waiting
/// for its next draw, or queues it there when called on GPUI's own thread,
/// which that draw needs.
pub fn edit(change: Change) -> Result<(), UiRefusal> {
   INPUT.get().ok_or(UiRefusal::NotFoundInThisBuild)?;
   let channel = drawn_channel().ok_or(UiRefusal::Failed)?;
   if on_ui_thread() {
      push(channel, change);
      return Ok(());
   }
   request(
      channel,
      change,
      Duration::from_secs(1),
      super::buttons::invalidate_composers,
   )
}

/// The pane's editor `Entity`, once located.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
pub(super) fn editor_offset() -> Option<usize> {
   INPUT.get().map(|input| input.editor)
}

pub fn located() -> bool {
   INPUT.get().is_some()
}

/// Inserts `text` into `channel`'s message box when it next draws and gives
/// the box the focus, for GPUI's own thread, which [`insert`] refuses since it
/// waits on that draw.
pub fn queue(channel: u64, text: &str) {
   push(channel, Change::Insert(text.to_owned()));
}

/// Queues `change` for `channel`'s next draw without waiting for it.
pub(super) fn push(channel: u64, change: Change) {
   let (done, _) = mpsc::channel();
   PENDING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(Edit {
         channel,
         front: None,
         change: Arc::new(change),
         done,
         focus: true,
      });
   super::buttons::invalidate_composers();
}

/// Whether [`drawn_channel`] follows the open channel.
pub fn tracks_channel() -> bool {
   INPUT.get().is_some()
}

/// [`DRAWN`], once a message box was drawn.
pub fn drawn_channel() -> Option<u64> {
   Some(DRAWN.load(Ordering::Relaxed)).filter(|&channel| channel != 0)
}

/// [`PANE`], 0 before one was drawn. It may have closed since, so only
/// `read_memory` may follow it.
pub fn drawn_pane() -> usize {
   PANE.load(Ordering::Relaxed)
}

/// The channel whose message box `window` (a `&Window` GPUI hands a
/// listener) drew last, if it drew one.
pub fn window_channel(window: usize) -> Option<u64> {
   BY_WINDOW
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find(|&&(drawn_in, _)| drawn_in == window)
      .map(|&(_, channel)| channel)
}

/// The channel of the message box in the chat pane at `pane`, once drawn.
pub fn pane_channel(pane: usize) -> Option<u64> {
   BY_PANE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find(|&&(drawn, _)| drawn == pane)
      .map(|&(_, channel)| channel)
}

/// Keeps `channel` as the one of `pane`, the last one drawn at the end, or
/// forgets the pane's when it is 0.
fn record_pane(panes: &mut Vec<(usize, u64)>, pane: usize, channel: u64) {
   /// Past what one screen shows; the longest undrawn goes first.
   const MAX: usize = 32;
   if panes.last() == Some(&(pane, channel)) {
      return;
   }
   panes.retain(|&(drawn, _)| drawn != pane);
   if channel == 0 {
      return;
   }
   if panes.len() >= MAX {
      panes.remove(0);
   }
   panes.push((pane, channel));
}

fn record_window(window: usize, channel: u64) {
   /// Windows are few; a closed one's slot is reused by the next to draw.
   const MAX: usize = 16;
   let mut windows = BY_WINDOW.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(slot) = windows.iter_mut().find(|(drawn_in, _)| *drawn_in == window) {
      slot.1 = channel;
      return;
   }
   if windows.len() >= MAX {
      windows.remove(0);
   }
   windows.push((window, channel));
}

fn request(
   channel: u64,
   change: Change,
   timeout: Duration,
   redraw: impl FnOnce(),
) -> Result<(), UiRefusal> {
   let (done, reply) = mpsc::channel();
   let change = Arc::new(change);
   PENDING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(Edit {
         channel,
         front: phoenix_runtime::account::current_user(),
         change: Arc::clone(&change),
         done,
         focus: false,
      });
   redraw();
   let outcome = |done: bool| if done { Ok(()) } else { Err(UiRefusal::Failed) };
   if let Ok(done) = reply.recv_timeout(timeout) {
      return outcome(done);
   }
   let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(index) = pending
      .iter()
      .position(|edit| Arc::ptr_eq(&edit.change, &change))
   {
      pending.remove(index);
      return Err(UiRefusal::Failed);
   }
   // The render already claimed this edit. Report its actual outcome, so
   // retrying a timeout can never insert the same text twice.
   drop(pending);
   reply.recv().map_err(|_| UiRefusal::Failed).and_then(outcome)
}

/// The host borrows its String and synchronously copies the selected bytes.
#[repr(C)]
struct BorrowedString {
   capacity: usize,
   bytes:    *const u8,
   len:      usize,
}

type BorrowedInsert = unsafe extern "C" fn(*const u8, *mut c_void, *const BorrowedString);

/// The `&mut dyn FnMut` GPUI's entity update calls with the leased state:
/// the `&str` to insert, which the callback takes, the entity, and the flag
/// it sets once it ran.
#[repr(C)]
struct InsertClosure {
   text:   *mut [usize; 2],
   entity: *const u8,
   ran:    *mut bool,
}

type Update = unsafe extern "C" fn(
   *mut c_void,
   *const u8,
   *const u8,
   usize,
   *mut InsertClosure,
   *const c_void,
);

/// Inserts `text` into the editor `entity` the way the located `insert` does.
///
/// # Safety
///
/// `entity` and `app` are live, on GPUI's thread, with no lease on the
/// entity held.
unsafe fn insert_text(insert: Insert, entity: *const u8, app: *mut c_void, text: &str) -> bool {
   match insert {
      Insert::Borrowed(insert) => {
         let string = BorrowedString {
            capacity: text.len(),
            bytes:    text.as_ptr(),
            len:      text.len(),
         };
         // SAFETY: the located helper borrows the buffer for this call,
         // updates the editor through GPUI and drops its own Context before
         // returning.
         unsafe {
            std::mem::transmute::<usize, BorrowedInsert>(insert)(entity, app, &raw const string);
         }
         true
      },
      Insert::Update {
         update,
         name,
         name_len,
         vtable,
      } => {
         let mut words = [text.as_ptr() as usize, text.len()];
         let mut ran = false;
         let mut closure = InsertClosure {
            text: &raw mut words,
            entity,
            ran: &raw mut ran,
         };
         // SAFETY: the locator checked that the callback behind `vtable`
         // only inserts the closure's `&str`, clones the entity and sets the
         // flag. `name` is the state's type name the update reports panics
         // with.
         unsafe {
            std::mem::transmute::<usize, Update>(update)(
               app,
               entity,
               ptr::with_exposed_provenance(name),
               name_len,
               &raw mut closure,
               ptr::with_exposed_provenance(vtable),
            );
         }
         ran
      },
   }
}

/// Sends the text of the message box to everything waiting to read it.
///
/// # Safety
///
/// `editor` is the live, unleased editor entity of `pane`, and `app` the App
/// that owns it, on GPUI's thread.
unsafe fn answer_reads(pane: *const u8, editor: *const u8, channel: u64, app: *mut c_void) {
   let reads: Vec<_> = READS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .extract_if(.., |read| {
         read.channel == channel && crate::clients::reads_as(pane.addr(), read.front)
      })
      .collect();
   if reads.is_empty() {
      return;
   }
   let mut waiting = Vec::new();
   for read in reads {
      match read.wants {
         Wants::Text(done) => waiting.push(done),
         Wants::Drawn(done) => {
            let _ = done.send(());
         },
      }
   }
   if waiting.is_empty() {
      return;
   }
   // SAFETY: forwarded from the caller.
   if let Some(text) = unsafe { crate::modal::editor_text(app, editor) } {
      for done in waiting {
         let _ = done.send(text.clone());
      }
   }
}

/// # Safety
///
/// Called after the message box was drawn, with this render's pane, channel,
/// Window and Context still live on GPUI's thread.
pub(super) unsafe fn apply(pane: usize, channel: usize, window: usize, cx: usize) {
   let Some(input) = INPUT.get() else { return };
   UI_THREAD.get_or_init(|| thread::current().id());
   record_pane(
      &mut BY_PANE.lock().unwrap_or_else(PoisonError::into_inner),
      pane,
      channel as u64,
   );
   if channel != 0 {
      record_window(window, channel as u64);
      #[cfg(all(x86_desktop, windows))]
      // SAFETY: forwarded from the caller. A drop from another app can leave
      // this window in the background, so it need not be active.
      unsafe {
         crate::chat_files::drawn(pane, channel as u64, window, cx);
      }
   }
   let window = ptr::with_exposed_provenance::<*const usize>(window);
   // SAFETY: the located Rc is owned by the live Window. Its two reference
   // counts precede the activation byte, read on the only thread that sets it.
   let active = unsafe {
      let cell = window.byte_add(input.active).read();
      cell.add(2).cast::<u8>().read()
   };
   #[cfg(windows)]
   let driven = crate::bridge::driving();
   #[cfg(not(windows))]
   let driven = false;
   if active != 1 && !driven {
      return;
   }
   DRAWN.store(channel as u64, Ordering::Relaxed);
   crate::dm_list::opened(Some(channel as u64));
   #[cfg(x86_desktop)]
   // SAFETY: forwarded from the caller; the render returned its leases.
   unsafe {
      super::draft::drawn(pane, channel as u64, cx);
   }
   #[cfg(all(x86_desktop, windows))]
   if PANE.load(Ordering::Relaxed) != pane {
      crate::active_badge::pane_drawn(pane);
   }
   PANE.store(pane, Ordering::Relaxed);
   let pane = ptr::with_exposed_provenance::<u8>(pane);
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::ctrl_enter::message_box_drawn(
      // SAFETY: the pane owns its editor `Entity`, which opens with its id.
      unsafe { pane.add(input.editor).cast::<u64>().read_unaligned() },
      LIST_DRAWN.get(),
   );
   let cx = ptr::with_exposed_provenance::<*mut c_void>(cx);
   // SAFETY: the pane owns this editor entity, unleased now that its render
   // has returned, and the Context still borrows the App.
   unsafe { answer_reads(pane, pane.add(input.editor), channel as u64, cx.read()) };
   let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
   if !pending.iter().any(|edit| edit.channel == channel as u64) {
      return;
   }
   let edits: Vec<_> = pending
      .extract_if(.., |edit| {
         edit.channel == channel as u64
            && (edit.focus || crate::clients::reads_as(pane.addr(), edit.front))
      })
      .collect();
   drop(pending);
   // SAFETY: the pane owns this editor entity. Its render has returned and
   // released its child leases. The Context still borrows the App.
   let (editor, app) = unsafe { (pane.add(input.editor), cx.read()) };
   let mut changed = false;
   let mut focus = false;
   for edit in edits {
      #[cfg(x86_desktop)]
      if let Change::Reply(change) = *edit.change {
         // SAFETY: as above, with the pane's own Context.
         let done = unsafe {
            crate::reply_commands::change(pane.cast_mut(), channel as u64, cx.addr(), change)
         };
         changed |= done;
         let _ = edit.done.send(done);
         continue;
      }
      // SAFETY: as above, one edit at a time on GPUI's thread.
      let done = unsafe { run(&edit.change, editor, app, input.insert) };
      changed |= done;
      if done {
         focus |= edit.focus;
      }
      let _ = edit.done.send(done);
   }
   #[cfg(x86_desktop)]
   if changed {
      // SAFETY: as above.
      unsafe { super::draft::drawn(pane.addr(), channel as u64, cx.addr()) };
   }
   #[cfg(not(x86_desktop))]
   let _ = changed;
   #[cfg(any(x86_desktop, target_os = "macos"))]
   if focus {
      // SAFETY: the live Window this render draws into, on GPUI's thread, and
      // the pane's editor `Entity`, which opens with its id.
      unsafe {
         crate::ctrl_enter::focus(
            window.cast_mut().cast::<u8>(),
            editor.cast::<u64>().read_unaligned(),
         );
      }
   }
   // Linux arm64 has no rich text focus to give.
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   let _ = focus;
}

/// Inserts `text` into the editor `entity` in place of `picked`, even when
/// something else is picked by now. Once `picked` is gone it goes to the text
/// cursor.
///
/// # Safety
///
/// `entity` is a live `Entity<RichTextState>` nothing leases and `app` its
/// App, on GPUI's thread.
#[cfg(all(x86_desktop, windows))]
pub unsafe fn insert_over(
   entity: *const u8,
   app: *mut c_void,
   text: &str,
   picked: &crate::modal::field_keys::Picked,
) -> bool {
   use super::draft;
   // SAFETY: forwarded from the caller. The offsets are where a `str` in the
   // live state's text starts and ends, so char boundaries of it.
   unsafe {
      let state = draft::editor_state_of(entity, app.cast());
      if !state.is_null()
         && !draft::composing(state)
         && draft::text_of(state).is_some_and(|(now, ..)| picked.is_in(&now))
      {
         draft::select(state, picked.at.start, picked.at.end);
      }
   }
   INPUT
      .get()
      // SAFETY: forwarded from the caller.
      .is_some_and(|input| unsafe { insert_text(input.insert, entity, app, text) })
}

/// The words of an `Entity<RichTextState>` or its `WeakEntity`: its id, then
/// GPUI's weak count of its entities and the type.
#[cfg(x86_desktop)]
pub type EditorEntity = [u64; phoenix_sigs::layout::ENTITY / 8];

/// What every editor's `Entity` holds beside its id, the same for all of them
/// and live as long as the App.
#[cfg(x86_desktop)]
static EDITOR_KIND: OnceLock<EditorEntity> = OnceLock::new();

/// Keeps what the live `editor` has in common with the others.
#[cfg(x86_desktop)]
pub fn met_editor(editor: EditorEntity) {
   let _ = EDITOR_KIND.set(editor);
}

/// The `Entity` of the editor `id`, `None` before any editor was met.
#[cfg(x86_desktop)]
fn editor_entity(id: u64) -> Option<EditorEntity> {
   let mut entity = *EDITOR_KIND.get()?;
   entity[0] = id;
   Some(entity)
}

/// Runs `change` on the editor whose entity id is `id`, one of a field beside
/// the message box.
///
/// # Safety
///
/// `app` is the App that had `id`, on GPUI's thread, and nothing leases it.
#[cfg(x86_desktop)]
pub(super) unsafe fn change_editor(change: &Change, id: u64, app: *mut c_void) -> bool {
   let Some(input) = INPUT.get() else { return false };
   // The insertion clones the entity, weak count and all, not only its id.
   let Some(entity) = editor_entity(id) else {
      return false;
   };
   let entity = &raw const entity;
   // `run` finds the state through the editor's address.
   let _ = entity.expose_provenance();
   // SAFETY: a whole `Entity` with the weak count the App keeps alive. The
   // state is looked up before anything is inserted, so an id that is gone
   // changes nothing.
   unsafe {
      if super::draft::editor_state_of(entity.cast(), app.cast()).is_null() {
         return false;
      }
      run(change, entity.cast(), app, input.insert)
   }
}

/// Runs `change` on the pane's editor, answering whether it did.
///
/// # Safety
///
/// `editor` is a live pane's editor `Entity` and `app` its App, on GPUI's
/// thread after the pane's render released its leases.
unsafe fn run(change: &Change, editor: *const u8, app: *mut c_void, insert: Insert) -> bool {
   if let Change::Insert(text) = change {
      // SAFETY: forwarded from the caller.
      return unsafe { insert_text(insert, editor, app, text) };
   }
   #[cfg(x86_desktop)]
   {
      use super::draft;
      let Some(offset) = editor_offset() else { return false };
      let pane = editor.addr() - offset;
      let app = app.cast::<u8>();
      // SAFETY: the pane is live and its editor not leased.
      let state = unsafe { draft::state(pane, app) };
      // SAFETY: a live state the lookup just answered.
      if state.is_null() || unsafe { draft::composing(state) } {
         return false;
      }
      // SAFETY: as above.
      let Some((current, ..)) = (unsafe { draft::text_of(state) }) else {
         return false;
      };
      let (range, text, after) = match change {
         Change::Insert(_) | Change::Reply(_) => unreachable!("run above"),
         Change::Replace { start, end, text } => {
            let (Some(start), Some(end)) = (draft::byte_at(&current, *start), draft::byte_at(&current, *end))
            else {
               return false;
            };
            if start > end {
               return false;
            }
            ((start, end), text, None)
         },
         Change::Set { text, selection } => ((0, current.len()), text, *selection),
      };
      // SAFETY: char boundaries of the live state's text.
      unsafe { draft::select(state, range.0, range.1) };
      // SAFETY: forwarded from the caller.
      if !unsafe { insert_text(insert, editor, app.cast(), text) } {
         return false;
      }
      if let Some((start, end)) = after {
         // SAFETY: GPUI's insert returned the editor.
         let state = unsafe { draft::state(pane, app) };
         if state.is_null() {
            return true;
         }
         // SAFETY: as above.
         let Some((now, ..)) = (unsafe { draft::text_of(state) }) else {
            return true;
         };
         if let (Some(start), Some(end)) = (draft::byte_at(&now, start), draft::byte_at(&now, end))
            && start <= end
         {
            // SAFETY: char boundaries of the live state's text.
            unsafe { draft::select(state, start, end) };
         }
      }
      true
   }
   #[cfg(not(x86_desktop))]
   false
}

#[cfg(all(test, x86_desktop))]
mod tests {
   use super::{
      editor_entity,
      met_editor,
      record_pane,
   };

   #[test]
   fn an_editor_is_made_whole_from_another() {
      assert_eq!(editor_entity(9), None);
      met_editor([7, 1, 2, 3]);
      assert_eq!(editor_entity(9), Some([9, 1, 2, 3]));
   }

   #[test]
   fn each_pane_keeps_its_own_channel() {
      let mut panes = Vec::new();
      for _ in 0..3 {
         record_pane(&mut panes, 1, 10);
         record_pane(&mut panes, 2, 20);
      }
      assert_eq!(panes, [(1, 10), (2, 20)]);
      record_pane(&mut panes, 1, 11);
      assert_eq!(panes, [(2, 20), (1, 11)]);
      for pane in 3..40 {
         record_pane(&mut panes, pane, 5);
         record_pane(&mut panes, 1, 11);
      }
      assert_eq!(panes.len(), 32);
      assert_eq!(panes.last(), Some(&(1, 11)));
      record_pane(&mut panes, 1, 0);
      assert_eq!((panes.len(), panes.last()), (31, Some(&(39, 5))));
   }
}
