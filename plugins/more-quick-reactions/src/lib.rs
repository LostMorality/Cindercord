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

/// The most the message context menu's row shows, as many as the original's
/// grid.
const MENU_MOST: f64 = 42.0;
/// The most the hover bar shows.
const HOVER_MOST: u8 = 20;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "count",
      title = "Quick reactions",
      description = "Emojis the message menu shows, 1 to 42 (the hover bar shows up to 20)",
      default = 5.0
   )]
   count: f64,
}

/// Kept only so the tweaks stay held until replaced.
#[derive(Default)]
struct Holds {
   _hover: Option<Held>,
   _menu:  Option<Held>,
}

thread_local! {
   static HELD: RefCell<Holds> = RefCell::new(Holds::default());
}

/// Takes `name`, logging why when it is missing.
fn hold(name: &str, what: &str) -> Option<Held> {
   take(name)
      .inspect_err(|err| write(Level::Warn, &format!("{what}: {}", err.name())))
      .ok()
}

fn apply(count: f64) {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to 1..=42 first"
   )]
   let count = count.round().clamp(1.0, MENU_MOST) as u8;
   // The new holds are taken before the old ones drop, so the counts never
   // fall back to Discord's in between.
   let hover = hold(
      &sunbird_sdk::quick_reactions(count.min(HOVER_MOST)),
      "quick reactions",
   );
   let menu = hold(
      &sunbird_sdk::menu_quick_reactions(count),
      "menu quick reactions",
   );
   HELD.with_borrow_mut(|held| {
      *held = Holds {
         _hover: hover,
         _menu:  menu,
      }
   });
}

struct MoreQuickReactions;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Shows more quick reactions in the message context menu and hover bar",
   version: "0.2.0",
   author: "MLB-11",
)]
impl Plugin for MoreQuickReactions {
   async fn init() -> Result<(), String> {
      apply(Options::load().count);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      apply(options.count);
   }
}
