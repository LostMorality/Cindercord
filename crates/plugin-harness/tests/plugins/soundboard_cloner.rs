use std::{
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   sync::{
      Arc,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   thread,
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   Control,
   PageEvent,
   PageKind,
   PageNode,
};
use plugin_harness::{
   Api,
   App,
   Change,
   Method,
   Surface,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// Longer than the footer holds still after its buttons change.
const GUARD: Duration = Duration::from_millis(450);

fn read(path: &str) -> Api {
   Api::Other {
      method: Method::Get,
      path:   path.to_owned(),
   }
}

fn sound(id: u64, name: &str) -> Value {
   json!({
      "sound_id": id.to_string(),
      "name": name,
      "volume": 0.5,
      "emoji_id": null,
      "emoji_name": "🎺",
   })
}

/// Seven and Nine are the account's own, Eight is not, and Nine has no sounds.
fn servers(app: &App) {
   app.offers(Surface::Menus);
   app.offers(Surface::Audio);
   app.restart();
   app.reply_with(
      read("/users/@me/guilds?limit=200"),
      200,
      &json!([
         { "id": "7", "name": "Seven", "owner": true, "permissions": "8", "features": ["SOUNDBOARD"] },
         { "id": "8", "name": "Eight", "owner": false, "permissions": "0", "features": ["SOUNDBOARD"] },
         { "id": "9", "name": "Nine", "owner": true, "permissions": "8", "features": [] },
      ]),
   );
   for (id, name) in [("7", "Seven"), ("9", "Nine")] {
      app.reply_with(
         read(&format!("/guilds/{id}")),
         200,
         &json!({ "id": id, "name": name, "premium_tier": 0, "features": [] }),
      );
   }
   for (id, sounds) in [
      (7, vec![sound(70, "airhorn"), sound(71, "ding")]),
      (8, vec![
         sound(80, "Airhorn"),
         sound(81, "bruh"),
         sound(82, "crickets"),
      ]),
      (9, Vec::new()),
   ] {
      app.reply_with(
         read(&format!("/guilds/{id}/soundboard-sounds")),
         200,
         &json!({ "items": sounds }),
      );
   }
   app.reply_with(
      read("/soundboard-default-sounds"),
      200,
      &json!([sound(1, "quack")]),
   );
   for id in [70, 71, 80, 81, 82] {
      app.web_bytes(
         &format!("https://cdn.discordapp.com/soundboard-sounds/{id}"),
         200,
         b"OggSsound",
      );
   }
}

fn open(app: &App) {
   servers(app);
   app.setting("openCloner").press();
}

fn shows(app: &App, text: &str) -> bool {
   app.page().texts().contains(&text)
}

fn has(app: &App, button: &str) -> bool {
   app.page().buttons().contains(&button)
}

/// Presses the button `label`, once the footer takes presses.
fn press(app: &App, label: &str) {
   app.elapse(GUARD);
   let page = app.page();
   let at = page
      .buttons()
      .iter()
      .position(|button| *button == label)
      .unwrap_or_else(|| panic!("no {label:?} among {:?}", page.buttons()));
   page.press(at);
}

/// Opens the server menu's row `child` on server `id`.
fn menu(app: &App, id: u64, child: &str) {
   app.press_menu_row("guild", &json!({ "guild_id": id.to_string() }), &[
      "clone-sounds",
      child,
   ]);
}

/// Goes to the last step with Eight's three sounds on their way to Seven.
fn clone_eight(app: &App) {
   menu(app, 8, "all");
   // Create a new server, Seven, Nine.
   app.page().press_box(1);
   press(app, "Start Cloning");
}

fn uploads(app: &App) -> Vec<Value> {
   app.raw_requests()
      .iter()
      .filter(|request| request.method == "POST")
      .filter_map(|request| serde_json::from_slice(&request.body).ok())
      .collect()
}

scenario!(the_settings_button_opens_the_picker, |app| {
   open(app);
   assert!(shows(app, "Clone Sounds"));
   assert!(shows(
      app,
      "Pick the sounds you want to copy. Press ▶ to hear one, ⭳ to save one to your PC."
   ));
   for row in [
      "Seven",
      "2 sounds",
      "Eight",
      "3 sounds",
      "Discord Defaults",
      "1 sound",
   ] {
      assert!(shows(app, row), "{row} among {:?}", app.page().texts());
   }
   assert!(!shows(app, "Nine"), "a server without sounds is listed");
   assert!(shows(app, "SEVEN: 2 SOUNDS"));
   assert!(shows(app, "airhorn") && shows(app, "ding") && !shows(app, "bruh"));
   assert_eq!(app.page().buttons(), [
      "Select These",
      "Clear All",
      "Save Selected (0)",
      "Play",
      "Save to your PC",
      "Play",
      "Save to your PC",
      "Cancel",
      "Next (0)",
   ]);
   assert!(app.page().focuses(), "the search box has the cursor");
   // Nothing is picked, so there is no next step yet.
   press(app, "Next (0)");
   assert!(shows(app, "SEVEN: 2 SOUNDS"));
});

scenario!(picking_a_server_shows_its_sounds, |app| {
   open(app);
   app.page().press_box(1);
   assert!(shows(app, "EIGHT: 3 SOUNDS"));
   assert!(shows(app, "bruh") && !shows(app, "ding"));
   let asked = app.requests().len();
   app.page().press_box(0);
   assert!(shows(app, "SEVEN: 2 SOUNDS"));
   assert_eq!(app.requests().len(), asked, "the sounds load once");
});

scenario!(a_search_looks_in_every_server, |app| {
   open(app);
   app.page().type_text(0, " AIR ");
   assert!(shows(app, "2 MATCHS FOR \"AIR\""));
   assert!(shows(app, "airhorn") && shows(app, "Airhorn") && !shows(app, "ding"));
   app.page().type_text(0, "nothing like it");
   assert!(shows(app, "No sounds match that search."));
   assert!(shows(app, "0 MATCHS FOR \"NOTHING LIKE IT\""));
   // A server in the list ends the search.
   app.page().press_box(1);
   assert!(shows(app, "EIGHT: 3 SOUNDS"));
   assert_eq!(app.page().reopened_inputs(), [""]);
});

scenario!(sounds_are_ticked_alone_and_together, |app| {
   open(app);
   // Three servers, then the tiles.
   app.page().press_box(3);
   assert!(shows(app, "✓") && has(app, "Next (1)") && has(app, "Save Selected (1)"));
   app.page().press_box(3);
   assert!(!shows(app, "✓") && has(app, "Next (0)"));

   press(app, "Select These");
   assert!(has(app, "Next (2)") && has(app, "Clear These"));
   app.page().press_box(1);
   assert!(has(app, "Select These"), "Eight's sounds are not ticked");
   press(app, "Select These");
   assert!(has(app, "Next (5)"));
   // Each server says how many of its sounds are ticked.
   assert!(shows(app, "2") && shows(app, "3"));
   press(app, "Clear These");
   assert!(has(app, "Next (2)"), "Seven's stay ticked");
   press(app, "Clear All");
   assert!(has(app, "Next (0)") && !shows(app, "2"));
});

scenario!(a_sound_plays_and_stops, |app| {
   open(app);
   press(app, "Play");
   assert!(has(app, "Stop"));
   let playing = app.playing();
   assert_eq!(playing.len(), 1);
   assert!(
      (playing[0].volume - 25.0).abs() < 0.01,
      "its own half of the setting's half"
   );
   app.finish(&playing[0]);
   assert!(!has(app, "Stop"));
   press(app, "Play");
   press(app, "Stop");
   assert!(app.playing().is_empty() && !has(app, "Stop"));
});

scenario!(a_destination_is_chosen_and_left, |app| {
   open(app);
   press(app, "Select These");
   press(app, "Next (2)");
   assert!(shows(app, "Choose where they go."));
   for text in [
      "SELECTED",
      "2 sounds",
      "Create a new server",
      "A fresh server has 8 sound slots",
      "Sounds 2/8",
      "Sounds 0/8",
      "Skip duplicates",
      "Keep emojis",
      "New servers when full",
      "Make up to 3 extra servers once this one runs out of slots.",
      "Pick where the sounds go.",
   ] {
      assert!(shows(app, text), "{text} among {:?}", app.page().texts());
   }
   assert!(!shows(app, "Eight"), "no permission to add sounds there");
   // It does nothing until a server is picked.
   press(app, "Start Cloning");
   assert!(shows(app, "Choose where they go."));

   app.page().press_box(2);
   assert!(shows(app, "Nine has room for 8 sounds."));
   assert!(shows(
      app,
      "Duplicates are skipped, so fewer may get copied."
   ));

   app.page().press_box(0);
   assert!(shows(app, "The new server has room for 8 sounds."));
   assert_eq!(app.page().reopened_inputs(), ["", "Sound Vault"]);

   app.page().type_text(0, "sev");
   assert!(shows(app, "Seven") && !shows(app, "Nine"));
   app.page().type_text(0, "zzz");
   assert!(shows(app, "No matching servers you can add sounds to"));

   press(app, "Back");
   assert!(shows(app, "SEVEN: 2 SOUNDS") && has(app, "Next (2)"));
});

scenario!(the_plan_counts_what_will_not_fit, |app| {
   servers(app);
   let many = (100..120)
      .map(|id| sound(id, &format!("sound {id}")))
      .collect::<Vec<_>>();
   app.reply_with(read("/guilds/8/soundboard-sounds"), 200, &json!(many));
   app.setting("maxOverflowServers").number(1.0);
   menu(app, 8, "all");
   assert!(shows(app, "20 sounds"));
   app.page().press_box(0);
   assert!(shows(
      app,
      "12 sounds won't fit and will be skipped. Turn on \"New servers when full\" to fit \
       everything."
   ));
   app.setting("overflowServers").switch(true);
   menu(app, 8, "all");
   app.page().press_box(0);
   assert!(shows(app, "Name for extra servers"));
   assert!(shows(app, "Will create 1 extra server for the rest."));
   assert!(shows(
      app,
      "4 sounds won't fit and will be skipped (it would need 2 extra servers, the limit is 1)."
   ));
   app.page().type_text(2, "x");
   assert!(shows(app, "Server names need at least 2 characters."));
});

scenario!(a_clone_copies_and_skips, |app| {
   servers(app);
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   "/guilds/7/soundboard-sounds".to_owned(),
      },
      200,
      &sound(700, "copy"),
   );
   app.setting("uploadDelay").number(0.0);
   clone_eight(app);
   app.wait_until("the clone", |app| has(app, "Clone More"));

   let uploads = uploads(app);
   assert_eq!(uploads.len(), 2);
   assert_eq!(uploads[0]["name"], "bruh");
   assert_eq!(uploads[0]["volume"], 0.5);
   assert_eq!(uploads[0]["emoji_name"], "🎺");
   assert_eq!(uploads[0]["sound"], "data:audio/ogg;base64,T2dnU3NvdW5k");
   for text in [
      "Done.",
      "2 copied",
      "1 skipped",
      "0 failed",
      "0 left",
      "Seven",
      "\"Airhorn\" is already in Seven",
      "Copied to Seven",
   ] {
      assert!(shows(app, text), "{text} among {:?}", app.page().texts());
   }
   assert!(
      app.toasts()
         .contains(&"Sound clone finished: 2/3 copied (1 skipped)".to_owned())
   );

   // The copies count as Seven's own by now, one of them as both came back
   // under one id.
   let asked = app.requests().len();
   press(app, "Clone More");
   assert!(shows(app, "EIGHT: 3 SOUNDS") && has(app, "Next (0)"));
   assert_eq!(app.requests().len(), asked, "what is known shows at once");
   app.page().press_box(0);
   assert!(shows(app, "SEVEN: 3 SOUNDS"));
   menu(app, 7, "progress");
   assert!(shows(app, "2 copied") && has(app, "Close"));
});

