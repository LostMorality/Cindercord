use phoenix_runtime::{
   Look,
   Tweak,
};
use plugin_harness::{
   App,
   Read,
   scenario,
};
use serde_json::{
   Value,
   json,
};

fn hides(app: &App, element: &str) -> bool {
   app.looks()
      .iter()
      .any(|look| matches!(look, Look::ElementRules(css) if css.contains(element)))
}

fn profile(user: u64) -> Value {
   json!({
      "user": {
         "id": user.to_string(),
         "collectibles": { "nameplate": { "asset": "a" } },
         "primary_guild": { "tag": "ABC" },
      },
      "user_profile": {
         "bio": "hi",
         "profile_effect": { "id": "5" },
         "collectibles": [{ "type": 1 }, { "type": 3 }, { "type": 9 }],
      },
   })
}

scenario!(hides_what_is_on_by_default, |app| {
   assert_eq!(app.hidden(), ["composer.gift"]);
   for element in [
      "#boost-goal",
      "#us-Billing",
      r"#us-Server\ Boost",
      "#mute-chevron",
      "ClanTag > div",
      "ClanTag::text",
   ] {
      assert!(hides(app, element), "{element}");
   }
   for element in [
      "#decoration",
      "#family-center",
      "#account-orb-wallet",
      "#mute-tip",
   ] {
      assert!(!hides(app, element), "{element}");
   }
});

scenario!(switches_apply_at_once, |app| {
   app.setting("removeShopAboveDms").switch(true);
   app.setting("removeQuestsAboveDms").switch(true);
   app.setting("removeGiftButton").switch(false);
   assert_eq!(app.hidden(), ["dm.nitro", "dm.shop", "dm.quests"]);

   app.setting("removeAvatarDecoration").switch(true);
   app.setting("removeBillingSettings").switch(false);
   assert!(hides(app, "Avatar #decoration"));
   assert!(!hides(app, "#us-Billing"));
});

scenario!(the_switches_hold_their_tweaks, |app| {
   assert_eq!(app.tweaks(), [
      Tweak::AlwaysShowUsername,
      Tweak::HideServerTags,
      Tweak::PlainMemberNames
   ]);
   app.setting("alwaysShowUsername").switch(false);
   app.setting("removeDisplayNameStyles").switch(false);
   assert_eq!(app.tweaks(), [Tweak::HideServerTags]);
   app.setting("removeClanTag").switch(false);
   assert_eq!(app.tweaks(), []);
   app.setting("removeClanTag").switch(true);
   assert_eq!(app.tweaks(), [Tweak::HideServerTags]);
});

scenario!(strips_profiles_of_everyone, |app| {
   for user in [app.user().id(), app.me()] {
      let shown: Value = app.reads(Read::Profile { user }, &profile(user));
      assert_eq!(
         shown,
         json!({
            "user": {
               "id": user.to_string(),
               "collectibles": {},
               "primary_guild": { "tag": "ABC" },
            },
            "user_profile": { "bio": "hi", "collectibles": [{ "type": 9 }] },
         })
      );
   }
});

scenario!(leaves_profiles_alone_when_off, |app| {
   for key in [
      "removeNameplate",
      "removeProfileEffect",
      "removeProfileFrame",
      "removeClanTag",
   ] {
      app.setting(key).switch(false);
   }
   assert!(!hides(app, "ClanTag"));
   let user = app.user().id();
   let shown: Value = app.reads(Read::Profile { user }, &profile(user));
   assert_eq!(shown, profile(user));
});

scenario!(strips_authors_of_messages, |app| {
   let author = |plate: bool| {
      let mut author = json!({
         "id": "5",
         "username": "a",
         "collectibles": {},
         "primary_guild": { "tag": "ABC" },
      });
      if plate {
         author["collectibles"]["nameplate"] = json!({ "asset": "a" });
      }
      author
   };
   let channel = app.dm().id();
   let shown: Value = app.reads(
      Read::Messages { channel },
      &json!([{ "id": "9", "content": "nameplate", "author": author(true) }]),
   );
   assert_eq!(
      shown,
      json!([{ "id": "9", "content": "nameplate", "author": author(false) }])
   );
});

scenario!(tags_go_with_their_data_where_nothing_hides_them, |app| {
   app.setting("removeClanTag").switch(false);
   app.lack(Tweak::HideServerTags);
   app.setting("removeClanTag").switch(true);
   let user = app.user().id();
   let shown: Value = app.reads(Read::Profile { user }, &profile(user));
   assert_eq!(
      shown["user"],
      json!({ "id": user.to_string(), "collectibles": {} })
   );
});
