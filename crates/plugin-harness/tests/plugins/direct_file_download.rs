use phoenix_runtime::Surface;
use plugin_harness::{
   Host,
   scenario,
};

const FILE: &str = "https://cdn.discordapp.com/attachments/1/2/notes.txt?ex=1&is=2&hm=3";

scenario!(takes_discords_own_download_button, offers = Surface::Menus, |app| {
   app.web_bytes(FILE, 200, b"notes");

   // Elsewhere the client doesn't say what its button is about.
   assert_eq!(app.press_download(FILE), matches!(app.host(), Host::Windows));
});

scenario!(leaves_the_button_alone_for_other_sites, offers = Surface::Menus, |app| {
   assert!(!app.press_download("https://example.com/notes.txt"));
});

scenario!(
   adds_nothing_to_the_media_viewers_menu,
   offers = Surface::Menus,
   |app| {
      let url = "https://cdn.discordapp.com/attachments/1/2/cat.png";
      assert_eq!(
         app.menu_rows("image", &serde_json::json!({ "src": url }))
            .len(),
         1
      );
      assert!(
         app.menu_rows("image", &serde_json::json!({ "src": url, "viewer": true }))
            .is_empty()
      );
   }
);