scenario!(a_rate_limit_waits_and_can_be_cancelled, |app| {
   servers(app);
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   "/guilds/7/soundboard-sounds".to_owned(),
      },
      429,
      &json!({ "message": "You are being rate limited.", "retry_after": 60.0 }),
   );
   clone_eight(app);
   let waits = |app: &App| {
      app.page()
         .texts()
         .iter()
         .any(|text| text.starts_with("Rate limited by Discord. Going again in "))
   };
   app.wait_until("the wait", waits);
   assert!(shows(
      app,
      "You can close this window. Copying keeps going in the background."
   ));

   // Closing the window leaves the clone alone.
   press(app, "Hide");
   app.setting("openCloner").press();
   assert!(waits(app));
   press(app, "Cancel Clone");
   app.wait_until("the cancel", |app| has(app, "Close"));
   assert!(shows(app, "Cancelled") && shows(app, "Cancelled."));
   assert!(
      app.toasts()
         .contains(&"Sound clone cancelled: 0/3 copied (1 skipped)".to_owned())
   );
   assert_eq!(uploads(app).len(), 1);
});

scenario!(a_new_server_is_made_first, |app| {
   servers(app);
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   "/guilds".to_owned(),
      },
      200,
      &json!({ "id": "50", "name": "Vault" }),
   );
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   "/guilds/50/soundboard-sounds".to_owned(),
      },
      200,
      &sound(500, "copy"),
   );
   app.setting("uploadDelay").number(0.0);
   menu(app, 7, "all");
   app.page().press_box(0);
   app.page().type_text(1, " Vault ");
   press(app, "Start Cloning");
   app.wait_until("the clone", |app| has(app, "Clone More"));
   assert_eq!(uploads(app)[0]["name"], "Vault");
   for text in [
      "Creating server \"Vault\"…",
      "Created server \"Vault\"",
      "NEW",
      "2 copied",
   ] {
      assert!(shows(app, text), "{text} among {:?}", app.page().texts());
   }
});

