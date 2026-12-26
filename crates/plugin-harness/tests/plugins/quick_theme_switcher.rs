use phoenix_runtime::{
   wasm::OWNED,
   wasm_button_pressed,
};
use plugin_harness::{
   App,
   scenario,
};

/// Presses every shortcut the plugin holds, whose ids count up from 1.
fn press_all(app: &App) {
   for id in (1..100).map(|id| OWNED | id) {
      wasm_button_pressed(id);
   }
   app.elapse(std::time::Duration::from_millis(200));
}

scenario!(reloads_and_leaves_no_themes_alone, |app| {
   press_all(app);
   assert_eq!(
      app.toasts(),
      ["Reloaded 0 themes"; 7],
      "one for each key that can be the last of the three, and each arrow with them"
   );
});

scenario!(settings_change_without_a_word_when_nothing_changed, |app| {
   app.setting("includeLocal").switch(false);
   app.setting("includeLocal").switch(true);
   app.setting("sortOrder").pick("reverse");
   app.setting("sortOrder").pick("recent");
   assert!(app.toasts().is_empty());
});

scenario!(lets_the_shortcuts_go_when_turned_off, |app| {
   app.turn(false);
   press_all(app);
   assert!(app.toasts().is_empty());
});
