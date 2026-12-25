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
      key = "disableAv1Codec",
      title = "Disable Av1 Codec",
      description = "Make Discord not consider using AV1 for streaming and cameras.",
      default = false
   )]
   av1:  bool,
   #[setting(
      key = "disableH265Codec",
      title = "Disable H265 Codec",
      description = "Make Discord not consider using H265 for streaming and cameras.",
      default = false
   )]
   h265: bool,
   #[setting(
      key = "disableH264Codec",
      title = "Disable H264 Codec",
      description = "Make Discord not consider using H264 for streaming and cameras.",
      default = false
   )]
   h264: bool,
   #[setting(
      key = "disableVP8Codec",
      title = "Disable Vp8 Codec",
      description = "Make Discord not consider using VP8 for streaming and cameras.",
      default = false
   )]
   vp8:  bool,
   #[setting(
      key = "disableVP9Codec",
      title = "Disable Vp9 Codec",
      description = "Make Discord not consider using VP9 for streaming and cameras.",
      default = false
   )]
   vp9:  bool,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

impl Options {
   fn hold(&self) -> Result<Option<Held>, String> {
      let disabled: Vec<&str> = [
         ("AV1", self.av1),
         ("H265", self.h265),
         ("H264", self.h264),
         ("VP8", self.vp8),
         ("VP9", self.vp9),
      ]
      .into_iter()
      .filter_map(|(name, disabled)| disabled.then_some(name))
      .collect();
      if disabled.is_empty() {
         return Ok(None);
      }
      take(&sunbird_sdk::stream_codecs_off(&disabled))
         .map(Some)
         .map_err(|err| format!("codecs can't be disabled here: {}", err.name()))
   }

   fn apply(&self) {
      // The old hold goes first, so a refusal leaves Discord's own list.
      HELD.set(None);
      match self.hold() {
         Ok(held) => HELD.set(held),
         Err(error) => write(Level::Warn, &error),
      }
   }
}

struct StreamingCodecDisabler;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Disable video codecs of your choice for streaming and cameras.",
   version: "1.0.0",
   author: "davidkra230",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for StreamingCodecDisabler {
   async fn init() -> Result<(), String> {
      Options::load().apply();
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      options.apply();
   }
}