fn loads(app: &App, id: u64) -> usize {
   let path = format!("/guilds/{id}/soundboard-sounds");
   app.requests()
      .iter()
      .filter(|request| **request == read(&path))
      .count()
}

fn has_sounds(app: &App, id: u64, sounds: &[Value]) {
   app.reply_with(
      read(&format!("/guilds/{id}/soundboard-sounds")),
      200,
      &json!({ "items": sounds }),
   );
}

/// Discord tells that `sound` was added to server `id`.
fn adds(app: &App, id: u64, mut sound: Value) {
   sound["guild_id"] = json!(id.to_string());
   app.gateway_event("GUILD_SOUNDBOARD_SOUND_CREATE", &sound);
}

scenario!(changes_show_without_loading_again, |app| {
   open(app);
   app.gateway_event(
      "GUILD_SOUNDBOARD_SOUND_DELETE",
      &json!({ "guild_id": "7", "sound_id": "70" }),
   );
   adds(app, 7, sound(72, "gong"));
   app.setting("openCloner").press();
   assert!(shows(app, "ding") && shows(app, "gong") && !shows(app, "airhorn"));
   assert_eq!((loads(app, 7), loads(app, 8)), (1, 1));
   // It may carry only some of the sounds, so the server is asked again.
   app.gateway_event(
      "GUILD_SOUNDBOARD_SOUNDS_UPDATE",
      &json!({ "guild_id": "7", "soundboard_sounds": [sound(71, "dong")] }),
   );
   app.setting("openCloner").press();
   assert_eq!((loads(app, 7), loads(app, 8)), (2, 1));
});

