use std::{
   path::PathBuf,
   time::Duration,
};

use phoenix_runtime::MountSlot;
use plugin_harness::{
   App,
   Surface,
   scenario,
};
use serde_json::json;

fn draft(channel: u64, text: &str) -> serde_json::Value {
   json!({ "channel": channel.to_string(), "text": text, "editing": false })
}

fn hold(app: &App, channel: u64, text: &str) {
   let draft = draft(channel, text);
   app.hold_draft(draft.clone());
   app.composer_event("draft-changed", &draft);
   app.elapse(Duration::from_millis(150));
}

fn open(app: &App) {
   let button = app.button(MountSlot::ComposerActions);
   assert_eq!(button.label(), "Draft Navigator");
   button.press();
}

/// The file the plugin's storage is in.
fn storage() -> PathBuf {
   let mark = format!("sunbird-harness-{}-", std::process::id());
   let home = std::fs::read_dir(std::env::temp_dir())
      .expect("the temp folder reads")
      .filter_map(Result::ok)
      .filter(|entry| entry.file_name().to_string_lossy().starts_with(&mark))
      .max_by_key(std::fs::DirEntry::file_name)
      .expect("the harness made its folder")
      .path();
   let folder = home.join("sunbird").join("storage");
   std::fs::create_dir_all(&folder).expect("the storage folder is made");
   folder.join("draft-navigator.json")
}

scenario!(
   lists_the_newest_draft_first_and_jumps,
   offers = Surface::Composer,
   |app| {
      let person = app.user();
      person.display_name("Somebody");
      let dm = app.dm_with(person).open();
      let channel = app.server().channel();
      hold(app, dm.id(), "older words");
      app.elapse(std::time::Duration::from_millis(5));
      hold(app, channel.id(), "newer words");
      open(app);

      let page = app.page();
      assert_eq!(page.title(), "Draft Navigator");
      let texts = page.texts();
      assert_eq!(texts[0], "2 drafts");
      let at = |text: &str| {
         texts
            .iter()
            .position(|shown| *shown == text)
            .unwrap_or_else(|| panic!("no {text:?} in {texts:?}"))
      };
      assert!(at("newer words") < at("older words"));
      assert!(at("Somebody") < at("Direct message"));
      assert!(page.focuses());

      let jumps = page.buttons();
      let second = jumps
         .iter()
         .enumerate()
         .filter(|(_, label)| **label == "Jump")
         .nth(1)
         .expect("two jump buttons")
         .0;
      page.press(second);
      assert_eq!(app.opened(), [format!(
         "discord://-/channels/@me/{}",
         dm.id()
      )]);
   }
);

scenario!(searches_the_drafts, offers = Surface::Composer, |app| {
   let first = app.dm_with(app.user());
   let second = app.dm_with(app.user());
   hold(app, first.id(), "Buy Apples");
   hold(app, second.id(), "call home");
   open(app);

   app.page().type_text(0, " apples ");
   let page = app.page();
   assert!(page.texts().contains(&"1 of 2 drafts"));
   assert!(page.texts().contains(&"Buy Apples"));
   assert!(!page.texts().contains(&"call home"));

   page.type_text(0, "pears");
   assert!(app.page().texts().contains(&"No matching drafts."));
});

scenario!(
   forgets_a_draft_that_was_sent,
   offers = Surface::Composer,
   |app| {
      let dm = app.dm_with(app.user());
      hold(app, dm.id(), "half a sent");
      hold(app, dm.id(), "  ");
      open(app);
      assert_eq!(app.page().texts(), ["0 drafts", "No unsent drafts."]);
   }
);

scenario!(
   keeps_a_draft_when_the_box_goes_to_another_channel,
   offers = Surface::Composer,
   |app| {
      let (first, second) = (app.dm_with(app.user()), app.dm_with(app.user()));
      hold(app, first.id(), "half a sentence");
      app.hold_draft(draft(second.id(), ""));
      app.composer_event("draft-changed", &draft(first.id(), ""));
      app.elapse(Duration::from_millis(150));
      open(app);
      let page = app.page();
      assert_eq!(page.texts()[0], "1 draft");
      assert!(page.texts().contains(&"half a sentence"));
   }
);

