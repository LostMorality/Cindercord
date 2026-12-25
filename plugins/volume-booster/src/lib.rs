//! Equicord's `VolumeBooster`: the user and stream volume sliders go above
//! Discord's 200%. The host raises the limits behind them too, and keeps what
//! Discord syncs at 200.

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

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "marks:multiplier",
      title = "",
      description = "1,1.5,2,2.5,3,3.5,4,4.5,5"
   )]
   _multiplier_marks: (),
   #[setting(
      key = "multiplier",
      title = "Multiplier",
      description = "Volume Multiplier",
      min = 1.0,
      max = 5.0,
      step = 0.5,
      default = 2.0
   )]
   multiplier:        f64,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn apply(multiplier: f64) -> Result<(), String> {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to 2..=10 first"
   )]
   let halves = (multiplier * 2.0).round().clamp(2.0, 10.0) as u16;
   let held = take(&sunbird_sdk::volume_boost(halves * 100))
      .map_err(|err| format!("can't raise the volume sliders: {}", err.name()))?;
   HELD.set(Some(held));
   Ok(())
}

struct VolumeBooster;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Allows you to set the user and stream volume above the default maximum",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "Nuckyz, sadan",
)]
impl Plugin for VolumeBooster {
   async fn init() -> Result<(), String> {
      apply(Options::load().multiplier)
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = apply(options.multiplier) {
         write(Level::Warn, &err);
      }
   }
}
