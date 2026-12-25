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
      key = "zoomMultiplier",
      title = "Zoom Multiplier",
      description = "Zoom multiplier",
      default = 4.0,
      min = 2.0,
      max = 16.0,
      step = 1.0
   )]
   zoom: f64,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn apply(zoom: f64) -> Result<(), String> {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to the slider's range"
   )]
   let zoom = zoom.round().clamp(2.0, 16.0) as u8;
   let held = take(&sunbird_sdk::avatar_zoom(zoom)).map_err(|err| err.name())?;
   HELD.set(Some(held));
   Ok(())
}

struct UnlockedAvatarZoom;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Allows you to zoom in further in the image crop tool when changing your avatar",
   version: "1.0.0",
   author: "nakoyasha",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for UnlockedAvatarZoom {
   async fn init() -> Result<(), String> {
      apply(Options::load().zoom)
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = apply(options.zoom) {
         write(
            Level::Warn,
            &format!("the crop tool's zoom did not change: {err}"),
         );
      }
   }
}
