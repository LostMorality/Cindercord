//! Port of Equicord's NoRoleHeaders by Samwich.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/noRoleHeaders

use std::cell::RefCell;

use sunbird::plugin::appearance::{
   Look,
   LookError,
   element_rules,
};

const RULES: &str = "#member-list #el > #mh* { display: none; }";

thread_local! {
   /// Dropped with the plugin, which brings the headers back.
   static HIDDEN: RefCell<Option<Look>> = const { RefCell::new(None) };
}

struct NoRoleHeaders;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "We are all equal!! Removes the role headers in the member list.",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "Samwich",
)]
impl Plugin for NoRoleHeaders {
   async fn init() -> Result<(), String> {
      let look = element_rules(RULES).map_err(|err| {
         match err {
            LookError::Failed(why) => why,
            LookError::NotOnThisPlatform => "this Discord build can't hide them".to_owned(),
         }
      })?;
      HIDDEN.set(Some(look));
      Ok(())
   }
}