scenario!(
   holds_what_was_pasted_right_before_the_box_goes_away,
   offers = Surface::Composer,
   |app| {
      let (first, second) = (app.dm_with(app.user()), app.dm_with(app.user()));
      hold(app, first.id(), "old");
      app.hold_draft(draft(second.id(), ""));
      app.composer_event("draft-changed", &draft(first.id(), "a longer draft"));
      app.elapse(Duration::from_millis(150));
      open(app);
      assert!(app.page().texts().contains(&"a longer draft"));
   }
);

scenario!(
   keeps_the_drafts_of_unknown_channels,
   offers = Surface::Composer,
   |app| {
      hold(app, 987_654_321, "lost words");
      app.setting("open").press();
      let page = app.page();
      assert_eq!(page.texts(), [
         "1 draft",
         "Unknown channel (987654321)",
         "Channel unavailable",
         "lost words",
      ]);
      let jump = page
         .buttons()
         .iter()
         .position(|label| *label == "Jump")
         .expect("a jump button");
      page.press(jump);
      assert!(app.opened().is_empty());
   }
);

scenario!(
   remembers_drafts_over_a_restart,
   offers = Surface::Composer,
   |app| {
      let dm = app.dm_with(app.user());
      hold(app, dm.id(), "still here");
      app.restart();
      open(app);
      assert!(app.page().texts().contains(&"still here"));
   }
);

scenario!(
   saves_drafts_that_could_not_be_saved_before,
   offers = Surface::Composer,
   |app| {
      let file = storage();
      std::fs::write(&file, "broken").expect("the storage is written");
      let dm = app.dm_with(app.user());
      let other = app.dm_with(app.user());
      let sent = app.dm_with(app.user());
      hold(app, dm.id(), "typed meanwhile");
      hold(app, sent.id(), "sent meanwhile");
      hold(app, sent.id(), "");
      app.elapse(Duration::from_millis(2_500));

      let saved = json!({
         (format!("drafts:{}", app.me())): {
            (other.id().to_string()): { "text": "from before", "at": 1 },
            (sent.id().to_string()): { "text": "sent since", "at": 1 },
         },
      });
      std::fs::write(&file, saved.to_string()).expect("the storage is written");
      app.restart();
      open(app);
      let page = app.page();
      assert!(page.texts().contains(&"typed meanwhile"));
      assert!(page.texts().contains(&"from before"));
      assert!(!page.texts().contains(&"sent since"));
   }
);

scenario!(
   keeps_unsaved_drafts_over_an_account_switch,
   offers = Surface::Composer,
   |app| {
      let file = storage();
      std::fs::write(&file, "broken").expect("the storage is written");
      let dm = app.dm_with(app.user());
      hold(app, dm.id(), "of the first");
      app.accounts(77, false);
      hold(app, dm.id(), "of the second");
      app.elapse(Duration::from_millis(2_500));

      std::fs::write(&file, "{}").expect("the storage is written");
      app.restart();
      open(app);
      assert!(app.page().texts().contains(&"of the second"));
      assert!(!app.page().texts().contains(&"of the first"));
      app.accounts(app.me(), false);
      app.hold_draft(serde_json::Value::Null);
      open(app);
      assert!(app.page().texts().contains(&"of the first"));
      assert!(!app.page().texts().contains(&"of the second"));
   }
);

scenario!(
   opens_from_the_toolbox,
   offers = Surface::Composer,
   |app| {
      assert_eq!(app.toolbox()[0]["label"], "Open Draft Navigator");
      app.press_toolbox("open");
      assert_eq!(app.page().title(), "Draft Navigator");
   }
);

scenario!(
   discords_own_drafts_are_listed_too,
   offers = Surface::Composer,
   |app| {
      let server = app.server();
      let (seen, kept) = (server.channel(), server.channel());
      app.keeps_draft(kept.id(), 0, &"word ".repeat(200), 1_000);
      app.keeps_draft(kept.id(), 2, "of a new thread", 3_000);
      app.keeps_draft(seen.id(), 0, "an older text", 2_000);
      hold(app, seen.id(), "what the box holds");
      open(app);
      let start = format!("{}\u{2026}", "word ".repeat(100));
      let page = app.page();
      let texts = page.texts();
      assert_eq!(texts[0], "2 drafts");
      assert!(texts.contains(&start.as_str()), "{texts:?}");
      assert!(texts.contains(&"what the box holds"));
      assert_eq!(App::has_line_limit(&page, &start), Some(3));

      // Sent, which Discord's cache doesn't know of yet.
      hold(app, seen.id(), "");
      assert_eq!(app.page().texts()[0], "1 draft");
   }
);
