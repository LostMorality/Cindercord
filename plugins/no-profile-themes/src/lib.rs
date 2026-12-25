use std::cell::RefCell;

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::Body,
   host::current_user,
};
use sunbird_sdk::Api;

/// What colors a profile. Discord sends it with profiles only.
const THEME: &str = "theme_colors";

thread_local! {
   static HOOK: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
}

struct NoProfileThemes;

#[sunbird_sdk::plugin(
   grants: [discord_write],
   description: "Completely removes Nitro profile themes from everyone but yourself",
   version: "0.4.0",
   author: "amaanq",
)]
impl Plugin for NoProfileThemes {
   async fn init() -> Result<(), String> {
      HOOK.set(Some(intercept_responses(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Profile.into(),
      })));
      Ok(())
   }

   async fn discord_rewrite_response(
      _tag: u32,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if (200..300).contains(&status) {
         body
            .json()?
            .remove_deep(&[THEME.to_owned()], current_user());
      }
      None
   }
}
