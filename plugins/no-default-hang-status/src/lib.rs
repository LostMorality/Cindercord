use std::cell::RefCell;

use exports::sunbird::plugin::gateway_send_handler::FrameVerdict;
use sunbird::plugin::{
   gateway_send::{
      FrameHook,
      hook_frames,
   },
   json::{
      Kind,
      Value,
   },
};

/// The gateway's presence update.
const PRESENCE_UPDATE: u32 = 3;
/// The activity type Discord gives a hang status.
const HANG_STATUS: u64 = 6;
const HANG_STATUS_NAME: &str = "Hang Status";

thread_local! {
   static HOOK: RefCell<Option<FrameHook>> = const { RefCell::new(None) };
}

fn is_hang_status(activity: &Value) -> bool {
   activity.get("type").and_then(|kind| kind.unsigned()) == Some(HANG_STATUS)
      || activity.get("name").and_then(|name| name.text()).as_deref() == Some(HANG_STATUS_NAME)
}

/// The presence without its hang status, or `None` when it had none.
fn strip(data: &str) -> Option<String> {
   let presence = Value::parse(data)?;
   let activities = presence.get("activities")?;
   if activities.kind() != Kind::Array {
      return None;
   }
   let items = activities.items();
   let kept = items
      .iter()
      .filter(|activity| !is_hang_status(activity))
      .map(Value::to_text)
      .collect::<Vec<_>>();
   if kept.len() == items.len() {
      return None;
   }
   if !presence.set("activities", &format!("[{}]", kept.join(","))) {
      return None;
   }
   Some(presence.to_text())
}

struct NoDefaultHangStatus;

#[sunbird_sdk::plugin(
   grants: [gateway_send],
   description: "Keeps the hang status Discord sets for you out of your presence, by taking it out of the presence updates the client sends",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for NoDefaultHangStatus {
   async fn init() -> Result<(), String> {
      let hook = hook_frames(0, PRESENCE_UPDATE)?;
      HOOK.set(Some(hook));
      Ok(())
   }

   fn gateway_frame(_tag: u32, op: u32, data: String) -> FrameVerdict {
      if op != PRESENCE_UPDATE {
         return FrameVerdict::Keep;
      }
      strip(&data).map_or(FrameVerdict::Keep, FrameVerdict::Replace)
   }
}
