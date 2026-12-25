use std::cell::RefCell;

use sunbird::plugin::tweaks::{
   Held,
   take,
};
use sunbird_sdk::Tweak;

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

struct BetterGifPicker;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Makes the gif picker open the favorite category by default",
   version: "1.0.0",
   author: "Samwich",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for BetterGifPicker {
   async fn init() -> Result<(), String> {
      let held = take(Tweak::GifPickerFavorites.name()).map_err(|err| err.name())?;
      HELD.set(Some(held));
      Ok(())
   }
}
