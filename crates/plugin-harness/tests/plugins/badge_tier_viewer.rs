use phoenix_runtime::Surface;
use plugin_harness::{
   App,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const VIEW: &str = "badge-detail-scroller";
const TILE: &str = "badge-tier";

fn last_shown(app: &App) -> Value {
   app.surface_calls(Surface::Profile)
      .into_iter()
      .rfind(|(op, args)| op == "show-badge-tier" && args.get("tile").is_none())
      .map(|(_, args)| args)
      .expect("a tier")
}

fn tooltip(app: &App) -> Value {
   let pins = app.pins(VIEW, 0);
   let eye = pins.iter().find(|pin| pin["press"] == true).expect("an eye");
   eye["tooltip"].clone()
}

scenario!(a_click_on_a_tier_shows_it, |app| {
   app.show_badge(&json!({
      "tiers": [{ "key": "tier-1", "owned": true }, { "key": "tier-2", "owned": false }],
      "tiles": [], "shows": "tier-1", "picked": null, "owned": true, "own": true,
   }));
   assert!(app.surface_calls(Surface::Profile).is_empty(), "Discord's own view stays");
   assert_eq!(tooltip(app), "Only changes locked tiers");

   app.press_pin(TILE, 2);
   assert_eq!(last_shown(app), json!({ "key": "tier-2", "text": "Not unlocked yet" }));
   assert_eq!(tooltip(app), "Show unlocked look");
   assert_eq!(app.pins(VIEW, 0).len(), 3, "the eye, the veil and the lock");
   assert_eq!(app.pins(TILE, 2).len(), 2, "a press and the line around it");
   assert_eq!(app.pins(TILE, 1).len(), 1);

   app.press_pin(VIEW, 0);
   assert_eq!(
      last_shown(app),
      json!({ "key": "tier-2", "text": "Preview \u{2022} Not unlocked yet" })
   );
   assert_eq!(tooltip(app), "Show as locked");
   assert_eq!(app.pins(VIEW, 0).len(), 1, "no lock on the unlocked look");

   app.press_pin(TILE, 1);
   assert_eq!(last_shown(app), json!({ "key": "tier-1", "text": "Unlocked" }));
});

scenario!(the_eye_unlocks_a_badge_without_a_click, |app| {
   let badge = json!({
      "tiers": [{ "key": "tier-1", "owned": false }], "tiles": [],
      "shows": "tier-1", "picked": null, "owned": false, "own": false,
   });
   app.show_badge(&badge);
   assert!(app.surface_calls(Surface::Profile).is_empty());
   app.press_pin(VIEW, 0);
   assert_eq!(
      last_shown(app),
      json!({ "key": "tier-1", "text": "Preview \u{2022} Not unlocked yet" })
   );
   app.press_pin(VIEW, 0);
   assert_eq!(last_shown(app), json!({}), "back to Discord's own view");
});

scenario!(the_tier_on_screen_is_marked, |app| {
   let badge = |tiles: Value, picked: Value| {
      json!({
         "tiers": [{ "key": "tier-1", "owned": true }, { "key": "tier-2", "owned": false }],
         "tiles": tiles, "shows": "tier-1", "picked": picked, "owned": true, "own": true,
      })
   };
   app.show_badge(&badge(json!([]), json!(null)));
   assert_eq!(app.pins(TILE, 1).len(), 1);
   app.show_badge(&badge(json!(["1", "2"]), json!(null)));
   assert_eq!(app.pins(TILE, 1).len(), 2, "the one Discord opened on");
   assert_eq!(app.pins(TILE, 2).len(), 1);
   assert!(app.surface_calls(Surface::Profile).is_empty(), "Discord's own view stays");

   app.press_pin(TILE, 2);
   app.show_badge(&badge(json!([]), json!("tier-2")));
   app.show_badge(&badge(json!(["1", "2"]), json!("tier-2")));
   assert_eq!(app.pins(TILE, 1).len(), 1);
   assert_eq!(app.pins(TILE, 2).len(), 2, "the pick of a badge returned to");
});
