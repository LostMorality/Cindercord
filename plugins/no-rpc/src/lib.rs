use std::cell::RefCell;

use sunbird::plugin::{
   log::{
      Level,
      write,
   },
   tweaks::{
      Held,
      take,
   },
};
use sunbird_sdk::Tweak;

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

struct NoRpc;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Disables Discord's RPC server.",
   version: "1.0.0",
   author: "Cyn",
   restart: true,
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for NoRpc {
   async fn init() -> Result<(), String> {
      match take(Tweak::NoRpc.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Discord's RPC server can't be disabled here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
