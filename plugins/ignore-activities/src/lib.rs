//! Port of Vencord's IgnoreActivities by Nuckyz and Cookie.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/ignoreActivities

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::gateway_send_handler::Verdict;
use sunbird::plugin::{
   discord_write::command,
   gateway_send::{
      SendHook,
      intercept,
   },
   host::{
      defer,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
};
use sunbird_sdk::SendOp;

/// The details of the status the host sets for a moment to have Discord send
/// its presence again, for `publish_presence`. Nobody is to see it.
const REFRESH: &str = "presence-refresh";
/// Typing in the list settles before Discord is asked for its presence.
const SETTLE_MS: u32 = 600;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Presence,
   Recalculate,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum FilterMode {
   #[choice(value = "0", label = "Whitelist")]
   Whitelist,
   #[choice(value = "1", label = "Blacklist")]
   Blacklist,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "listMode",
      title = "List Mode",
      description = "Change the mode of the filter list",
      default = FilterMode::Whitelist
   )]
   list_mode:        FilterMode,
   #[setting(
      key = "idsList",
      title = "Filter List",
      description = "Comma separated list of activity IDs to filter (Useful for filtering \
                     specific RPC activities and CustomRPC",
      default = "",
      multiline
   )]
   ids_list:         String,
   #[setting(
      key = "ignorePlaying",
      title = "Ignore Playing",
      description = "Ignore all playing activities (These are usually game and RPC activities)",
      default = false
   )]
   ignore_playing:   bool,
   #[setting(
      key = "ignoreStreaming",
      title = "Ignore Streaming",
      description = "Ignore all streaming activities",
      default = false
   )]
   ignore_streaming: bool,
   #[setting(
      key = "ignoreListening",
      title = "Ignore Listening",
      description = "Ignore all listening activities (These are usually Spotify activities)",
      default = false
   )]
   ignore_listening: bool,
   #[setting(
      key = "ignoreWatching",
      title = "Ignore Watching",
      description = "Ignore all watching activities",
      default = false
   )]
   ignore_watching:  bool,
   #[setting(
      key = "ignoreCompeting",
      title = "Ignore Competing",
      description = "Ignore all competing activities (These are normally special game activities)",
      default = false
   )]
   ignore_competing: bool,
}

impl Options {
   fn ignores(&self, kind: Option<u64>, application: Option<&str>) -> bool {
      if application.is_some_and(|id| !id.is_empty() && self.lists(id)) {
         return self.list_mode == FilterMode::Blacklist;
      }
      match kind {
         Some(0) => self.ignore_playing,
         Some(1) => self.ignore_streaming,
         Some(2) => self.ignore_listening,
         Some(3) => self.ignore_watching,
         Some(5) => self.ignore_competing,
         _ => false,
      }
   }

   fn lists(&self, id: &str) -> bool {
      self.ids_list.split(',').any(|listed| listed.trim() == id)
   }
}

thread_local! {
   static FRAMES: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   static REVISION: Cell<u64> = const { Cell::new(0) };
   static WARNED: Cell<bool> = const { Cell::new(false) };
}

/// Presence update `data` without the ignored activities, or None when it has
/// none of them.
fn filtered(data: &str) -> Option<String> {
   let value = Value::parse(data)?;
   let all = value.get("activities")?.items();
   let options = Options::load();
   let kept = all
      .iter()
      .filter(|activity| {
         let text = |key: &str| activity.get(key).and_then(|value| value.text());
         text("details").as_deref() != Some(REFRESH)
            && !options.ignores(
               activity.get("type").and_then(|kind| kind.unsigned()),
               text("application_id").as_deref(),
            )
      })
      .map(Value::to_text)
      .collect::<Vec<_>>();
   if kept.len() == all.len() {
      return None;
   }
   value
      .set("activities", &format!("[{}]", kept.join(",")))
      .then(|| value.to_text())
}

/// Has Discord send its presence again, unless a newer change does.
async fn recalculate(revision: u64) {
   sleep(SETTLE_MS).await;
   if REVISION.get() != revision {
      return;
   }
   let asked = command("publish_presence".to_owned(), "{}".to_owned()).await;
   if let Err(err) = asked
      && !WARNED.replace(true)
   {
      write(
         Level::Info,
         &format!("applies with the next presence update: {err}"),
      );
   }
}

struct IgnoreActivities;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [gateway_send, discord_write],
   description: "Ignore activities from showing up on your status ONLY. You can configure which \
                 ones are ignored using the general settings below",
   version: "1.0.0",
   min_sunbird: "2026.12.19.2012",
   author: "Nuckyz, Cookie",
)]
impl Plugin for IgnoreActivities {
   async fn init() -> Result<(), String> {
      let hook = intercept(Hook::Presence.into(), SendOp::PresenceUpdate.op())
         .map_err(|err| format!("can't filter presence updates: {err:?}"))?;
      FRAMES.set(Some(hook));
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      let revision = REVISION.get() + 1;
      REVISION.set(revision);
      defer(Hook::Recalculate.into(), revision);
   }

   async fn deferred(tag: Hook, revision: u64) {
      if tag == Hook::Recalculate {
         recalculate(revision).await;
      }
   }

   fn gateway_send(_tag: Hook, _op: u32, data: String) -> Verdict {
      filtered(&data).map_or(Verdict::Keep, Verdict::Replace)
   }
}
