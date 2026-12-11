//! Equicord's FullSearchContext: message search results get the message
//! context menu's rows. Cindercord's search result menu is Discord's own
//! message menu, which with Developer Mode already ends in Copy Message ID and
//! Copy Author ID, the group Equicord adds Copy Author ID to, so that row is
//! not added again; this adds the message menu's Copy Text the native menu
//! lacks. It rides the `menus` surface's `search-result` target; a build that
//! has not hooked search results refuses it at start with the reason, which
//! the plugin list shows.

use std::cell::RefCell;

use sunbird::plugin::{
   json::Value,
   surfaces::{
      Listener,
      listen,
   },
   ui::copy,
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

const TARGET: &str = "search-result";
const COPY_TEXT: &str = "copy-text";

thread_local! {
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

/// The result's text, from the menu's context, when it has any.
fn text_of(payload: &str) -> Option<String> {
   Value::parse(payload)?
      .get("context")?
      .get("message")?
      .get("content")?
      .text()
      .filter(|text| !text.trim().is_empty())
}

struct FullSearchContext;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces],
   description: "Makes the message context menu in message search results have all options you'd expect",
   version: "0.3.1",
   author: "Cindercord",
)]
impl Plugin for FullSearchContext {
   async fn init() -> Result<(), String> {
      let menus = Surface::Menus.name();
      let options = format!(r#"{{"target":"{TARGET}"}}"#);
      let rows = listen(0, menus, MenusKind::Rows.name(), &options)
         .map_err(|err| format!("{}: needs the search result menu", err.name()))?;
      let pressed = listen(1, menus, MenusKind::Pressed.name(), &options)
         .map_err(|err| format!("{}: needs the search result menu", err.name()))?;
      LISTENERS.set(vec![rows, pressed]);
      Ok(())
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      Some(if text_of(&payload).is_some() {
         format!(r#"[{{"id":"{COPY_TEXT}","label":"Copy Text","icon":"Copy"}}]"#)
      } else {
         "[]".to_owned()
      })
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let id = Value::parse(&payload)
         .and_then(|pressed| pressed.get("id"))
         .and_then(|id| id.text());
      if id.as_deref() == Some(COPY_TEXT)
         && let Some(text) = text_of(&payload)
      {
         copy(&text);
      }
   }
}
