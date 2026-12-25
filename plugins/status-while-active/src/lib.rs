//! Port of Equicord's StatusWhileActive by smuki.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/statusWhileActive.desktop

mod status;

use std::cell::{
   Cell as Flag,
   RefCell,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      OwnVoice,
      Payload,
      Subscription,
      own_voice_state,
      subscribe,
   },
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
};
use sunbird_sdk::Event;

const CHANNEL_STATUS: &str = "VOICE_CHANNEL_STATUS_UPDATE";

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Status {
   #[choice(value = "online", label = "Online")]
   Online,
   #[choice(value = "idle", label = "Idle")]
   Idle,
   #[choice(value = "dnd", label = "Do Not Disturb")]
   DoNotDisturb,
   #[choice(value = "invisible", label = "Invisible")]
   Invisible,
}

impl Status {
   const fn name(self) -> &'static str {
      match self {
         Self::Online => "online",
         Self::Idle => "idle",
         Self::DoNotDisturb => "dnd",
         Self::Invisible => "invisible",
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "statusToSet",
      title = "Status To Set",
      description = "Status to set while in a voice channel.",
      default = Status::DoNotDisturb
   )]
   status_to_set: Status,
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   /// The account is in a voice channel.
   static IN_VOICE: Flag<bool> = const { Flag::new(false) };
   /// The status to go back to outside voice.
   static SAVED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Whether the account is in a voice channel already, as when the plugin is
/// turned on during a call.
fn in_voice_now() -> bool {
   matches!(own_voice_state(), OwnVoice::Joined(_))
}

fn items(json: &Value, key: &str) -> Vec<Value> {
   json.get(key).map(|list| list.items()).unwrap_or_default()
}

/// Follows the voice `states`, and tells whether one is the account's own.
fn follow(states: &[Value], me: Option<u64>) -> bool {
   let id = |state: &Value, key| state.get(key).and_then(|id| id.unsigned());
   let own = states
      .iter()
      .find(|state| me.is_some() && id(state, "user_id") == me);
   if let Some(own) = own {
      IN_VOICE.set(id(own, "channel_id").is_some());
   }
   own.is_some()
}

async fn update() {
   let Some(status) = status::current().await else {
      return;
   };
   let wanted = Options::load().status_to_set.name();
   if IN_VOICE.get() {
      if status != wanted {
         SAVED.set(Some(status));
         status::set(wanted).await;
      }
      return;
   }
   let saved = SAVED.with_borrow_mut(|saved| saved.take_if(|saved| *saved != wanted));
   if let Some(saved) = saved {
      status::set(&saved).await;
   }
}

struct StatusWhileActive;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_write],
   description: "Automatically updates your online status when in a voice channel.",
   version: "1.0.1",
   min_sunbird: "2026.12.24.1700",
   author: "smuki",
)]
impl Plugin for StatusWhileActive {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![
         subscribe(0, Event::VoiceStateUpdate.name(), all)?,
         subscribe(0, Event::UserSettingsProtoUpdate.name(), all)?,
      ];
      for event in [
         Event::VoiceStateUpdateBatch.name(),
         Event::Ready.name(),
         Event::ReadySupplemental.name(),
         CHANNEL_STATUS,
      ] {
         match subscribe(0, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      HOOKS.set(hooks);
      IN_VOICE.set(in_voice_now());
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let event = payload.event();
      let json = payload.json();
      if event == Event::UserSettingsProtoUpdate.name() {
         let _ = status::updated(&json);
         return;
      }
      if event == Event::Ready.name() || event == Event::ReadySupplemental.name() {
         let me = json
            .get("user")
            .and_then(|user| user.get("id")?.unsigned())
            .or_else(current_user);
         if event == Event::Ready.name() {
            IN_VOICE.set(false);
         }
         for guild in items(&json, "guilds") {
            follow(&items(&guild, "voice_states"), me);
         }
         return;
      }
      let asked = if event == Event::VoiceStateUpdateBatch.name() {
         follow(&items(&json, "voice_states"), current_user())
      } else if event == CHANNEL_STATUS {
         true
      } else {
         follow(&[json], current_user())
      };
      if asked {
         update().await;
      }
   }

   async fn account_switched(_user: u64) {
      status::forget();
      IN_VOICE.set(in_voice_now());
      SAVED.set(None);
   }
}
