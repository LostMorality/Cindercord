//! Spotify's player is read and told over its web API with the access token
//! Discord gives its own client for the connected account, as in Music
//! Controls.

mod spotify;

use std::cell::Cell;

use sunbird::plugin::{
   gateway::{
      Filter,
      OwnVoice,
      Payload,
      Subscription,
      own_voice_state,
      subscribe,
   },
   host::{
      defer,
      sleep,
   },
   ipc::{
      self,
      Target,
   },
   log::{
      Level,
      write,
   },
};
use sunbird_sdk::Event;

const SESSIONS_REPLACE: &str = "SESSIONS_REPLACE";
const CONNECTIONS_UPDATE: &str = "USER_CONNECTIONS_UPDATE";
const TICK_MS: u32 = 500;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Follow,
   Voice,
   Sessions,
   Connections,
   Paused,
}

#[derive(sunbird_sdk::Settings)]
#[expect(dead_code, reason = "the host reads the other switches itself")]
struct Options {
   #[setting(
      key = "keepPlayingInVoice",
      title = "No auto-pause",
      description = "Keep Spotify playing after 30 seconds of talking in voice",
      default = true,
      tweak = SpotifyKeepPlayingInVoice
   )]
   keep_playing_in_voice:   bool,
   #[setting(
      key = "keepActivityWhenIdle",
      title = "Keep activity while idle",
      description = "Keep showing what you listen to when you go idle",
      default = false,
      tweak = SpotifyKeepActivityWhenIdle
   )]
   keep_activity_when_idle: bool,
   #[setting(
      key = "premium",
      title = "Free Listen Along",
      description = "Treat your Spotify account as Premium so Listen Along works on a free one",
      default = true,
      tweak = SpotifyPremium
   )]
   premium:                 bool,
   #[setting(
      key = "resumeOnPhone",
      title = "Resume on phone calls",
      description = "Start Spotify again when Discord on your phone pauses it during a call",
      default = true
   )]
   resume_on_phone:         bool,
}

/// What stays registered while the plugin runs.
struct Held {
   _hooks:  Vec<Subscription>,
   _paused: Option<ipc::Subscription>,
}

thread_local! {
   static HELD: Cell<Option<Held>> = const { Cell::new(None) };
   static WANTED: Cell<bool> = const { Cell::new(false) };
   static FOLLOWING: Cell<bool> = const { Cell::new(false) };
}

/// Whether a pause is to be undone now: the account in front is in a call on
/// another device.
fn applies() -> bool {
   WANTED.get() && matches!(own_voice_state(), OwnVoice::Joined(state) if !state.this_client)
}

/// Starts following the player, or forgets it once the call is over.
fn update() {
   if !applies() {
      spotify::forget();
   } else if !FOLLOWING.get() {
      defer(Hook::Follow.into(), 0);
   }
}

async fn follow() {
   if FOLLOWING.replace(true) {
      return;
   }
   while applies() {
      if spotify::due() {
         spotify::check().await;
      }
      sleep(TICK_MS).await;
   }
   FOLLOWING.set(false);
   spotify::forget();
}

struct SpotifyTweaks;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [gateway, discord_read, http, ipc],
   id: "cindercord.spotify-tweaks",
   description: "Keeps Spotify playing while you talk in voice, here or on your phone, keeps its activity while you are idle and lets free accounts use Listen Along",
   version: "0.4.0-cc.1",
   min_sunbird: "2027.01.02.0130",
   author: "spikers",
)]
impl Plugin for SpotifyTweaks {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [
         (Hook::Voice, Event::Ready.name()),
         (Hook::Voice, Event::VoiceStateUpdate.name()),
         (Hook::Voice, Event::VoiceStateUpdateBatch.name()),
         (Hook::Sessions, SESSIONS_REPLACE),
         (Hook::Connections, CONNECTIONS_UPDATE),
      ]
      .into_iter()
      .filter_map(|(hook, event)| {
         subscribe(hook.into(), event, all)
            .map_err(|err| write(Level::Info, &format!("no {event}: {}", err.name())))
            .ok()
      })
      .collect();
      let controls = Target {
         plugin:  "cindercord.music-controls".to_owned(),
         service: "spotify".to_owned(),
         version: "^1".to_owned(),
      };
      let paused = ipc::subscribe(Hook::Paused.into(), &controls, "paused")
         .map_err(|err| write(Level::Info, &format!("no word from Music Controls: {err:?}")))
         .ok();
      HELD.set(Some(Held {
         _hooks:  hooks,
         _paused: paused,
      }));
      WANTED.set(Options::load().resume_on_phone);
      update();
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      WANTED.set(options.resume_on_phone);
      update();
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag == Hook::Follow {
         follow().await;
      }
   }

   async fn gateway_event(tag: Hook, _payload: &Payload) {
      match tag {
         Hook::Voice => update(),
         Hook::Sessions => spotify::changed(),
         Hook::Connections => spotify::linked(),
         Hook::Follow | Hook::Paused => {},
      }
   }

   async fn ipc_event(tag: Hook, _event: String, _payload: String) {
      if tag == Hook::Paused {
         spotify::paused_here();
      }
   }

   async fn account_switched(_user: u64) {
      spotify::linked();
      update();
   }
}
