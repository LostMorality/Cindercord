use std::{
   fs,
   time::Duration,
};

use phoenix_runtime::Surface;
use plugin_harness::{
   App,
   Host,
   scenario,
};

fn card(app: &App) -> String {
   app.settings_card(Some("dictionaryPanel"))
      .expect("the dictionary")
      .texts()
      .join("\n")
}

/// The dictionary panel once the words of `list` were imported.
fn import(app: &App, list: &str) -> String {
   let path = std::env::temp_dir().join(format!("sunbird-words-{}.txt", std::process::id()));
   fs::write(&path, list).unwrap();
   app.pick_path(&path);
   let panel = app
      .settings_card(Some("dictionaryPanel"))
      .expect("the dictionary");
   let at = panel
      .buttons()
      .iter()
      .position(|label| *label == "Import")
      .unwrap();
   panel.press(at);
   fs::remove_file(&path).unwrap();
   card(app)
}

scenario!(
   words_that_could_not_be_saved_say_so_and_are_tried_again,
   offers = Surface::Composer,
   |app| {
      // The settings page only takes nodes from the next start on.
      app.offers(Surface::SettingsPages);
      app.restart();
      let failed = "Couldn't save your dictionary";
      let panel = import(app, "blorple\n");
      assert!(panel.contains("Added 1 word."), "{panel}");
      assert!(!app.toasts().iter().any(|toast| toast == failed));

      // A folder where the file goes fails every write. The host tells with the
      // next one.
      let file = phoenix_runtime::state()
         .unwrap()
         .storage_path("autocorrect");
      app.elapse(Duration::from_millis(500));
      fs::remove_file(&file).unwrap();
      fs::create_dir_all(file.join("in the way")).unwrap();
      let _ = import(app, "zindle\n");
      app.elapse(Duration::from_millis(500));
      let panel = import(app, "quaffle\n");
      assert!(
         panel.contains("Added 1 word, but your dictionary couldn't be saved."),
         "{panel}"
      );
      assert!(app.toasts().iter().any(|toast| toast == failed));

      app.elapse(Duration::from_millis(500));
      fs::remove_dir_all(&file).unwrap();
      // The same words again are no new ones, but still try to save.
      let _ = import(app, "quaffle\n");
      let panel = import(app, "quaffle\n");
      assert!(panel.contains("Added 0 words."), "{panel}");
      app.elapse(Duration::from_millis(500));
      let saved = fs::read_to_string(&file).unwrap();
      assert!(
         ["blorple", "zindle", "quaffle"]
            .iter()
            .all(|word| saved.contains(word)),
         "{saved}"
      );
   }
);

scenario!(
   enter_adds_the_word_typed,
   offers = Surface::Composer,
   |app| {
      app.offers(Surface::SettingsPages);
      app.restart();
      let panel = app
         .settings_card(Some("dictionaryPanel"))
         .expect("the dictionary");
      assert!(panel.press_enter(0, "blorple"));
      assert!(card(app).contains("blorple"));
      assert!(!panel.press_escape(0));
   }
);

scenario!(
   a_fixed_word_is_marked_and_chips_say_their_keys,
   offers = Surface::Composer,
   |app| {
      app.wait_until("the word list", |app| {
         let draft = serde_json::json!({ "channel": "9", "text": "recieve", "selection": [7, 7] });
         app.hold_draft(draft.clone());
         app.composer_event("draft-changed", &draft);
         app.composer_calls()
            .iter()
            .any(|(op, args)| op == "set-strip" && args["chips"].is_array())
      });
      let draft = serde_json::json!({ "channel": "9", "text": "a recieve", "selection": [9, 9] });
      app.hold_draft(draft.clone());
      app.composer_event("draft-changed", &draft);
      let calls = app.composer_calls();
      let (_, strip) = calls.iter().rfind(|(op, _)| op == "set-strip").expect("a strip");
      let chips = strip["chips"].as_array().expect("chips");
      let press = if matches!(app.host(), Host::Macos) { "\u{2303}" } else { "Alt+" };
      assert_eq!(chips[0]["tooltip"], format!("Use \u{201c}recieve\u{201d} ({press}1)"));
      assert_eq!(chips[1]["tooltip"], format!("Use \u{201c}receive\u{201d} ({press}2)"));

      let space = serde_json::json!({
         "key": "space", "text": " ", "ctrl": false, "alt": false, "shift": false, "meta": false,
      });
      let answer = app.composer_filter("key", &space).expect("an answer");
      assert_eq!(answer["handled"], true, "{answer}");
      let calls = app.composer_calls();
      let args = |name: &str| {
         calls.iter().find(|(op, _)| op == name).map(|(_, args)| args.clone())
      };
      assert_eq!(
         args("replace-range"),
         Some(serde_json::json!({ "start": 2, "end": 9, "text": "receive " }))
      );
      assert_eq!(
         args("set-mark"),
         Some(serde_json::json!({ "start": 2, "text": "receive" }))
      );
   }
);