scenario!(sounds_saved_from_the_menu_stay_true, |app| {
   servers(app);
   menu(app, 7, "save");
   menu(app, 9, "save");
   let rows = |id: u64| {
      let rows = app.menu_rows("guild", &json!({ "guild_id": id.to_string() }));
      rows[0]["children"].as_array().map_or(0, Vec::len)
   };
   assert_eq!((rows(7), rows(9)), (3, 1));
   adds(app, 7, sound(72, "gong"));
   adds(app, 9, sound(90, "first"));
   assert_eq!(rows(9), 3, "Nine has sounds to clone now");
   app.setting("openCloner").press();
   assert!(shows(app, "SEVEN: 3 SOUNDS") && shows(app, "gong"));
   assert!(shows(app, "Nine"));
});

scenario!(the_slots_count_what_changed, |app| {
   open(app);
   press(app, "Select These");
   adds(app, 7, sound(72, "gong"));
   press(app, "Next (2)");
   assert!(shows(app, "Sounds 3/8"), "among {:?}", app.page().texts());
   press(app, "Back");

   // A new session may have missed changes, so the counts load again.
   has_sounds(
      app,
      7,
      &(70..75).map(|id| sound(id, "one")).collect::<Vec<_>>(),
   );
   app.change(Change::SignedIn);
   press(app, "Next (2)");
   assert!(shows(app, "Sounds 5/8"), "among {:?}", app.page().texts());
   app.page().press_box(1);
   assert!(shows(app, "Seven has room for 3 sounds."));
});

scenario!(a_count_that_failed_loads_again, |app| {
   servers(app);
   app.reply(read("/guilds/7/soundboard-sounds"), 500);
   app.setting("openCloner").press();
   assert!(!shows(app, "Seven"));
   press(app, "Select These");
   has_sounds(app, 7, &[sound(70, "airhorn"), sound(71, "ding")]);
   press(app, "Next (3)");
   assert!(shows(app, "Sounds 2/8"), "among {:?}", app.page().texts());
});

