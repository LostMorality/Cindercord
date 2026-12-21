//! Has Discord send its presence again, for `publish_presence`.
//!
//! Discord no longer has a command for it, but it sends its presence whenever
//! a game's status changes over its local RPC pipe. So this sets a status
//! there the way a game does and takes it off again. Plugins drop the status
//! named [`MARK`] from the frame, so nobody sees it.

use std::{
   fs::{
      File,
      OpenOptions,
   },
   io::{
      self,
      Read,
      Write,
   },
   os::windows::io::AsRawHandle as _,
   sync::{
      Mutex,
      PoisonError,
   },
   thread,
   time::Duration,
};

use phoenix_runtime::discord::DiscordError;
use serde_json::json;

/// The details of the status set for a moment.
const MARK: &str = "presence-refresh";
/// An application Discord knows, for a status without one of its own.
const APPLICATION: &str = "1108588077900898414";
/// How many pipes Discord's clients number, one each.
const PIPES: u32 = 10;
/// The largest answer read, over any Discord gives here.
const MAX_ANSWER: u32 = 1 << 20;
/// How long the status stays, for Discord to notice it.
const SHOWN: Duration = Duration::from_millis(1500);
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;

/// Held while a status is up, so two never overlap.
static BUSY: Mutex<()> = Mutex::new(());

#[link(name = "kernel32")]
unsafe extern "system" {
   fn GetNamedPipeServerProcessId(pipe: *mut std::ffi::c_void, id: *mut u32) -> i32;
}

/// Sets a status as `application`, or a stand-in when it is not one, and takes
/// it off again. Blocks until then.
pub fn refresh(application: &str) -> Result<(), DiscordError> {
   let _busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
   let mut pipe = own_pipe().ok_or(DiscordError::NotInBuild {
      what: "Discord's local RPC pipe",
   })?;
   let failed = |err: io::Error| DiscordError::Network {
      path:    "discord-ipc".to_owned(),
      message: err.to_string(),
   };
   if !greet(&mut pipe, application).map_err(failed)? {
      pipe = own_pipe().ok_or(DiscordError::NotInBuild {
         what: "Discord's local RPC pipe",
      })?;
      if !greet(&mut pipe, APPLICATION).map_err(failed)? {
         return Err(failed(io::Error::other("Discord refused the application")));
      }
   }
   let status = json!({
      "cmd": "SET_ACTIVITY",
      "args": { "pid": std::process::id(), "activity": { "details": MARK } },
      "nonce": MARK,
   });
   send(&mut pipe, FRAME, &status).map_err(failed)?;
   receive(&mut pipe).map_err(failed)?;
   thread::sleep(SHOWN);
   Ok(())
}

/// Whether Discord takes the connection as `application`.
fn greet(pipe: &mut (impl Read + Write), application: &str) -> io::Result<bool> {
   send(pipe, HANDSHAKE, &json!({ "v": 1, "client_id": application }))?;
   Ok(receive(pipe)? == FRAME)
}

/// The pipe this very process serves, as every running Discord has one.
fn own_pipe() -> Option<File> {
   (0..PIPES).find_map(|at| {
      let pipe = OpenOptions::new()
         .read(true)
         .write(true)
         .open(format!(r"\\.\pipe\discord-ipc-{at}"))
         .ok()?;
      let mut server = 0;
      // SAFETY: the handle is an open pipe's, and `server` outlives the call.
      let read = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &raw mut server) };
      (read != 0 && server == std::process::id()).then_some(pipe)
   })
}

/// Writes one frame: its kind and length, then its JSON.
fn send(pipe: &mut impl Write, kind: u32, body: &serde_json::Value) -> io::Result<()> {
   let body = body.to_string();
   let len = u32::try_from(body.len()).map_err(io::Error::other)?;
   let mut frame = Vec::with_capacity(8 + body.len());
   frame.extend_from_slice(&kind.to_le_bytes());
   frame.extend_from_slice(&len.to_le_bytes());
   frame.extend_from_slice(body.as_bytes());
   pipe.write_all(&frame)
}

/// Reads one frame whole and gives its kind.
fn receive(pipe: &mut impl Read) -> io::Result<u32> {
   let mut word = [0; 4];
   pipe.read_exact(&mut word)?;
   let kind = u32::from_le_bytes(word);
   pipe.read_exact(&mut word)?;
   let len = u32::from_le_bytes(word);
   if len > MAX_ANSWER {
      return Err(io::Error::other("the answer is too long"));
   }
   io::copy(&mut pipe.take(u64::from(len)), &mut io::sink())?;
   Ok(kind)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn frames_read_back() {
      let mut pipe = Vec::new();
      send(&mut pipe, FRAME, &json!({ "a": 1 })).unwrap();
      send(&mut pipe, 2, &json!(null)).unwrap();
      let mut read = pipe.as_slice();
      assert_eq!(receive(&mut read).unwrap(), FRAME);
      assert_eq!(receive(&mut read).unwrap(), 2);
      assert!(receive(&mut read).is_err());
   }

   #[test]
   fn refuses_an_endless_answer() {
      let mut frame = FRAME.to_le_bytes().to_vec();
      frame.extend_from_slice(&u32::MAX.to_le_bytes());
      assert!(receive(&mut frame.as_slice()).is_err());
   }
}
