//! Equicord's FullSearchContext: message search results get the full message
//! context menu. Cindercord's search result menu is Discord's own message
//! menu, which with Developer Mode already ends in Copy Message ID and Copy
//! Author ID, the group Equicord adds Copy Author ID to. Adding it again
//! showed the row twice, so this plugin adds no rows; it only checks at start
//! that the `menus` surface hooks search results, and a build that does not
//! refuses it with the reason, which the plugin list shows.

use std::cell::RefCell;

use sunbird::plugin::surfaces::{
   Listener,
   listen,
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

const TARGET: &str = "search-result";

thread_local! {
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

struct FullSearchContext;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces],
   description: "Makes the message context menu in message search results have all options you'd expect",
   version: "0.3.0",
   author: "Cindercord",
)]
impl Plugin for FullSearchContext {
   async fn init() -> Result<(), String> {
      let options = format!(r#"{{"target":"{TARGET}"}}"#);
      let rows = listen(0, Surface::Menus.name(), MenusKind::Rows.name(), &options)
         .map_err(|err| format!("{}: needs the search result menu", err.name()))?;
      LISTENERS.set(vec![rows]);
      Ok(())
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, _payload: String) -> Option<String> {
      Some("[]".to_owned())
   }
}
