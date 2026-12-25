use std::cell::RefCell;

use sunbird::plugin::{
   log::{
      Level,
      write,
   },
   settings::{
      Kind,
      Spec,
      Value,
      define,
      get,
      set,
   },
   storage,
   tweaks::{
      Held,
      take,
   },
};

/// The most the message context menu's row shows.
const MENU_MOST: f64 = 42.0;
/// The most the hover bar shows.
const HOVER_MOST: f64 = 20.0;

const REACTION_COUNT: &str = "reactionCount";
/// Where older versions kept the reaction count.
const OLD_COUNT: &str = "count";
const DEFAULT_COUNT: f64 = 5.0;
const MOVED: &str = "moved-count";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "reactionCount",
      title = "Reaction Count",
      description = "Number of reactions (0-42)",
      default = DEFAULT_COUNT
   )]
   reaction_count: f64,
   #[setting(
      key = "marks:rows",
      title = "",
      description = "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16"
   )]
   _rows_marks:    (),
   #[setting(
      key = "rows",
      title = "Rows",
      description = "Rows of quick reactions to display",
      min = 1.0,
      max = 16.0,
      step = 1.0,
      default = 2.0
   )]
   rows:           f64,
   #[setting(
      key = "marks:columns",
      title = "",
      description = "1,2,3,4,5,6,7,8,9,10,11,12"
   )]
   _columns_marks: (),
   #[setting(
      key = "columns",
      title = "Columns",
      description = "Columns of quick reactions to display",
      min = 1.0,
      max = 12.0,
      step = 1.0,
      default = 4.0
   )]
   columns:        f64,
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

/// `count` as a tweak's, which takes 1 to `most`.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "clamped to 1..=42 first"
)]
fn fitted(count: f64, most: f64) -> u8 {
   count.round().clamp(1.0, most) as u8
}

fn apply(options: &Options) {
   // The new holds are taken before the old ones drop, so the counts never
   // fall back to Discord's in between.
   let hover = hold(
      &sunbird_sdk::quick_reactions(fitted(options.reaction_count, HOVER_MOST)),
      "quick reactions",
   );
   let shown = options.rows.round() * options.columns.round();
   let menu = hold(
      &sunbird_sdk::menu_quick_reactions(fitted(shown, MENU_MOST)),
      "menu quick reactions",
   );
   HELD.with_borrow_mut(|held| {
      *held = Holds {
         _hover: hover,
         _menu:  menu,
      }
   });
}

/// Carries the count over from its old key, once.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   // Only settings on the page can be read.
   define(&[Spec {
      key:         OLD_COUNT.to_owned(),
      title:       "Reaction Count".to_owned(),
      description: None,
      kind:        Kind::Number(DEFAULT_COUNT),
   }]);
   let old = get(OLD_COUNT);
   Options::define();
   if let Value::Number(count) = old
      && count != DEFAULT_COUNT
   {
      set(REACTION_COUNT, &Value::Number(count));
   }
   if let Err(err) = storage::set(MOVED, "true") {
      write(Level::Warn, &format!("old settings: {}", err.name()));
   }
}

struct MoreQuickReactions;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Improves the quick react buttons in the message context menu.",
   version: "0.2.1",
   min_sunbird: "2026.12.19.2012",
   author: "MLB-11",
)]
impl Plugin for MoreQuickReactions {
   async fn init() -> Result<(), String> {
      move_old();
      apply(&Options::load());
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      apply(&options);
   }
}