scenario!(
   words_are_shared_with_discord_and_only_those_taught_are_taken_back,
   offers = Surface::Composer,
   |app| {
      // What Discord's spellcheck was asked since the last time.
      let asked = || {
         app.composer_calls()
            .into_iter()
            .filter(|(op, _)| op.starts_with("spell-"))
            .map(|(op, args)| format!("{op} {}", args["words"]))
            .collect::<Vec<_>>()
      };
      let taught = |words: &[&str]| {
         app.spell_changed(false, words);
         app.elapse(Duration::from_millis(100));
      };
      let remove = |word: &str| {
         let panel = app
            .settings_card(Some("dictionaryPanel"))
            .expect("the dictionary");
         let texts = panel.texts();
         let at = texts.iter().position(|held| *held == word).unwrap();
         let crosses = texts[..at].iter().filter(|text| **text == "\u{d7}");
         // The first one is "Try again", as no word list loads here.
         panel.press_box(1 + crosses.count());
      };
      app.offers(Surface::SettingsPages);
      app.restart();
      let _ = import(app, "blorple\nzindle\n");
      app.elapse(Duration::from_millis(100));
      assert_eq!(asked(), [r#"spell-learn ["blorple","zindle"]"#]);

      // Discord knew the other one already.
      taught(&["blorple"]);
      remove("zindle");
      assert!(asked().is_empty());
      remove("blorple");
      assert_eq!(asked(), [r#"spell-unlearn ["blorple"]"#]);

      app.setting("shareWithDiscord").switch(false);
      let _ = import(app, "quaffle\n");
      app.elapse(Duration::from_millis(100));
      assert!(asked().is_empty());
      app.setting("shareWithDiscord").switch(true);
      app.elapse(Duration::from_millis(100));
      assert_eq!(asked(), [r#"spell-learn ["quaffle"]"#]);
   }
);

scenario!(
   other_boxes_get_their_own_strip_and_keys,
   offers = Surface::Composer,
   |app| {
      let draft = |text: &str, field: serde_json::Value| {
         serde_json::json!({
            "text": text, "selection": [text.len(), text.len()], "field": field,
         })
      };
      let about = |focused: bool| serde_json::json!({ "id": "77", "focused": focused });
      let tell = |app: &App, draft: serde_json::Value| {
         app.hold_draft(draft.clone());
         app.composer_event("draft-changed", &draft);
      };
      app.wait_until("the word list", |app| {
         tell(app, draft("recieve", serde_json::Value::Null));
         app.composer_calls()
            .iter()
            .any(|(op, args)| op == "set-strip" && args["chips"].is_array())
      });
      tell(app, draft("i recieve", about(true)));
      let calls = app.composer_calls();
      let strips = calls
         .iter()
         .filter(|(op, _)| op == "set-strip")
         .map(|(_, args)| args)
         .collect::<Vec<_>>();
      assert!(strips[0]["chips"].is_null() && strips[0]["field"].is_null(), "{strips:?}");
      let own = strips.last().expect("a strip");
      assert!(own["chips"].is_array() && own["field"] == "77", "{strips:?}");

      let key = |name: &str, text: &str| {
         serde_json::json!({
            "key": name, "text": text, "ctrl": false, "alt": false, "shift": false,
            "meta": false, "field": about(true),
         })
      };
      let answer = app.composer_filter("key", &key("space", " ")).expect("an answer");
      assert_eq!(answer["handled"], true);
      let calls = app.composer_calls();
      let edit = calls.iter().find(|(op, _)| op == "replace-range").expect("a fix");
      assert_eq!(
         edit.1,
         serde_json::json!({ "start": 2, "end": 9, "text": "receive ", "field": "77" })
      );
      assert!(!calls.iter().any(|(op, _)| op == "set-mark"));

      // The first Escape hides the strip and leaves the window open, the next
      // one is Discord's, also while the strip only takes a fix back.
      let escape = key("escape", "");
      tell(app, draft("i receive ", about(true)));
      let answer = app.composer_filter("key", &escape).expect("an answer");
      assert_eq!(answer["handled"], true);
      assert!(app.composer_filter("key", &escape).is_none());
      tell(app, draft("i recieve then teh", about(true)));
      let answer = app.composer_filter("key", &escape).expect("an answer");
      assert_eq!(answer["handled"], true);
      assert!(app.composer_filter("key", &escape).is_none());

      tell(app, draft("i recieve", about(true)));
      let _ = app.composer_calls();
      tell(app, draft("i recieve", about(false)));
      let calls = app.composer_calls();
      let (_, strip) = calls.iter().rfind(|(op, _)| op == "set-strip").expect("it hides");
      assert!(strip["chips"].is_null(), "{strip}");
   }
);

scenario!(
   a_word_discord_refuses_holds_up_no_other,
   offers = Surface::Composer,
   |app| {
      app.offers(Surface::SettingsPages);
      app.restart();
      let panel = app
         .settings_card(Some("dictionaryPanel"))
         .expect("the dictionary");
      assert!(panel.press_enter(0, &format!("{} blorple", "a".repeat(201))));
      app.elapse(Duration::from_millis(100));
      let asked = app
         .composer_calls()
         .into_iter()
         .filter(|(op, _)| op == "spell-learn")
         .map(|(_, args)| args["words"].to_string())
         .collect::<Vec<_>>();
      assert_eq!(asked, [r#"["blorple"]"#]);
   }
);
