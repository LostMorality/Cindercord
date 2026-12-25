use std::cell::RefCell;

use sunbird::plugin::{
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
   tweaks::{
      Held,
      take,
   },
};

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
}

/// The number setting before the slider, and where its move is noted.
const OLD: &str = "minutes";
const MOVED: &str = "movedMinutes";

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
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
   grants: [],
   description: "Allows you to set the time before Discord goes idle (or disable auto-idle) (Windows)",
   version: "0.1.1",
   min_sunbird: "2026.12.24.1700",
   author: "sodaqs",
)]
impl Plugin for CustomIdle {
   async fn init() -> Result<(), String> {
      move_old();
      apply(Options::load().idle_timeout)
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = apply(options.idle_timeout) {
         write(Level::Warn, &format!("custom idle: {err}"));
      }
   }
}
