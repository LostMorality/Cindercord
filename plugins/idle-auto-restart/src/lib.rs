//! Equicord's IdleAutoRestart: restarts Discord once there was no input for a
//! while, unless you are in a voice channel.
//!
//! Plugins hear no mouse or key input, so this goes by Discord's own idle
//! state, which its presence updates (op 3) carry on their way out.

mod idle;

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::gateway_send_handler::Verdict as FrameVerdict;
use sunbird::plugin::{
   appearance::restart,
   gateway::{
      Filter,
      OwnVoice,
      Payload,
      Subscription,
      own_voice_state,
      subscribe,
      voice_states,
   },
   gateway_send::{
      SendHook,
      intercept,
   },
   host::{
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Field,
      FieldKind,
      Kind,
      Slider,
      SwitchSpec,
      Value as Setting,
      define_page,
   },
};
use sunbird_sdk::Event;

const PRESENCE_OP: u32 = 3;
const TAG_FRAME: u32 = 0;
const TAG_WATCH: u32 = 1;
const TAG_GATEWAY: u32 = 2;

const ENABLED: &str = "isEnabled";
const MINUTES: &str = "idleMinutes";
const DEFAULT_MINUTES: f64 = 30.0;
/// The original looks this often, so a restart that is already due waits up to
/// this long. It also keeps a call that is only reconnecting from being cut.
const CHECK_MS: u64 = 30_000;
/// The longest one `sleep` takes.
const MAX_SLEEP_MS: u64 = 3_600_000;

#[derive(Default)]
struct State {
   frames: Option<SendHook>,
   hooks:  Vec<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static STARTED: Cell<u64> = const { Cell::new(0) };
   /// The last input, while Discord is idle.
   static LAST_INPUT: Cell<Option<u64>> = const { Cell::new(None) };
   /// Goes up whenever the wait for a restart starts over.
   static WATCH: Cell<u64> = const { Cell::new(0) };
   /// Whether this client was in no voice channel when the wait began.
   static OUTSIDE: Cell<bool> = const { Cell::new(false) };
}

fn field(key: &str, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: title.to_owned(),
      description: Some(description.to_owned()),
      kind,
   }
}

fn define_settings() {
   define_page(&[
      field(
         ENABLED,
         "Is Enabled",
         "Enable automatic restart after idle",
         FieldKind::Basic(Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         })),
      ),
      field(
         "marks:idleMinutes",
         "",
         "5,10,15,30,60,120",
         FieldKind::Notice(false),
      ),
      field(
         MINUTES,
         "Idle Minutes",
         "Minutes of inactivity before restarting (when not in VC)",
         FieldKind::Slider(Slider {
            default: DEFAULT_MINUTES,
            min:     5.0,
            max:     120.0,
            // The original's slider is free and shows two decimals.
            step:    0.01,
         }),
      ),
   ]);
}

fn enabled() -> bool {
   !matches!(settings::get(ENABLED), Setting::Switch(false))
}

fn minutes() -> f64 {
   match settings::get(MINUTES) {
      Setting::Number(minutes) => minutes,
      _ => DEFAULT_MINUTES,
   }
}

/// Starts the wait for a restart over, off Discord's gateway thread.
fn rewatch() {
   let watch = WATCH.get() + 1;
   WATCH.set(watch);
   if LAST_INPUT.get().is_some() {
      OUTSIDE.set(outside());
      defer(TAG_WATCH, watch);
   }
}

/// Waits until there was no input for long enough, then restarts. Input, a
/// voice change or a new setting ends the wait.
async fn wait(watch: u64) {
   let mut least = CHECK_MS;
   while watch == WATCH.get()
      && let Some(last) = LAST_INPUT.get()
      && enabled()
      && outside()
   {
      let left = idle::left(last, minutes(), now()).max(least);
      least = 0;
      if left == 0 {
         write(Level::Info, "Idle timeout reached, reloading client");
         if let Err(err) = restart() {
            write(Level::Warn, &format!("could not restart: {err:?}"));
         }
         return;
      }
      sleep(u32::try_from(left.min(MAX_SLEEP_MS)).unwrap_or(u32::MAX)).await;
   }
}

/// Follows whether Discord is idle by presence update `data`.
fn follow_presence(data: &str) {
   let Some(json) = Value::parse(data) else {
      return;
   };
   let since = json
      .get("since")
      .and_then(|since| since.unsigned())
      .filter(|since| *since != 0);
   let away = json.get("afk").and_then(|afk| afk.boolean()).unwrap_or(false);
   let idle = since.is_some() || away;
   if idle == LAST_INPUT.get().is_some() {
      return;
   }
   LAST_INPUT.set(idle.then(|| idle::last_input(since, now(), STARTED.get())));
   rewatch();
}

/// Whether Discord told that this client is in no voice channel, with any
/// account signed in here.
fn outside() -> bool {
   !matches!(own_voice_state(), OwnVoice::Unknown)
      && !voice_states(None).iter().any(|state| state.this_client)
}

/// Starts the wait over when this client joined or left voice since it began.
fn follow_voice() {
   if LAST_INPUT.get().is_some() && OUTSIDE.get() != outside() {
      rewatch();
   }
}

struct IdleAutoRestart;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, gateway_send],
   description: "Automatically restarts the client after being idle for a configurable amount of time, but avoids restarting while you are in VC.",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "SteelTech",
)]
impl Plugin for IdleAutoRestart {
   async fn init() -> Result<(), String> {
      define_settings();
      STARTED.set(now());
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = [Event::Ready, Event::VoiceStateUpdate]
         .into_iter()
         .map(|event| subscribe(TAG_GATEWAY, event.name(), all))
         .collect::<Result<Vec<_>, _>>()?;
      let batch = Event::VoiceStateUpdateBatch.name();
      match subscribe(TAG_GATEWAY, batch, all) {
         Ok(hook) => hooks.push(hook),
         Err(err) => write(Level::Warn, &format!("{batch} is not tracked: {err:?}")),
      }
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't tell when Discord is idle: {err:?}"))?;
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.frames = Some(frames);
      });
      Ok(())
   }

   async fn gateway_event(_tag: u32, _payload: &Payload) {
      follow_voice();
   }

   fn gateway_send(tag: u32, op: u32, data: String) -> FrameVerdict {
      if tag == TAG_FRAME && op == PRESENCE_OP {
         follow_presence(&data);
      }
      FrameVerdict::Keep
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == TAG_WATCH {
         wait(id).await;
      }
   }

   async fn setting_changed(_key: String, _value: Setting) {
      rewatch();
   }
}
