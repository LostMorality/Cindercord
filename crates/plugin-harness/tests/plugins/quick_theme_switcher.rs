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

fn theme(name: &str, online: bool) -> serde_json::Value {
   serde_json::json!({ "name": name, "enabled": false, "online": online })
}

/// Ctrl+Shift+Right once the plugin has started anew, after the 11 shortcuts
/// of its first start.
const NEXT: u64 = OWNED | 12;

/// Which theme shows after Ctrl+Shift+Right is pressed.
fn next(app: &App) -> Option<String> {
   wasm_button_pressed(NEXT);
   app.elapse(std::time::Duration::from_secs(5));
   app.themes().as_array()?.iter().find_map(|theme| {
      (theme["enabled"] == true).then(|| theme["name"].as_str().unwrap_or_default().to_owned())
   })
}

scenario!(online_themes_join_the_local_ones, |app| {
   app.hold_themes(serde_json::json!([
      theme("a.css", false),
      theme("b.css", true),
      theme("c.css", false),
   ]));
   app.restart();
   assert_eq!(next(app).as_deref(), Some("b.css"));
   assert_eq!(next(app).as_deref(), Some("c.css"));
   app.setting("includeOnline").switch(false);
   assert_eq!(app.toasts().last().unwrap(), "Removed 1 theme");
   assert_eq!(next(app).as_deref(), Some("a.css"));
   assert_eq!(next(app).as_deref(), Some("c.css"));
   app.setting("includeOnline").switch(true);
   app.setting("includeLocal").switch(false);
   assert_eq!(next(app).as_deref(), Some("b.css"));
   // One more link counts as a theme, not as a local one.
   app.hold_themes(serde_json::json!([
      theme("a.css", false),
      theme("b.css", true),
      theme("d.css", true),
   ]));
   app.elapse(std::time::Duration::from_secs(5));
   assert_eq!(app.toasts().last().unwrap(), "Added 1 theme");
});
