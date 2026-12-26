use std::time::Duration;

use phoenix_runtime::{
   Decoration,
   discord,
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

fn load(app: &App, user: u64, profile: &Value) {
   let left: Value = app.reads(Read::Profile { user }, profile);
   assert_eq!(&left, profile, "the profile reaches Discord as it came");
}

fn drawn(app: &App, user: u64) -> Vec<String> {
   app.decorations(Decoration::AuthorName, user)
      .into_iter()
      .flat_map(|rendered| rendered.pieces)
      .map(|piece| piece.text)
      .collect()
}

scenario!(shows_the_pronouns_of_a_loaded_profile, |app| {
   let user = app.user().id();
   assert!(drawn(app, user).is_empty());
   load(
      app,
      user,
      &json!({ "user_profile": { "pronouns": " She/\nHer " } }),
   );
   assert_eq!(drawn(app, user), ["\u{2022} she/her"]);
   let places = app.decorations(Decoration::AuthorName, user);
   assert!(places[0].detail.after_time);
   assert_eq!(
      places[0].pieces[0].detail.tooltip.as_deref(),
      Some("Pronouns")
   );
   app.setting("pronounsFormat").pick("CAPITALIZED");
   assert_eq!(drawn(app, user), ["\u{2022} She/Her"]);
   assert!(app.requests().is_empty(), "it asks for no profile itself");
});

scenario!(forgets_pronouns_taken_off_a_profile, |app| {
   let user = app.user().id();
   load(
      app,
      user,
      &json!({ "user_profile": { "pronouns": "they/them" } }),
   );
   load(app, user, &json!({ "user_profile": { "pronouns": "" } }));
   assert!(drawn(app, user).is_empty());
});

scenario!(leaves_bots_alone, |app| {
   let bot = app.user().id();
   load(
      app,
      bot,
      &json!({ "user": { "bot": true }, "user_profile": { "pronouns": "it/its" } }),
   );
   assert!(drawn(app, bot).is_empty());
});

scenario!(your_own_follow_the_setting, |app| {
   load(
      app,
      app.me(),
      &json!({ "user_profile": { "pronouns": "he/him" } }),
   );
   assert_eq!(drawn(app, app.me()), ["\u{2022} he/him"]);
   app.setting("showSelf").switch(false);
   assert!(drawn(app, app.me()).is_empty());
});

scenario!(the_open_servers_profile_goes_first, |app| {
   let user = app.user().id();
   let server = app.server();
   load(
      app,
      user,
      &json!({
         "user_profile": { "pronouns": "she/her" },
         "guild_member_profile": { "guild_id": server.id().to_string(), "pronouns": "any" },
      }),
   );
   assert_eq!(drawn(app, user), ["\u{2022} she/her"]);
   let _open = server.channel().open();
   app.elapse(Duration::from_secs(1));
   assert_eq!(drawn(app, user), ["\u{2022} any"]);
});

scenario!(a_failed_profile_changes_nothing, |app| {
   let user = app.user().id();
   load(
      app,
      user,
      &json!({ "user_profile": { "pronouns": "they/them" } }),
   );
   let url = format!("https://discord.com/api/v9/users/{user}/profile");
   let watched = discord::watch_response("GET", &url).expect("the plugin watches profiles");
   let body = json!({ "user_profile": { "pronouns": "wrong" } });
   let _ = discord::run_response_hooks(watched, 500, body.to_string().into_bytes());
   app.elapse(Duration::from_millis(100));
   assert_eq!(drawn(app, user), ["\u{2022} they/them"]);
});

scenario!(your_own_change_when_you_save_them, |app| {
   let url = "https://discord.com/api/v9/users/@me/profile";
   let watched = discord::watch_response("PATCH", url).expect("the plugin watches your profile");
   let body = json!({ "bio": "", "pronouns": "xe/xem" });
   let _ = discord::run_response_hooks(watched, 200, body.to_string().into_bytes());
   app.elapse(Duration::from_millis(100));
   assert_eq!(drawn(app, app.me()), ["\u{2022} xe/xem"]);
});
