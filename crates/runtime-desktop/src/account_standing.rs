//! The Account Standing button in the title bar, for
//! `Tweak::AccountStandingButton`.
//!
//! It is a [`crate::toolbar`] button under an id no plugin hands out, whose
//! click opens User Settings on Discord's own Account Standing page through
//! [`crate::settings::open_page`]. Its icon, tooltip and hover color follow
//! the account's standing, which Discord is asked for once for each account.

use std::{
   sync::atomic::{
      AtomicBool,
      AtomicU64,
      Ordering,
   },
   time::Duration,
};

use phoenix_runtime::discord::DiscordError;

/// The button's id: below the wasm-owned bit and far above the ids the JS
/// engine counts up from 1.
pub const BUTTON: u64 = 1 << 62;
/// Where Discord's web client asks for the standing.
const PATH: &str = "/safety-hub/@me";
/// How often and how many times a session is waited for, as the tweak may be
/// on before the client signed in.
const RETRY: Duration = Duration::from_secs(2);
const TRIES: usize = 60;

/// How the button looks for one standing.
struct Look {
   state: u64,
   label: &'static str,
   /// The Mana icon.
   icon:  &'static str,
   /// The theme's color for the icon under the pointer, and the dark theme's.
   hover: (&'static str, [f32; 4]),
}

const LOOKS: [Look; 5] = [
   Look {
      state: 100,
      label: "All good!",
      icon:  "shield",
      hover: ("status-positive", [0.4038, 0.65, 0.3922, 1.0]),
   },
   Look {
      state: 200,
      label: "Limited",
      icon:  "warning",
      hover: ("status-warning", [0.1123, 0.8636, 0.5686, 1.0]),
   },
   Look {
      state: 300,
      label: "Very limited",
      icon:  "warning",
      hover: ("orange-345", [0.0787, 0.8767, 0.5549, 1.0]),
   },
   Look {
      state: 400,
      label: "At risk",
      icon:  "warning",
      hover: ("status-danger", [0.9963, 0.8732, 0.5980, 1.0]),
   },
   Look {
      state: 500,
      label: "Suspended",
      icon:  "warning",
      hover: ("interactive-muted", [0.6310, 0.0833, 0.3294, 1.0]),
   },
];

static SHOWN: AtomicBool = AtomicBool::new(false);
/// Counts the asks, so an answer for an account no longer in front, or one
/// that comes after the button went, is dropped.
static ASKS: AtomicU64 = AtomicU64::new(0);

/// Whether this build can draw the button and open the page.
pub fn ready() -> bool {
   crate::toolbar::ready() && crate::settings::account_standing_page().is_some()
}

/// Draws the button while any plugin holds the tweak.
pub fn enable(on: bool) {
   if SHOWN.swap(on, Ordering::AcqRel) == on {
      return;
   }
   if !on {
      ASKS.fetch_add(1, Ordering::AcqRel);
      crate::toolbar::remove(BUTTON);
      return;
   }
   if ready() && draw(look(None)) {
      ask();
   } else {
      SHOWN.store(false, Ordering::Release);
   }
}

/// Another account came to the front, with a standing of its own.
pub fn account_switched() {
   if SHOWN.load(Ordering::Acquire) {
      draw(look(None));
      ask();
   }
}

/// The look for `state`, the first until Discord told and for a state unknown
/// here, as in the original.
fn look(state: Option<u64>) -> &'static Look {
   LOOKS
      .iter()
      .find(|look| Some(look.state) == state)
      .unwrap_or(&LOOKS[0])
}

fn draw(look: &Look) -> bool {
   let Some(icon) = crate::context_menu::map_icon(Some(look.icon)) else {
      return false;
   };
   crate::toolbar::set(crate::toolbar::HeaderButton {
      id: BUTTON,
      place: crate::toolbar::Place::TitleBar,
      icon,
      art: None,
      hover: Some(look.hover),
      label: look.label.to_owned(),
      priority: 0,
   });
   true
}

/// The state in the safety hub's answer.
fn state_in(body: &[u8]) -> Option<u64> {
   serde_json::from_slice::<serde_json::Value>(body)
      .ok()?
      .pointer("/account_standing/state")?
      .as_u64()
}

/// Asks for the standing off this thread, and draws the button by the answer.
fn ask() {
   let ask = ASKS.fetch_add(1, Ordering::AcqRel) + 1;
   let current = move || ASKS.load(Ordering::Acquire) == ask;
   let spawned = std::thread::Builder::new()
      .name("sunbird-standing".to_owned())
      .spawn(move || {
         let mut answer = Err(DiscordError::NoSession);
         // The account in front may have made no request of its own yet, right
         // after a switch too.
         for _ in 0..TRIES {
            if !current() {
               return;
            }
            answer = phoenix_runtime::discord::send("GET", PATH, Vec::new(), Vec::new());
            if !matches!(answer, Err(DiscordError::NoSession | DiscordError::NotStarted)) {
               break;
            }
            std::thread::sleep(RETRY);
         }
         match answer {
            Ok(answer) if (200..300).contains(&answer.status) => {
               let Some(state) = state_in(&answer.body) else {
                  log::warn!("account standing: the answer has no state");
                  return;
               };
               if current() {
                  draw(look(Some(state)));
                  if !SHOWN.load(Ordering::Acquire) {
                     crate::toolbar::remove(BUTTON);
                  }
               }
            },
            Ok(answer) => log::warn!("account standing: HTTP {}", answer.status),
            Err(err) => log::warn!("account standing: {err}"),
         }
      });
   if let Err(err) = spawned {
      log::warn!("account standing: no thread: {err}");
   }
}

/// The button's click, on the toolbar's worker thread.
pub fn pressed() {
   if !SHOWN.load(Ordering::Acquire) {
      return;
   }
   let Some(page) = crate::settings::account_standing_page() else {
      return;
   };
   if !crate::settings::open_page(page) {
      log::warn!("account standing: settings did not open");
   }
}

#[cfg(test)]
mod tests {
   use super::{
      BUTTON,
      look,
      state_in,
   };

   #[test]
   fn the_button_follows_the_standing() {
      let label = |body: &str| look(state_in(body.as_bytes())).label;
      assert_eq!(label(r#"{"account_standing":{"state":100}}"#), "All good!");
      assert_eq!(label(r#"{"account_standing":{"state":300}}"#), "Very limited");
      assert_eq!(label(r#"{"account_standing":{"state":500}}"#), "Suspended");
      assert_eq!(label(r#"{"account_standing":{"state":7}}"#), "All good!");
      assert_eq!(label("{}"), "All good!");
   }

   #[test]
   fn button_id_is_never_a_plugin_id() {
      assert_eq!(BUTTON & phoenix_runtime::wasm::OWNED, 0);
      assert!(BUTTON > u64::from(u32::MAX));
   }
}
