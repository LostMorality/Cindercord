//! Shows the draft's length against the message limit in the message box's
//! bottom right corner, or over the box on a loader before 2026.12.25.1200,
//! through the `composer` surface (B7), with the selected length in front
//! while text is selected. Hosts without the surface refuse it at start with
//! the reason.

use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   host::{
      current_user,
      sleep,
   },
   json::Value,
   settings::{
      self,
      Kind,
      Spec,
      SwitchSpec,
      Value as Setting,
   },
   stores::{
      self,
      sql,
   },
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

/// Discord's limit without Nitro.
const LIMIT: usize = 2000;
/// The limit with Nitro (`premium_type` 2).
const NITRO_LIMIT: usize = 4000;
/// The original's `--primary-330`, for no color effects.
const UNCOLORED: u32 = 0xB5_BAC1;
const COLORS: &str = "colorEffects";
/// How often and how many times the cache is read for an account that just came
/// to the front, which it holds a little late.
const RETRY_MS: u32 = 1000;
const RETRIES: usize = 5;

thread_local! {
   static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static MAX: Cell<usize> = const { Cell::new(LIMIT) };
   static COLORED: Cell<bool> = const { Cell::new(true) };
}

/// The overlay for a draft of `count` UTF-16 units, `selected` of them
/// selected, against `max`: nothing when empty. It turns yellow at half the
/// limit, orange at three quarters and red at nine tenths. `text` and `tone`
/// are for loaders that draw no `parts`, and know no orange.
fn overlay(count: usize, selected: usize, max: usize, colored: bool) -> String {
   if count == 0 {
      return "{\"text\":null}".to_owned();
   }
   let (tone, look) = match count * 100 / max.max(1) {
      _ if !colored => ("normal", format!("\"color\":{UNCOLORED}")),
      0..50 => ("normal", "\"tone\":\"normal\"".to_owned()),
      50..75 => ("warning", "\"tone\":\"warning\"".to_owned()),
      75..90 => ("warning", "\"tone\":\"caution\"".to_owned()),
      _ => ("danger", "\"tone\":\"danger\"".to_owned()),
   };
   let total = format!("{count}/{max}");
   let (text, parts) = if selected > 0 {
      (
         format!("{selected}/{total}"),
         format!(
            "{{\"text\":\"{selected}\",\"tone\":\"brand\"}},{{\"text\":\"/{total}\",{look}}}"
         ),
      )
   } else {
      let parts = format!("{{\"text\":\"{total}\",{look}}}");
      (total, parts)
   };
   format!(
      "{{\"text\":\"{text}\",\"tone\":\"{tone}\",\"parts\":[{parts}],\"place\":\"inside\"}}"
   )
}

fn utf16_len(text: &str) -> usize {
   text.chars().map(char::len_utf16).sum()
}

/// The account in front as Phoenix keeps it in its cache, `premium_type`
/// included, so learning Nitro asks Discord nothing.
async fn nitro_limit() -> Option<usize> {
   let rows = sql("SELECT v FROM meta WHERE k = 'me'".to_owned(), Vec::new())
      .await
      .ok()?;
   let column = rows.columns.iter().position(|name| name == "v")?;
   let text = match rows.rows.first()?.get(column)? {
      stores::Cell::Text(text) => text.clone(),
      stores::Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok()?,
      _ => return None,
   };
   let user = Value::parse(&text)?;
   let id = user.get("id").and_then(|id| id.unsigned().or_else(|| id.text()?.parse().ok()));
   if current_user().is_some_and(|front| id != Some(front)) {
      return None;
   }
   let kind = user.get("premium_type").and_then(|kind| kind.unsigned()).unwrap_or(0);
   Some(if kind == 2 { NITRO_LIMIT } else { LIMIT })
}

fn show(payload: &str) {
   let draft = Value::parse(payload);
   let text = draft
      .as_ref()
      .and_then(|draft| draft.get("text"))
      .and_then(|text| text.text())
      .unwrap_or_default();
   let selection = draft
      .as_ref()
      .and_then(|draft| draft.get("selection"))
      .map(|selection| selection.items())
      .unwrap_or_default();
   let point = |at: usize| selection.get(at).and_then(Value::unsigned).unwrap_or(0);
   let selected = usize::try_from(point(1).abs_diff(point(0))).unwrap_or(0);
   let args = overlay(utf16_len(&text), selected, MAX.get(), COLORED.get());
   let _ = call(Surface::Composer.name(), ComposerOp::SetOverlay.name(), &args);
}

/// Draws the counter for the draft as it is now.
fn redraw() {
   if let Ok(draft) = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}") {
      show(&draft);
   }
}

struct CharacterCounter;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces, gateway],
   description: "Adds a character counter to the chat input",
   version: "0.3.0",
   author: "Cindercord",
)]
impl Plugin for CharacterCounter {
   async fn init() -> Result<(), String> {
      settings::define(&[Spec {
         key:         COLORS.to_owned(),
         title:       "Color Effects".to_owned(),
         description: Some("Enable yellow/red colouring as you get closer to the character limit".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      }]);
      COLORED.set(!matches!(settings::get(COLORS), Setting::Switch(false)));
      let listener = listen(
         0,
         Surface::Composer.name(),
         ComposerKind::DraftChanged.name(),
         "null",
      )
      .map_err(|err| format!("{}: needs the composer surface", err.name()))?;
      LISTENER.set(Some(listener));
      if let Some(max) = nitro_limit().await {
         MAX.set(max);
      }
      Ok(())
   }

   async fn setting_changed(key: String, value: Setting) {
      if key == COLORS {
         COLORED.set(!matches!(value, Setting::Switch(false)));
         redraw();
      }
   }

   async fn account_switched(user: u64) {
      MAX.set(LIMIT);
      for _ in 0..RETRIES {
         let max = nitro_limit().await;
         if current_user() != Some(user) {
            return;
         }
         if let Some(max) = max {
            MAX.set(max);
            break;
         }
         // Not the limit of the account before while this one's is unknown.
         redraw();
         sleep(RETRY_MS).await;
      }
      redraw();
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      show(&payload);
   }
}