scenario!(the_pressed_server_loads_first, |app| {
   servers(app);
   let listed = (10..30)
      .map(|id| {
         json!({
            "id": id.to_string(),
            "name": format!("Server {id}"),
            "owner": false,
            "permissions": "0",
            "features": ["SOUNDBOARD"],
         })
      })
      .collect::<Vec<_>>();
   app.reply_with(read("/users/@me/guilds?limit=200"), 200, &json!(listed));
   for id in 10..30 {
      has_sounds(app, id, &[sound(id * 10, "one")]);
   }
   menu(app, 29, "all");
   let asked = app
      .requests()
      .iter()
      .filter(|request| matches!(request, Api::Other { path, .. } if path.ends_with("-sounds")))
      .position(|request| *request == read("/guilds/29/soundboard-sounds"));
   // Four go out at once, in any order.
   assert!(asked.is_some_and(|at| at < 4), "asked {asked:?}");
   assert!(shows(app, "Choose where they go.") && shows(app, "1 sound"));
});

/// The open dialog, with its id.
fn dialog() -> (u64, PageNode) {
   (1..200)
      .rev()
      .map(|id| 1 << 63 | id)
      .find_map(|id| Some((id, phoenix_runtime::wasm_page_tree(id)?)))
      .expect("a dialog is open")
}

fn nodes<'node>(node: &'node PageNode, found: &mut Vec<&'node PageNode>) {
   found.push(node);
   for child in &node.children {
      nodes(child, found);
   }
}

fn saved_volume() -> f64 {
   phoenix_runtime::plugins()
      .into_iter()
      .find(|plugin| plugin.name == "soundboard-cloner")
      .expect("it runs")
      .settings
      .into_iter()
      .find_map(|setting| {
         match setting.control {
            Control::Slider { value, .. } if setting.key == "previewVolume" => Some(value),
            _ => None,
         }
      })
      .expect("the volume setting")
}

scenario!(the_slider_and_the_setting_are_one, |app| {
   open(app);
   let (id, root) = dialog();
   let mut found = Vec::new();
   nodes(&root, &mut found);
   let slider = found
      .iter()
      .find(|node| matches!(node.kind, PageKind::Slider { .. }))
      .expect("the slider")
      .key;
   phoenix_runtime::wasm_page_event(id, PageEvent::Typed(slider, "20".to_owned()));
   app.elapse(Duration::ZERO);
   assert!((saved_volume() - 20.0).abs() < 0.01);
   assert!(shows(app, "20%"));
   app.setting("previewVolume").number(80.0);
   assert!(shows(app, "80%"), "among {:?}", app.page().texts());
});

