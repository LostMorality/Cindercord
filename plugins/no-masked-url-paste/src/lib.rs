//! Pasting a link over selected text in the message box puts the link there
//! as it is, instead of Discord's `[text](link)` masked link. The paste runs
//! through the composer surface's paste filter, which inserts the plain text
//! over the selection itself, so Discord's own paste handling never sees it.

use std::cell::RefCell;

use sunbird::plugin::{
   json::Value,
   surfaces::{
      Listener,
      call,
      listen,
   },
};
use sunbird_sdk::{
   ComposerKind,
   ComposerOp,
   Surface,
};

const PASTE_TAG: u32 = 0;

thread_local! {
   static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

/// Whether `text` is one web link and nothing else.
fn is_link(text: &str) -> bool {
   let Some(rest) = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")) else {
      return false;
   };
   !rest.is_empty() && !text.chars().any(char::is_whitespace)
}

/// Whether the message box has text selected right now.
fn has_selection() -> bool {
   let Ok(answer) = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}") else {
      return false;
   };
   let Some(draft) = Value::parse(&answer) else {
      return false;
   };
   let Some(selection) = draft.get("selection") else {
      return false;
   };
   let points = selection.items();
   match (
      points.first().and_then(Value::unsigned),
      points.get(1).and_then(Value::unsigned),
   ) {
      (Some(start), Some(end)) => start != end,
      _ => false,
   }
}

struct NoMaskedUrlPaste;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces],
   description: "Pasting a link over selected text pastes the link instead of a masked link (Desktop)",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for NoMaskedUrlPaste {
   async fn init() -> Result<(), String> {
      let listener = listen(PASTE_TAG, Surface::Composer.name(), ComposerKind::Paste.name(), "null")
         .map_err(|err| format!("{}: needs the composer surface", err.name()))?;
      LISTENER.set(Some(listener));
      Ok(())
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let paste = Value::parse(&payload)?;
      let text = paste.get("text")?.text()?;
      let link = text.trim();
      if !is_link(link) || !has_selection() {
         return None;
      }
      Some(format!("{{\"text\":{}}}", link.to_json()))
   }
}
