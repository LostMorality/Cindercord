use std::{
   fs,
   time::Duration,
};

use phoenix_runtime::Surface;
use plugin_harness::{
   App,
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
