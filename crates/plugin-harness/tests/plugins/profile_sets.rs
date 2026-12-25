use plugin_harness::{
   Api,
   App,
   Method,
   scenario,
};
use serde_json::json;

const SEVEN: &str = r#"{"ProfilePresets_v2_Main:1":[
   {"name":"one","timestamp":1,"globalName":"One"},
   {"name":"two","timestamp":2,"globalName":"Two"},
   {"name":"three","timestamp":3,"globalName":"Three"},
   {"name":"four","timestamp":4,"globalName":"Four"},
   {"name":"five","timestamp":5,"globalName":"Five"},
   {"name":"six","timestamp":6,"globalName":"Six"},
   {"name":"seven","timestamp":7,"globalName":"Seven"}
]}"#;

/// Presses the `nth` button called `label`.
fn press(app: &App, label: &str, nth: usize) {
   let page = app.page();
   let at = page
      .buttons()
      .iter()
      .enumerate()
      .filter(|(_, text)| **text == label)
      .map(|(at, _)| at)
      .nth(nth);
   page.press(at.unwrap_or_else(|| panic!("no {label} among {:?}", page.buttons())));
}

/// The names of the presets shown, out of `names`.
fn shown<'a>(app: &App, names: &[&'a str]) -> Vec<&'a str> {
   let page = app.page();
   page
      .texts()
      .into_iter()
      .filter_map(|text| names.iter().find(|name| **name == text).copied())
      .collect()
}

const NAMES: [&str; 7] = ["one", "two", "three", "four", "five", "six", "seven"];

/// Answers what reading the main profile asks for.
fn answer_profile(app: &App) {
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   "/users/@me".to_owned(),
      },
      200,
      &json!({ "id": "1", "global_name": "Fox", "avatar": null, "banner": null }),
   );
   app.reply_with(
      Api::Profile { user: app.me() },
      200,
      &json!({ "user_profile": { "bio": "hi", "pronouns": "they/them" } }),
   );
}

scenario!(opens_with_the_buttons_of_the_original, |app| {
   app.setting("open").press();
   let page = app.page();

   assert_eq!(page.title(), "Profile Sets");
   assert_eq!(page.texts(), ["Saved Profiles"]);
   assert_eq!(page.buttons(), [
      "Main Profile",
      "Server Profiles",
      "Save Profile",
      "Random",
      "Import",
      "Export All",
   ]);
});

scenario!(
   shows_five_to_a_page,
   storage = Some(SEVEN),
   |app| {
      app.setting("open").press();
      assert_eq!(shown(app, &NAMES), ["one", "two", "three", "four", "five"]);

      press(app, "\u{2192}", 0);
      assert_eq!(shown(app, &NAMES), ["six", "seven"]);

      press(app, "\u{2190}", 0);
      assert_eq!(shown(app, &NAMES).len(), 5);
   }
);

// What the import from Equicord's database puts there: everything the
// original keeps, under its own names.
scenario!(
   reads_the_presets_the_original_saved,
   storage = Some(
      r#"{"ProfilePresets_v2_Main:1":[{"name":"one","timestamp":1735000000000,"globalName":null,
         "avatarDataUrl":"data:image/png;base64,AAAA","avatarRaw":null,"bannerDataUrl":null,
         "bio":"hi","themeColors":[1,2],"avatarDecoration":{"asset":"a","skuId":"5"}},
         {"name":"two","timestamp":2,"displayNameStyles":null}],
         "ProfilePresets_v2_Server:1":[{"name":"three","timestamp":3}]}"#
   ),
   |app| {
      app.setting("open").press();
      assert_eq!(shown(app, &NAMES), ["one", "two"]);
      press(app, "Server Profiles", 0);
      assert_eq!(shown(app, &NAMES), ["three"]);
   }
);

scenario!(
   offers_the_search_once_something_is_saved,
   storage = Some(SEVEN),
   |app| {
      app.setting("open").press();
      let page = app.page();
      let buttons = page.buttons();
      assert_eq!(buttons[..6], [
         "Main Profile",
         "Server Profiles",
         "Save Profile",
         "Search",
         "Random",
         "Import",
      ]);
      assert_eq!(buttons[6], "Export All");

      // The section without presets has none.
      press(app, "Server Profiles", 0);
      assert!(!app.page().buttons().contains(&"Search"));
   }
);

scenario!(
   searches_by_name,
   storage = Some(SEVEN),
   |app| {
      app.setting("open").press();
      press(app, "Search", 0);
      app.page().type_text(0, "SEV");
      assert_eq!(shown(app, &NAMES), ["seven"]);

      press(app, "Cancel Search", 0);
      assert_eq!(shown(app, &NAMES).len(), 5);
   }
);

scenario!(
   moves_renames_and_deletes_for_good,
   storage = Some(SEVEN),
   |app| {
      app.setting("open").press();
      press(app, "Move Down", 0);
      press(app, "Delete", 2);
      press(app, "Rename", 0);
      app.page().type_text(1, "first");
      app.restart();
      app.setting("open").press();

      assert_eq!(shown(app, &["first", "one", "two", "three", "four", "five", "six"]), [
         "two", "one", "four", "five", "six"
      ]);
      press(app, "Rename", 0);
      app.page().type_text(1, "first");
      press(app, "\u{2192}", 0);
      press(app, "Move to Page 1", 0);
      assert_eq!(shown(app, &["seven", "first", "one", "four", "five"]), [
         "seven", "first", "one", "four", "five"
      ]);
   }
);

scenario!(saves_the_profile_under_the_name_typed, |app| {
   answer_profile(app);
   app.setting("open").press();
   app.page().type_text(0, "  my fox ");
   press(app, "Save Profile", 0);
   assert_eq!(shown(app, &["my fox"]), ["my fox"]);

   app.restart();
   app.setting("open").press();
   assert_eq!(shown(app, &["my fox"]), ["my fox"]);
   assert!(app.toasts().is_empty());
});

scenario!(saves_nothing_when_the_profile_cannot_be_read, |app| {
   app.setting("open").press();
   app.page().type_text(0, "my fox");
   press(app, "Save Profile", 0);

   assert!(shown(app, &["my fox"]).is_empty());
   assert_eq!(app.toasts(), ["Could not read your profile. Nothing was saved."]);
});

scenario!(
   writes_a_loaded_preset_only_once_told_to,
   storage = Some(SEVEN),
   |app| {
      answer_profile(app);
      let write = Api::Other {
         method: Method::Patch,
         path:   "/users/@me".to_owned(),
      };
      app.reply(write.clone(), 200);
      app.setting("open").press();
      app.page().press_box(1);
      assert!(!app.requests().contains(&write));
      assert!(app.page().texts().contains(&"Careful, you have unsaved changes!"));

      // Only what Discord refused is left to save again.
      press(app, "Save Changes", 0);
      assert!(app.requests().contains(&write));
      assert!(app.page().texts().contains(&"Careful, you have unsaved changes!"));

      let write_profile = Api::Other {
         method: Method::Patch,
         path:   "/users/@me/profile".to_owned(),
      };
      app.reply(write_profile.clone(), 200);
      press(app, "Save Changes", 0);
      let sent = app.requests();
      assert_eq!(sent.iter().filter(|request| **request == write).count(), 1);
      assert_eq!(sent.iter().filter(|request| **request == write_profile).count(), 2);
      assert!(!app.page().texts().contains(&"Careful, you have unsaved changes!"));
   }
);
