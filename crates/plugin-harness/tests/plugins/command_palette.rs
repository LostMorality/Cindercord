use std::{
   thread,
   time::Duration,
};

use phoenix_runtime::{
   wasm::OWNED,
   wasm_button_pressed,
};
use plugin_harness::{
   Api,
   App,
   Method,
   Surface,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// The shortcut that opens the palette, the first thing the plugin holds.
const OPEN: u64 = 1;
/// A command's own hotkey, held after that.
const HOTKEY: u64 = 2;
/// The palette's own keys, held after it and the rules for its search box, in the order it asks for them.
#[derive(Clone, Copy)]
enum Key {
   Down      = 1,
   Enter     = 2,
   Second    = 3,
   Escape    = 4,
   Backspace = 5,
   Actions   = 6,
}

fn press(app: &App, id: u64) {
   wasm_button_pressed(OWNED | id);
   // The press runs apart from the runtime's own count of what is running.
   thread::sleep(Duration::from_millis(150));
   app.elapse(Duration::from_millis(150));
}

/// Opens the palette for the first time and presses its keys.
struct Keys<'a> {
   app:   &'a App,
   first: u64,
}

impl Keys<'_> {
   fn press(&self, key: Key) {
      press(self.app, self.first + key as u64);
   }
}

fn open(app: &App) -> Keys<'_> {
   press(app, OPEN);
   Keys { app, first: 4 }
}

fn shows(app: &App, text: &str) -> bool {
   app.page().texts().contains(&text)
}

scenario!(answers_sums, offers = Surface::Notices, |app| {
   let keys = open(app);
   assert!(app.page().focuses());
   assert!(app.page().texts().is_empty());
   app.page().type_text(0, "2 + 3 * 4");
   for text in ["Calculator", "14", "2 + 3 * 4 =", "Copy Answer", "Equicord"] {
      assert!(shows(app, text), "{text}: {:?}", app.page().texts());
   }
   keys.press(Key::Second);
   for text in ["Expression", "Result", "Copy Answer"] {
      assert!(shows(app, text), "{text}: {:?}", app.page().texts());
   }
   keys.press(Key::Enter);
   assert_eq!(app.copied(), ["14"]);
});

scenario!(lists_every_command_and_pins_one, |app| {
   let keys = open(app);
   keys.press(Key::Down);
   keys.press(Key::Down);
   for text in [
      "Navigation",
      "Go Home",
      "Go to Server",
      "Discord",
      "Manage Plugins",
      "Messaging",
      "Custom",
   ] {
      assert!(shows(app, text), "{text}: {:?}", app.page().texts());
   }
   assert!(!shows(app, "Pinned"));
   keys.press(Key::Actions);
   for text in [
      "Actions",
      "Open Command",
      "Pin Command",
      "Set Alias",
      "Record Hotkey",
   ] {
      assert!(shows(app, text), "{text}: {:?}", app.page().texts());
   }
   keys.press(Key::Down);
   keys.press(Key::Enter);
   assert!(shows(app, "Pinned"), "{:?}", app.page().texts());
   keys.press(Key::Escape);
   assert!(app.toasts().is_empty());
});

scenario!(makes_a_command_and_runs_it, |app| {
   let keys = open(app);
   app.page().type_text(0, "create custom");
   keys.press(Key::Enter);
   assert!(shows(app, "Create Custom Command"));
   keys.press(Key::Enter);
   assert!(shows(app, "Name is required."), "{:?}", app.page().texts());
   app.page().type_text(0, "Docs");
   app.page().type_text(1, "https://example.com/docs");
   keys.press(Key::Enter);
   assert_eq!(app.toasts(), ["Command created."]);
   app.page().type_text(0, "docs");
   assert!(shows(app, "Docs") && shows(app, "Open URL"));
   keys.press(Key::Enter);
   assert_eq!(app.opened(), ["https://example.com/docs"]);
});

scenario!(goes_home, |app| {
   let keys = open(app);
   app.page().type_text(0, "go home");
   keys.press(Key::Enter);
   assert_eq!(app.opened(), ["discord://-/channels/@me"]);
});

scenario!(
   goes_through_the_themes,
   storage = Some(r#"{ "hotkeys": { "discord.toggleTheme": ["ctrl", "shift", "y"] } }"#),
   |app| {
      let mut told = Vec::new();
      for (name, label) in [
         ("light", "Light"),
         ("darker", "Ash"),
         ("dark", "Dark"),
         ("midnight", "Onyx"),
         ("light", "Light"),
      ] {
         press(app, HOTKEY);
         let Some(theme) = app.theme() else {
            // No window surface on this host.
            assert!(app.toasts().is_empty());
            return;
         };
         assert_eq!(theme, name);
         told.push(format!("Theme set to {label}."));
         assert_eq!(app.toasts(), told);
      }
   }
);

scenario!(goes_back_with_backspace, |app| {
   let keys = open(app);
   app.page().type_text(0, "status");
   keys.press(Key::Enter);
   assert!(shows(app, "Do Not Disturb"), "{:?}", app.page().texts());
   thread::sleep(Duration::from_millis(200));
   keys.press(Key::Backspace);
   assert!(!shows(app, "Do Not Disturb"));
});

scenario!(
   a_hotkey_runs_its_command,
   storage = Some(
      r#"{
         "hotkeys": { "custom.1": ["ctrl", "shift", "y"] },
         "customCommands": [
            { "id": "1", "name": "Docs", "kind": "url", "value": "https://example.com/docs" }
         ]
      }"#
   ),
   |app| {
      press(app, HOTKEY);
      assert_eq!(app.opened(), ["https://example.com/docs"]);
   }
);

