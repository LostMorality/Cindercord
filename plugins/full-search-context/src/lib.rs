//! Equicord's FullSearchContext: message search results get the message
//! context menu, plus Copy Author ID. It rides the `menus` surface's
//! `search-result` target; a build that has not hooked search results
//! refuses it at start with the reason, which the plugin list shows.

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
const COPY_AUTHOR: &str = "copy-author-id";

thread_local! {
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

/// The id of the result's author, from the menu's context.
fn author_of(payload: &str) -> Option<u64> {
   let context = Value::parse(payload)?.get("context")?;
   context
      .get("message")
      .and_then(|message| message.get("author"))
      .and_then(|author| author.get("id"))
      .or_else(|| context.get("author_id"))
      .and_then(|id| id.unsigned())
}

struct FullSearchContext;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces],
   description: "Makes the message context menu in message search results have all options you'd expect",
   version: "0.2.0",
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
      Some(if author_of(&payload).is_some() {
         format!(r#"[{{"id":"{COPY_AUTHOR}","label":"Copy Author ID"}}]"#)
      } else {
         "[]".to_owned()
      })
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let id = Value::parse(&payload)
         .and_then(|pressed| pressed.get("id"))
         .and_then(|id| id.text());
      if id.as_deref() == Some(COPY_AUTHOR)
         && let Some(author) = author_of(&payload)
      {
         copy(&author.to_string());
      }
   }
}