scenario!(
   an_older_versions_volume_is_kept,
   storage = Some(r#"{ "previewVolume": 35 }"#),
   |app| {
      assert!((saved_volume() - 35.0).abs() < 0.01);
      app.setting("previewVolume").number(60.0);
      app.restart();
      assert!((saved_volume() - 60.0).abs() < 0.01);
   }
);

scenario!(a_cancel_leaves_a_stalled_request, |app| {
   servers(app);
   menu(app, 8, "all");
   app.page().press_box(1);
   let answered = Arc::new(AtomicBool::new(false));
   let answer = Arc::clone(&answered);
   app.before_reply(move || {
      while !answer.load(Ordering::Acquire) {
         thread::sleep(Duration::from_millis(10));
      }
   });
   let within = |done: &dyn Fn() -> bool| {
      let started = Instant::now();
      while !done() && started.elapsed() < Duration::from_secs(3) {
         thread::sleep(Duration::from_millis(20));
      }
      done()
   };
   // A press waits for the plugin to settle, which the request keeps it from.
   thread::scope(|scope| {
      scope.spawn(|| press(app, "Start Cloning"));
      let started = within(&|| has(app, "Cancel Clone"));
      thread::sleep(GUARD);
      scope.spawn(|| {
         let page = app.page();
         let at = page
            .buttons()
            .iter()
            .position(|label| *label == "Cancel Clone");
         page.press(at.unwrap_or_default());
      });
      let cancelled = within(&|| {
         app.toasts()
            .contains(&"Sound clone cancelled: 0/3 copied".to_owned())
      });
      answered.store(true, Ordering::Release);
      assert!(started && cancelled);
   });
});

scenario!(an_upload_that_fails_after_a_cancel_counts, |app| {
   servers(app);
   let upload = || {
      Api::Other {
         method: Method::Post,
         path:   "/guilds/7/soundboard-sounds".to_owned(),
      }
   };
   app.reply_with(upload(), 200, &sound(700, "copy"));
   app.setting("uploadDelay").number(1000.0);
   clone_eight(app);
   app.wait_until("the first copy", |app| shows(app, "1 copied"));
   app.reply_with(upload(), 500, &json!({ "message": "Something broke" }));
   app.before_reply(|| thread::sleep(Duration::from_millis(1500)));
   let started = Instant::now();
   while uploads(app).len() < 2 && started.elapsed() < Duration::from_secs(5) {
      thread::sleep(Duration::from_millis(20));
   }
   let page = app.page();
   let at = page
      .buttons()
      .iter()
      .position(|label| *label == "Cancel Clone")
      .expect("it runs");
   page.press(at);
   app.wait_until("the cancel", |app| has(app, "Close"));
   for text in ["Cancelled.", "Something broke", "1 copied", "1 failed"] {
      assert!(shows(app, text), "{text} among {:?}", app.page().texts());
   }
});

scenario!(saved_names_lose_only_their_accents, |app| {
   servers(app);
   for (name, file) in [
      ("Caf\u{e9}", "Cafe"),
      ("R\u{e9}sum\u{e9}", "Resume"),
      ("E\u{301}t\u{e9} \u{1d4d0}\u{fb01} 2", "Ete_Afi_2"),
      ("a__b! c", "a__b_c"),
      ("\u{97f3}", "sound_70"),
   ] {
      has_sounds(app, 7, &[sound(70, name)]);
      menu(app, 7, "save");
      // With no page open, asking for one tells what the plugin called.
      let calls = catch_unwind(AssertUnwindSafe(|| drop(app.page())))
         .expect_err("no page is open")
         .downcast::<String>()
         .expect("a formatted panic");
      assert!(
         calls.contains(&format!("save_path {file}.ogg")),
         "{file} in {calls}"
      );
   }
});

scenario!(the_new_servers_name_stays_by_its_row, |app| {
   open(app);
   press(app, "Select These");
   press(app, "Next (2)");
   app.page().type_text(0, "zzz");
   app.page().press_box(0);
   let (_, root) = dialog();
   let mut found = Vec::new();
   nodes(&root, &mut found);
   let name = found
      .iter()
      .position(|node| matches!(&node.kind, PageKind::Input { text, .. } if text == "Sound Vault"))
      .expect("the name box");
   let note = found
      .iter()
      .position(|node| {
         matches!(&node.kind, PageKind::Label(label)
            if label.text == "No matching servers you can add sounds to")
      })
      .expect("the note");
   assert!(name < note);
});

scenario!(a_search_draws_every_match, |app| {
   servers(app);
   let many = (1000..1950)
      .map(|id| sound(id, &format!("sound {id}")))
      .collect::<Vec<_>>();
   has_sounds(app, 8, &many);
   app.setting("openCloner").press();
   app.page().type_text(0, "sound");
   assert!(shows(app, "950 MATCHS FOR \"SOUND\""));
   app.wait_until("the last tile", |app| shows(app, "sound 1949"));
   let page = app.page();
   let drawn = page
      .texts()
      .iter()
      .filter(|text| text.starts_with("sound 1"))
      .count();
   assert_eq!(drawn, 950, "each is drawn once");
   // Three servers, then the tiles.
   page.press_box(3 + 949);
   assert!(has(app, "Next (1)"));
   app.page().type_text(0, "sound 1949");
   assert!(shows(app, "✓"));
});

scenario!(the_server_menu_offers_what_it_can, |app| {
   open(app);
   let labels = |id: u64| {
      let rows = app.menu_rows("guild", &json!({ "guild_id": id.to_string() }));
      rows[0]["children"]
         .as_array()
         .expect("a submenu")
         .iter()
         .map(|row| row["label"].as_str().unwrap_or_default().to_owned())
         .collect::<Vec<_>>()
   };
   assert_eq!(labels(7), [
      "Pick Sounds…",
      "Clone All Sounds…",
      "Save All Sounds…",
   ]);
   assert_eq!(labels(9), ["Pick Sounds…"]);
   menu(app, 8, "pick");
   assert!(shows(app, "EIGHT: 3 SOUNDS") && has(app, "Next (0)"));
});