scenario!(
   the_actions_of_one_result_fit_under_the_search_box,
   storage = Some(
      r#"{
         "customCommands": [
            { "id": "1", "name": "Zebra Quiz", "kind": "url", "value": "https://example.com/docs" }
         ]
      }"#
   ),
   |app| {
      let keys = open(app);
      app.page().type_text(0, "zebra quiz");
      // Six actions of 36 each, and the frame around them.
      let roomy = || {
         app.page()
            .draws(|kind| matches!(kind, phoenix_runtime::PageKind::Box(style) if style.height == Some(276)))
      };
      assert!(!roomy());
      keys.press(Key::Actions);
      assert!(roomy());
   }
);

scenario!(records_a_hotkey, |app| {
   let keys = open(app);
   app.page().type_text(0, "mute");
   keys.press(Key::Actions);
   for _ in 0..3 {
      keys.press(Key::Down);
   }
   keys.press(Key::Enter);
   assert!(
      shows(app, "Press a key combo, Backspace to clear, Esc to cancel"),
      "{:?}",
      app.page().texts()
   );
   // Ctrl+A, the first combination it listens for.
   press(app, keys.first + 7);
   for text in ["Ctrl", "A"] {
      assert!(shows(app, text), "{text}: {:?}", app.page().texts());
   }
});

scenario!(sends_a_dm, |app| {
   let friend = app.user();
   friend.display_name("Somebody");
   friend.befriend();
   let dm = app.dm_with(friend);
   let keys = open(app);
   app.page().type_text(0, "send dm");
   keys.press(Key::Enter);
   app.page().type_text(0, "some");
   assert!(shows(app, "Somebody"), "{:?}", app.page().texts());
   keys.press(Key::Enter);
   keys.press(Key::Enter);
   assert!(
      shows(app, "Add a message or a file."),
      "{:?}",
      app.page().texts()
   );
   app.page().type_text(1, "hello there");
   assert!(shows(app, "Preview"));
   keys.press(Key::Enter);
   let sent = app.raw_requests();
   assert_eq!(sent.len(), 1);
   assert!(
      sent[0]
         .url
         .ends_with(&format!("/channels/{}/messages", dm.id()))
   );
});

scenario!(a_sum_too_deep_is_no_sum, |app| {
   let _keys = open(app);
   app.page().type_text(0, &format!("{}1", "-".repeat(20_000)));
   assert!(shows(app, "No results"), "{:?}", app.page().texts());
   app.page().type_text(0, "2 ^ (1 + 2)");
   assert!(shows(app, "8"), "{:?}", app.page().texts());
});

/// What the palette asked the settings to open.
fn opened_pages(app: &App) -> Vec<Value> {
   app.surface_calls(Surface::SettingsPages)
      .into_iter()
      .filter(|(op, _)| op == "open")
      .map(|(_, args)| args)
      .collect()
}

scenario!(
   opens_the_changelog,
   offers = Surface::SettingsPages,
   |app| {
      let keys = open(app);
      app.page().type_text(0, "changelog");
      assert!(shows(app, "Open Changelog"), "{:?}", app.page().texts());
      keys.press(Key::Enter);
      assert_eq!(opened_pages(app), [json!({ "tab": "changelog" })]);
   }
);

scenario!(
   opens_a_settings_page_of_discords,
   offers = Surface::SettingsPages,
   |app| {
      let keys = open(app);
      app.page().type_text(0, "open settings page");
      keys.press(Key::Enter);
      app.page().type_text(0, "voice");
      assert!(shows(app, "Voice & Video"), "{:?}", app.page().texts());
      keys.press(Key::Enter);
      assert_eq!(opened_pages(app), [json!({ "discord": "voice_and_video" })]);
      assert!(app.toasts().is_empty());
   }
);

/// The keys the palette asked the host to keep from Discord.
fn kept(app: &App) -> Vec<String> {
   app.composer_calls()
      .into_iter()
      .filter(|(op, _)| op == "set-hold-shortcut")
      .map(|(_, args)| args["keys"].as_str().expect("keys").to_owned())
      .collect()
}

fn enter(app: &App, keys: &str) {
   app.composer_event("hold", &json!({ "id": keys, "down": true }));
   app.elapse(Duration::from_millis(150));
}

