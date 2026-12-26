use std::cell::RefCell;

use sunbird::plugin::{
   json,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Kind,
      Spec,
      Value,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
};
use sunbird_sdk::{
   NoticesKind,
   NoticesOp,
   PresenceKind,
   PresenceOp,
   Surface,
};

const PRESENCE: u32 = 1;
const NOTICES: u32 = 2;
const BACK: &str = "{\"text\":\"Welcome back! Click the button to go online. Click the X to stay \
                    idle until reload.\",\"button\":\"Exit idle\",\"action\":true}";

/// Discord goes idle after this many minutes on its own, and the timeout can
/// only put that off.
const DISCORD_MINUTES: u16 = 10;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "marks:idleTimeout",
      title = "",
      description = "0,5,10,15,20,25,30,35,40,45,50,55,60"
   )]
   _idle_timeout_marks: (),
   #[setting(
      key = "idleTimeout",
      title = "Idle Timeout",
      description = "Minutes before Discord goes idle (0 to disable auto-idle). Anything under 10 \
                     counts as 10 here",
      min = 0.0,
      max = 60.0,
      step = 1.0,
      default = 10.0
   )]
   idle_timeout:        f64,
   #[setting(
      key = "remainInIdle",
      title = "Remain In Idle",
      description = "When you come back to Discord, remain idle until you confirm you want to go \
                     online",
      default = true
   )]
   remain_in_idle:      bool,
}

/// The number setting before the slider, and where its move is noted.
const OLD: &str = "minutes";
const MOVED: &str = "movedMinutes";

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
   static HOOKS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// The notice that asks whether to go online, while it's up.
   static NOTICE: core::cell::Cell<Option<u64>> = const { core::cell::Cell::new(None) };
}

fn close(notice: u64) {
   let _ = call(
      Surface::Notices.name(),
      NoticesOp::Close.name(),
      &format!("{{\"id\":{notice}}}"),
   );
}

/// Has Discord stay idle when the user comes back, or lets go of that.
fn remain(on: bool) {
   HOOKS.take();
   // Its button does nothing without the listeners.
   if let Some(notice) = NOTICE.take() {
      close(notice);
   }
   if !on {
      return;
   }
   let hooks = [
      (NOTICES, Surface::Notices, NoticesKind::Pressed.name()),
      (NOTICES, Surface::Notices, NoticesKind::Closed.name()),
      (PRESENCE, Surface::Presence, PresenceKind::IdleReturn.name()),
   ]
   .into_iter()
   .map(|(tag, area, kind)| listen(tag, area.name(), kind, "null"))
   .collect::<Result<Vec<_>, _>>();
   match hooks {
      Ok(hooks) => HOOKS.set(hooks),
      Err(err) => {
         write(
            Level::Warn,
            &format!("custom idle: can't stay idle here: {}", err.name()),
         )
      },
   }
}

fn exit_idle() {
   if let Err(err) = call(Surface::Presence.name(), PresenceOp::ExitIdle.name(), "null") {
      write(Level::Warn, &format!("custom idle: {}", err.name()));
   }
}

/// The user is back: asks whether to go online, once.
fn came_back() {
   if NOTICE.get().is_some() {
      return;
   }
   let shown = call(Surface::Notices.name(), NoticesOp::ShowBar.name(), BACK)
      .ok()
      .and_then(|shown| json::Value::parse(&shown)?.get("id")?.unsigned());
   match shown {
      Some(id) => NOTICE.set(Some(id)),
      // Nothing to press, so nobody could go online again.
      None => exit_idle(),
   }
}

fn apply(minutes: f64) -> Result<(), String> {
   // A small positive fraction must not round to "never".
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "positive minutes are clamped to the supported u16 range"
   )]
   let minutes = if minutes <= 0.0 {
      0
   } else {
      minutes
         .round()
         .clamp(f64::from(DISCORD_MINUTES), f64::from(u16::MAX)) as u16
   };
   let held = take(&sunbird_sdk::idle_timeout(minutes)).map_err(|err| err.name())?;
   HELD.set(Some(held));
   Ok(())
}

/// Takes over what the setting before the slider was set to.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   // The host only returns saved values for settings already defined, and no
   // one picks this one.
   let unset = -1.0;
   settings::define(&[Spec {
      key:         OLD.to_owned(),
      title:       OLD.to_owned(),
      description: None,
      kind:        Kind::Number(unset),
   }]);
   let old = settings::get(OLD);
   Options::define();
   if let Value::Number(minutes) = old
      && minutes > unset
   {
      settings::set("idleTimeout", &Value::Number(minutes.clamp(0.0, 60.0)));
   }
   if let Err(err) = storage::set(MOVED, "true") {
      write(Level::Warn, &format!("old setting: {}", err.name()));
   }
}

struct CustomIdle;

#[sunbird_sdk::plugin(
   platform: "windows",
   settings: Options,
   grants: [surfaces],
   description: "Allows you to set the time before Discord goes idle (or disable auto-idle) (Windows)",
   version: "0.2.0",
   min_sunbird: "2026.12.25.1200",
   author: "sodaqs",
)]
impl Plugin for CustomIdle {
   async fn init() -> Result<(), String> {
      move_old();
      let options = Options::load();
      remain(options.remain_in_idle);
      apply(options.idle_timeout)
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      if tag == PRESENCE {
         came_back();
         return;
      }
      let id = json::Value::parse(&payload)
         .and_then(|payload| payload.get("id"))
         .and_then(|id| id.unsigned());
      let Some(id) = id.filter(|_| id == NOTICE.get()) else {
         return;
      };
      NOTICE.set(None);
      if kind == NoticesKind::Pressed.name() {
         close(id);
         exit_idle();
      }
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if matches!(key, OptionsKey::RemainInIdle) {
         remain(options.remain_in_idle);
         return;
      }
      if let Err(err) = apply(options.idle_timeout) {
         write(Level::Warn, &format!("custom idle: {err}"));
      }
   }
}
