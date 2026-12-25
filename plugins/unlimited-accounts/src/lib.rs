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
      key = "maxAccounts",
      title = "Max Accounts",
      description = "Number of accounts that can be added, or 0 for no limit",
      default = 0.0
   )]
   max_accounts: f64,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn apply(count: f64) -> Result<(), String> {
   // Rounded up, as an account fits below any fraction.
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "a negative count is 0, and more than u32 holds is no limit"
   )]
   let count = count.ceil().clamp(0.0, f64::from(u32::MAX)) as u32;
   let held = take(&sunbird_sdk::max_accounts(count)).map_err(|err| err.name())?;
   HELD.set(Some(held));
   Ok(())
}

struct UnlimitedAccounts;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Increases the amount of accounts you can add.",
   version: "1.0.0",
   author: "thororen",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for UnlimitedAccounts {
   async fn init() -> Result<(), String> {
      apply(Options::load().max_accounts)
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = apply(options.max_accounts) {
         write(
            Level::Warn,
            &format!("the account limit did not change: {err}"),
         );
      }
   }
}