scenario!(
   keeps_enter_from_the_message_box,
   offers = Surface::Composer,
   |app| {
      assert!(kept(app).is_empty());
      let _keys = open(app);
      assert_eq!(kept(app), ["enter", "ctrl+enter"]);
      app.page().type_text(0, "2 + 3");
      enter(app, "ctrl+enter");
      assert!(shows(app, "Expression"), "{:?}", app.page().texts());
      enter(app, "enter");
      assert_eq!(app.copied(), ["5"]);
      // Closed, it listens no more.
      enter(app, "enter");
      assert_eq!(app.copied(), ["5"]);
   }
);

scenario!(
   enter_is_not_for_a_form_opened_after_it,
   storage = Some(r#"{ "hotkeys": { "custom.create": ["ctrl", "shift", "y"] } }"#),
   |app| {
      app.offers(Surface::Composer);
      press(app, HOTKEY);
      // Past the way back and two other kinds, to tell this form from the next.
      app.page().press_box(3);
      assert!(shows(app, "Text") && !shows(app, "URL"));
      let _ = kept(app);
      app.composer_event("hold", &json!({ "id": "enter", "down": true }));
      // Before the first form is read, another takes its place.
      wasm_button_pressed(OWNED | OPEN);
      wasm_button_pressed(OWNED | HOTKEY);
      app.wait_until("the palette opens again", |app| !kept(app).is_empty());
      app.wait_until("the next form shows", |app| shows(app, "URL"));
      // The first Enter reads its form once this has passed.
      app.elapse(Duration::from_millis(100));
      assert!(!shows(app, "Name is required."));
   }
);

scenario!(a_link_pasted_in_a_message_masks_the_picked_text, |app| {
   let friend = app.user();
   friend.display_name("Somebody");
   friend.befriend();
   let keys = open(app);
   app.page().type_text(0, "send dm");
   keys.press(Key::Enter);
   let page = app.page();
   assert!(!page.masks_links(0));
   assert!(page.masks_links(1));
});

/// Sends two files in a DM where Discord answers with `slots`, and tells where
/// they were uploaded to and what the message says of them.
fn upload_two(app: &App, slots: &Value) -> (Vec<String>, Vec<Value>) {
   const STORAGE: &str = "https://discord-attachments-uploads-prd.storage.googleapis.com/";
   let friend = app.user();
   friend.display_name("Somebody");
   friend.befriend();
   let dm = app.dm_with(friend).id();
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   format!("/channels/{dm}/attachments"),
      },
      200,
      &json!({ "attachments": slots }),
   );
   app.web(STORAGE, 200, &"");
   let keys = open(app);
   app.page().type_text(0, "send dm");
   keys.press(Key::Enter);
   app.page().type_text(0, "some");
   keys.press(Key::Enter);
   for name in ["a", "b"] {
      let path = std::env::temp_dir().join(format!("palette-{}-{name}.txt", std::process::id()));
      std::fs::write(&path, name).expect("the file is written");
      app.pick_path(&path);
      // Past the way back.
      app.page().press_box(1);
      let _ = std::fs::remove_file(&path);
   }
   keys.press(Key::Enter);
   let requests = app.raw_requests();
   let uploads = requests
      .iter()
      .filter(|request| request.method == "PUT")
      .map(|request| {
         let to = request.url.trim_start_matches(STORAGE);
         format!("{} to {to}", String::from_utf8_lossy(&request.body))
      })
      .collect();
   let said = requests
      .iter()
      .filter(|request| request.url.ends_with("/messages"))
      .flat_map(|request| {
         let body = serde_json::from_slice::<Value>(&request.body).expect("Discord gets JSON");
         body["attachments"].as_array().expect("files").clone()
      })
      .map(|file| file["uploaded_filename"].clone())
      .collect();
   (uploads, said)
}

fn slot(id: Option<u32>, name: &str) -> Value {
   json!({
      "id": id,
      "upload_url": format!("https://discord-attachments-uploads-prd.storage.googleapis.com/{name}"),
      "upload_filename": name,
   })
}

scenario!(files_go_to_their_own_slots, |app| {
   let (uploads, said) = upload_two(app, &json!([slot(Some(1), "y"), slot(Some(0), "x")]));
   assert_eq!(uploads, ["a to x", "b to y"]);
   assert_eq!(said, ["x", "y"]);
});

scenario!(slots_without_ids_go_in_order, |app| {
   let (uploads, _) = upload_two(app, &json!([slot(None, "x"), slot(None, "y")]));
   assert_eq!(uploads, ["a to x", "b to y"]);
});

scenario!(a_missing_slot_uploads_nothing, |app| {
   let (uploads, said) = upload_two(app, &json!([slot(Some(1), "y")]));
   assert!(
      uploads.is_empty() && said.is_empty(),
      "{uploads:?} {said:?}"
   );
   assert!(
      shows(app, "Something went wrong."),
      "{:?}",
      app.page().texts()
   );
});

scenario!(a_slot_given_twice_uploads_nothing, |app| {
   let (uploads, said) = upload_two(app, &json!([slot(Some(1), "y"), slot(Some(1), "y")]));
   assert!(
      uploads.is_empty() && said.is_empty(),
      "{uploads:?} {said:?}"
   );
});
