use plugin_harness::{
   Read,
   scenario,
};
use serde_json::{
   Value,
   json,
};

#[expect(dead_code, reason = "the plugin uses the rest")]
#[path = "../../../../plugins/show-connections/src/layout.rs"]
mod layout;
#[expect(dead_code, reason = "the plugin uses the rest")]
#[path = "../../../../plugins/show-connections/src/platforms.rs"]
mod platforms;

use layout::{
   FULL,
   SMALL,
   surfaces,
};
use platforms::{
   Look,
   logo,
   look,
   page,
};

#[test]
fn accounts_open_their_pages() {
   for (kind, id, name, url) in [
      (
         "steam",
         "7656",
         "den",
         "https://steamcommunity.com/profiles/7656",
      ),
      (
         "xbox",
         "1",
         "a b",
         "https://www.xbox.com/en-US/play/user/a%20b",
      ),
      (
         "domain",
         "fox.example",
         "fox.example",
         "https://fox.example",
      ),
      ("tiktok", "1", "fox", "https://www.tiktok.com/@fox"),
      (
         "mastodon",
         "1",
         "@fox@social.example",
         "https://social.example/@fox",
      ),
   ] {
      assert_eq!(page(kind, id, name).as_deref(), Some(url));
   }
   assert_eq!(page("epicgames", "1", "fox"), None);
   assert_eq!(page("mastodon", "1", "fox"), None);
}

#[test]
fn each_service_has_a_logo_or_its_name() {
   assert_eq!(look("steam"), Some(Look::Mana("SteamNeutral")));
   assert_eq!(look("ebay"), Some(Look::Name("eBay")));
   assert!(matches!(look("github"), Some(Look::Svg(_))));
   assert_eq!(look("something-new"), None);
   assert_eq!(
      logo("steam"),
      Some(("img_account_sync_steam_white", "img_account_sync_steam_light"))
   );
   assert_eq!(logo("ebay").map(|(dark, light)| dark == light), Some(true));
   assert!(logo("soundcloud").is_none() && matches!(look("soundcloud"), Some(Look::Svg(_))));
}

#[test]
fn the_last_place_is_for_what_does_not_fit() {
   let fits = [SMALL, FULL];
   assert_eq!(surfaces(&fits, 4, 5), ["popout", "sidebar", "modal"]);
   assert_eq!(surfaces(&fits, 3, 7), ["popout", "sidebar", "modal"]);
   assert_eq!(surfaces(&fits, 4, 7), ["modal"]);
   assert_eq!(surfaces(&fits, 9, 11), Vec::<&str>::new());
   assert_eq!(surfaces(&[SMALL], 0, 1), ["popout", "sidebar"]);
}

scenario!(an_opened_profile_is_left_as_it_is, |app| {
   let user = app.user();
   let profile = json!({
      "user": {},
      "connected_accounts": [{ "type": "github", "id": "1", "name": "fox", "verified": false }],
   });
   let left: Value = app.reads(Read::Profile { user: user.id() }, &profile);
   assert_eq!(left, profile);
   // GitHub is asked once the profile draws its buttons.
   assert!(app.raw_requests().is_empty());
});

scenario!(accounts_show_in_a_row_under_the_name, |app| {
   app.setting("showGithubOrgs").switch(false);
   let user = app.user();
   let profile = json!({
      "user": {},
      "connected_accounts": [
         { "type": "steam", "id": "1", "name": "den", "verified": true },
         { "type": "github", "id": "2", "name": "fox", "verified": false },
      ],
   });
   let _: Value = app.reads(Read::Profile { user: user.id() }, &profile);
   let buttons = app.profile_buttons(user);
   assert_eq!(buttons.len(), 2);
   assert_eq!(buttons[0]["place"], "name");
   assert_eq!(buttons[0]["size"], 32);
   assert_eq!(buttons[0]["gap"], 6);
   assert_eq!(buttons[0]["tooltip"], "den \u{2713}");
   assert!(buttons[0].get("surfaces").is_none());
   app.setting("showOnModal").switch(false);
   app.setting("iconSpacing").pick("2");
   let buttons = app.profile_buttons(user);
   assert_eq!(buttons[1]["surfaces"], json!(["popout", "sidebar"]));
   assert_eq!(buttons[1]["gap"], 8);
});
