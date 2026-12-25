//! The local RPC server the `no-rpc` tweak keeps from starting.
//!
//! One async block per account opens the first free `discord-ipc` pipe or
//! socket and the first free RPC port, then serves both. Discord boxes it, so
//! its `Future::poll` sits in a vtable. Where neither opens it logs that the
//! account has no local RPC and is `Ready(())`, which Discord copes with, so
//! the runtime answers the same before the block runs.

use crate::{
   Found,
   index::Index,
   locate::http::vtable_slots,
};

/// Logged where neither a pipe nor a port is free.
const NO_RPC: &[u8] = b"rpc: every discord-ipc slot and RPC port is taken";
/// Logged where only a pipe is.
const NO_PORT: &[u8] = b"rpc: ports 6463-6472 are taken";

/// The largest future taken for the server's.
const MOST_FUTURE: usize = 0x1_0000;

/// The server's `Future::poll`, `fn(this, cx) -> Poll<()>`.
pub fn server_poll(ix: &Index<'_>) -> Found<usize> {
   ix.literal(NO_RPC)
      .and(&ix.literal(NO_PORT))
      .filter(|func| !vtable_slots(ix.image, func.start, 1..=MOST_FUTURE).is_empty())
      .one("local RPC server's Future::poll")
      .map(|func| func.start)
}
