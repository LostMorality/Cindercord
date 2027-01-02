//! Opens channels and messages in the main window through Discord's own link
//! opener, and tells plugins when another channel is open.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   atomic::{
      AtomicBool,
      Ordering,
   },
   mpsc,
};
use std::time::Duration;

use phoenix_runtime::Surface;

/// `(channel, guild)` as `Platform::here` gives them.
type Spot = (Option<String>, Option<String>);

/// The spot last told to plugins.
static SHOWN: Mutex<Option<Spot>> = Mutex::new(None);
static WATCHED: AtomicBool = AtomicBool::new(false);

const KIND: &str = "channel-changed";

/// Starts telling of channels other than the one open now.
pub fn watch() {
   // A second listener keeps what the first was last told of.
   if WATCHED.load(Ordering::Acquire) {
      return;
   }
   let here = here();
   crate::dm_list::opened(channel_of(&here));
   *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(here);
   WATCHED.store(true, Ordering::Release);
}

/// Stops when nothing listens any more.
pub fn unwatch() {
   if !crate::surfaces::any(Surface::Window, KIND) && !crate::dm_list::follows() {
      WATCHED.store(false, Ordering::Release);
   }
}

fn channel_of((channel, _): &Spot) -> Option<u64> {
   channel.as_deref()?.parse().ok()
}

fn here() -> Spot {
   phoenix_runtime::platform().map_or_default(|platform| {
      let here = platform.here();
      (here.channel, here.guild)
   })
}

/// The main window drew, as it does whenever another page or channel opens.
pub fn drawn() {
   static WORKER: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
   if !WATCHED.load(Ordering::Acquire) {
      return;
   }
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::sync_channel::<()>(1);
      let _ = std::thread::Builder::new()
         .name("sunbird-channels".to_owned())
         .spawn(move || follow(&rx));
      tx
   });
   let _ = worker.try_send(());
}

/// Looks for another channel after each draw, and twice more since Discord
/// writes down which one is open a moment after it shows it.
fn follow(draws: &mpsc::Receiver<()>) {
   const LOOKS: [Duration; 3] = [
      Duration::ZERO,
      Duration::from_millis(150),
      Duration::from_millis(400),
   ];
   while draws.recv().is_ok() {
      for wait in LOOKS {
         std::thread::sleep(wait);
         if !WATCHED.load(Ordering::Acquire) {
            break;
         }
         let now = here();
         let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
         if shown.as_ref() == Some(&now) {
            continue;
         }
         crate::dm_list::opened(channel_of(&now));
         let payload = payload(&now);
         *shown = Some(now);
         drop(shown);
         crate::surfaces::emit(Surface::Window, KIND, &payload);
      }
   }
}

fn payload((channel, guild): &Spot) -> String {
   serde_json::json!({ "channel": channel, "guild": guild }).to_string()
}

/// A `discord://-/channels/` link's server, channel and message.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "opened by link there"))]
fn parsed(url: &str) -> Option<(Option<u64>, u64, Option<u64>)> {
   let path = url.strip_prefix("discord://-/channels/")?;
   let mut parts = path.split('/');
   let guild = match parts.next()? {
      "@me" => None,
      guild => Some(guild.parse().ok()?),
   };
   let channel = parts.next()?.parse().ok()?;
   let message = match parts.next() {
      Some(message) => Some(message.parse().ok()?),
      None => None,
   };
   parts.next().is_none().then_some((guild, channel, message))
}

#[cfg(x86_desktop)]
pub use native::{
   install,
   open,
};

#[cfg(x86_desktop)]
mod native {
   use std::{
      ffi::c_void,
      sync::OnceLock,
   };

   use phoenix_sigs::locate::navigation::OpenChannel;

   type Opener = unsafe extern "C" fn(
      *mut c_void,
      usize,
      u64,
      u64,
      usize,
      u64,
      *mut c_void,
      *const c_void,
   );
   type ModeOpener = unsafe extern "C" fn(
      *mut c_void,
      usize,
      u64,
      u64,
      usize,
      u64,
      usize,
      *mut c_void,
      *const c_void,
   );

   static OPEN: OnceLock<OpenChannel> = OnceLock::new();

   pub fn install(ix: &crate::located::LazyIndex<'_>) {
      match crate::located::OPEN_CHANNEL.get(ix) {
         Ok(found) => {
            let _ = OPEN.set(found);
         },
         Err(err) => log::warn!("navigate: {err}, channel links go through the system"),
      }
   }

   /// Asks Discord's own window to open the channel link `url`. `false` where
   /// that can't be done from here, and `instead` runs when it turns out so
   /// on Discord's thread.
   pub fn open(url: &str, instead: impl FnOnce() + Send + 'static) -> bool {
      let (Some(&found), Some((guild, channel, message))) = (OPEN.get(), super::parsed(url))
      else {
         return false;
      };
      if !crate::modal::leases() {
         return false;
      }
      crate::redraw::with_app(Box::new(move |app: *mut c_void| {
         // The opener reads through its window for some pages, so none will do.
         let window = crate::modal::last_window();
         // SAFETY: `app` is the live App inside an update on the UI thread,
         // the workspace is leased to the closure, and the opener takes these
         // words by the locator's arity. `window` last drew that workspace,
         // which only it holds, and stays in its box while no update has it.
         let ran = !window.is_null() && unsafe {
            crate::modal::with_workspace(app, &mut |workspace, cx| {
               let (in_guild, guild_id) = (usize::from(guild.is_some()), guild.unwrap_or(0));
               let (at, id) = (usize::from(message.is_some()), message.unwrap_or(0));
               if found.mode {
                  let open = std::mem::transmute::<usize, ModeOpener>(found.func);
                  open(workspace, in_guild, guild_id, channel, at, id, 0, window, cx);
               } else {
                  let open = std::mem::transmute::<usize, Opener>(found.func);
                  open(workspace, in_guild, guild_id, channel, at, id, window, cx);
               }
            })
         };
         if !ran {
            std::thread::spawn(instead);
         }
      }))
   }
}

#[cfg(test)]
mod tests {
   use super::{
      parsed,
      payload,
   };

   #[test]
   fn channel_links_are_read_whole() {
      assert_eq!(parsed("discord://-/channels/@me/5"), Some((None, 5, None)));
      assert_eq!(parsed("discord://-/channels/1/5/9"), Some((Some(1), 5, Some(9))));
      assert_eq!(parsed("discord://-/channels/1/5/9/2"), None);
      assert_eq!(parsed("discord://-/channels/1"), None);
      assert_eq!(parsed("discord://-/users/1"), None);
   }

   #[test]
   fn a_page_without_a_channel_is_told_as_null() {
      assert_eq!(payload(&(None, None)), r#"{"channel":null,"guild":null}"#);
      assert_eq!(
         payload(&(Some("5".to_owned()), None)),
         r#"{"channel":"5","guild":null}"#
      );
   }
}
