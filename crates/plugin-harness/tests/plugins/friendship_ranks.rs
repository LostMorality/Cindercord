use std::time::{
   Duration,
   SystemTime,
   UNIX_EPOCH,
};

use phoenix_runtime::{
   Decoration,
   discord,
   gateway,
   wasm,
};
use plugin_harness::{
   Api,
   App,
   Event,
   Method,
   Read,
   User,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// `days` days and an hour ago, as Discord writes a time.
fn days_ago(days: u64) -> String {
   let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .expect("the clock is past 1970")
      .as_secs();
   let at = now - days * 86_400 - 3600;
   // Counts up from 1970, so it checks the plugin's own date math.
   let (mut left, mut year, mut month) = (at / 86_400, 1970, 1);
   let leap = |year: u64| year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
   while left >= 365 + u64::from(leap(year)) {
      left -= 365 + u64::from(leap(year));
      year += 1;
   }
   for length in [
      31,
      28 + u64::from(leap(year)),
      31,
      30,
      31,
      30,
      31,
      31,
      30,
      31,
      30,
   ] {
      if left < length {
         break;
      }
      left -= length;
      month += 1;
   }
   let clock = at % 86_400;
   format!(
      "{year}-{month:02}-{:02}T{:02}:{:02}:{:02}.123000+00:00",
      left + 1,
      clock / 3600,
      clock % 3600 / 60,
      clock % 60
   )
}

const ADD: &str = "RELATIONSHIP_ADD";
const UPDATE: &str = "RELATIONSHIP_UPDATE";
const REMOVE: &str = "RELATIONSHIP_REMOVE";

/// Tells the plugin of relationship event `event`, which the harness has no
/// name for.
fn relate(app: &App, event: &str, entry: &Value) {
   let id = gateway::event(event).expect("the Discord build has the event");
   gateway::observe(id, &entry.to_string());
   app.elapse(Duration::ZERO);
}

fn friends_for(app: &App, user: User, days: u64) {
   relate(
      app,
      ADD,
      &json!({ "id": user.id().to_string(), "type": 1, "since": days_ago(days) }),
   );
}

fn profile(app: &App, user: User) -> Vec<Value> {
   let nitro = json!({ "badges": [{ "id": "premium", "description": "Nitro", "icon": "abc" }] });
   let got: Value = app.reads(Read::Profile { user: user.id() }, &nitro);
   got["badges"].as_array().expect("a list of badges").clone()
}

fn names(badges: &[Value], key: &str) -> Vec<String> {
   badges
      .iter()
      .map(|badge| badge[key].as_str().unwrap_or_default().to_owned())
      .collect()
}

fn on_profile(app: &App, user: User) -> Vec<String> {
   names(&profile(app, user), "description")
}

fn in_chat(app: &App, user: User) -> usize {
   app.decorations(Decoration::AuthorName, user.id()).len()
}

/// Has Discord list `friend` as the front account's only one.
fn lists(app: &App, friend: User, days: u64) {
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   "/users/@me/relationships".to_owned(),
      },
      200,
      &json!([{ "id": friend.id().to_string(), "type": 1, "since": days_ago(days) }]),
   );
}

scenario!(ranks_a_friendship_by_its_age, |app| {
   for (days, rank) in [
      (1, "Sprout"),
      (29, "Sprout"),
      (31, "Blooming"),
      (89, "Blooming"),
      (91, "Burning"),
      (182, "Burning"),
      (183, "Fighter"),
      (364, "Fighter"),
      (366, "Star"),
      (729, "Star"),
      (731, "Royal"),
      (1826, "Royal"),
      (1827, "Besties"),
      (4000, "Besties"),
   ] {
      let user = app.user();
      friends_for(app, user, days);
      assert_eq!(on_profile(app, user), [rank, "Nitro"], "after {days} days");
   }
});

scenario!(has_no_rank_on_the_day_one_is_reached, |app| {
   for days in [0, 30, 90, 365, 730] {
      let user = app.user();
      friends_for(app, user, days);
      assert_eq!(on_profile(app, user), ["Nitro"], "after {days} days");
   }
});

scenario!(leaves_everyone_but_friends_alone, |app| {
   let since = days_ago(10);
   for kind in [2, 3, 4] {
      let user = app.user();
      relate(
         app,
         ADD,
         &json!({ "id": user.id().to_string(), "type": kind, "since": since }),
      );
      assert_eq!(on_profile(app, user), ["Nitro"]);
   }
   assert_eq!(on_profile(app, app.user()), ["Nitro"]);

   let undated = app.user();
   relate(
      app,
      ADD,
      &json!({ "id": undated.id().to_string(), "type": 1 }),
   );
   assert_eq!(on_profile(app, undated), ["Nitro"]);
});

scenario!(follows_the_friend_list, |app| {
   let user = app.user();
   let id = user.id().to_string();
   friends_for(app, user, 40);
   relate(
      app,
      UPDATE,
      &json!({ "id": id, "type": 1, "nickname": "pal" }),
   );
   assert_eq!(on_profile(app, user), ["Blooming", "Nitro"]);

   relate(app, REMOVE, &json!({ "id": id, "type": 1 }));
   assert_eq!(on_profile(app, user), ["Nitro"]);

   friends_for(app, user, 40);
   relate(app, ADD, &json!({ "id": id, "type": 2 }));
   assert_eq!(on_profile(app, user), ["Nitro"]);
});

scenario!(reads_the_friend_list_when_it_starts, |app| {
   let user = app.user();
   lists(app, user, 400);
   app.restart();
   assert_eq!(on_profile(app, user), ["Star", "Nitro"]);
});

scenario!(takes_only_the_front_accounts_ready, |app| {
   let (mine, theirs) = (app.user(), app.user());
   let ready = |account: u64, friend: User| {
      app.gateway_json(
         Event::Ready,
         &json!({
            "user": { "id": account.to_string() },
            "relationships": [
               { "id": friend.id().to_string(), "type": 1, "since": days_ago(5) }
            ],
         })
         .to_string(),
      );
   };
   ready(app.me(), mine);
   ready(app.user().id(), theirs);
   assert_eq!(on_profile(app, mine), ["Sprout", "Nitro"]);
   assert_eq!(on_profile(app, theirs), ["Nitro"]);
});

scenario!(goes_after_other_mods_badges, |app| {
   let user = app.user();
   friends_for(app, user, 5);
   let got: Value = app.reads(
      Read::Profile { user: user.id() },
      &json!({ "badges": [
         { "description": "Donor", "icon": "phx_u_00" },
         { "description": "Nitro", "icon": "abc" },
      ] }),
   );
   let badges = got["badges"].as_array().expect("a list of badges");
   assert_eq!(names(badges, "description"), ["Donor", "Sprout", "Nitro"]);
});

scenario!(adds_the_ranks_picture_and_text, |app| {
   let art = "https://equicord.org/assets/plugins/friendshipRanks/besties.png";
   let hex = art
      .bytes()
      .map(|byte| format!("{byte:02x}"))
      .collect::<String>();
   let user = app.user();
   friends_for(app, user, 2000);
   let badge = &profile(app, user)[0];
   assert_eq!(badge["icon"], format!("phx_u_{hex}"));
   assert_eq!(badge["simple_icon_url"], art);

   let got: Value = app.reads(Read::Badges { user: user.id() }, &json!({ "badges": [] }));
   let listed = &got["badges"][0];
   assert_eq!(listed["name"], "Besties");
   assert_eq!(
      listed["description"],
      "How do you even manage this??? (5 Years)"
   );
   assert_eq!(
      listed["badge_id"].to_string(),
      badge["id"].as_str().expect("a text id")
   );
   assert_eq!(
      listed["simple_icon_url"],
      format!("https://cdn.discordapp.com/badge-icons/phx_u_{hex}.png")
   );
});

scenario!(marks_friends_in_chat_once_switched_on, |app| {
   let friend = app.user();
   friends_for(app, friend, 0);
   assert_eq!(
      app.setting("showFriendsInChat").title(),
      "Show Friends In Chat"
   );
   assert_eq!(in_chat(app, friend), 0);

   app.setting("showFriendsInChat").switch(true);
   let drawn = app.decorations(Decoration::AuthorName, friend.id());
   assert_eq!(drawn.len(), 1);
   assert_eq!(drawn[0].text(), "Friend");
   assert_eq!(drawn[0].pieces[0].icons.len(), 1);
   assert_eq!(drawn[0].pieces[0].detail.tooltip.as_deref(), Some("Friend"));
   assert_eq!(in_chat(app, app.user()), 0);

   relate(
      app,
      REMOVE,
      &json!({ "id": friend.id().to_string(), "type": 1 }),
   );
   assert_eq!(in_chat(app, friend), 0);

   friends_for(app, friend, 0);
   assert_eq!(in_chat(app, friend), 1);
   app.setting("showFriendsInChat").switch(false);
   assert_eq!(in_chat(app, friend), 0);
});

scenario!(ignores_the_friends_a_background_account_makes, |app| {
   let (mine, theirs) = (app.user(), app.user());
   lists(app, mine, 5);
   app.gateway_json(
      Event::Ready,
      &json!({ "user": { "id": app.user().id().to_string() }, "relationships": [] }).to_string(),
   );
   friends_for(app, theirs, 5);
   assert_eq!(on_profile(app, theirs), ["Nitro"]);
   relate(
      app,
      REMOVE,
      &json!({ "id": mine.id().to_string(), "type": 1 }),
   );
   assert_eq!(on_profile(app, mine), ["Sprout", "Nitro"]);
});

scenario!(takes_the_friends_of_the_account_switched_to, |app| {
   let (before, after) = (app.user(), app.user());
   friends_for(app, before, 40);
   assert_eq!(on_profile(app, before), ["Blooming", "Nitro"]);

   let other = app.user().id();
   app.accounts(other, false);
   lists(app, after, 100);
   wasm::host().expect("the host runs").account_switched(other);
   app.elapse(Duration::ZERO);
   assert_eq!(on_profile(app, before), ["Nitro"]);
   assert_eq!(on_profile(app, after), ["Burning", "Nitro"]);
});

scenario!(answers_for_a_friend_without_badges_of_their_own, |app| {
   let badges = |user: User, status: i32| {
      let url = format!("https://discord.com/api/v9/users/{}/badges", user.id());
      let watched = discord::watch_response("GET", &url).expect("the plugin watches badges");
      let (status, body) = discord::run_response_hooks(watched, status, b"{}".to_vec());
      (
         status,
         serde_json::from_slice::<Value>(&body).expect("an answer in JSON"),
      )
   };
   let friend = app.user();
   friends_for(app, friend, 40);

   let (status, body) = badges(friend, 404);
   assert_eq!(status, 200);
   assert_eq!(body["badges"][0]["name"], "Blooming");
   assert_eq!(badges(friend, 500), (500, json!({})));
   assert_eq!(badges(app.user(), 404), (404, json!({})));
});

scenario!(opens_the_rank_a_pressed_badge_stands_for, |app| {
   let user = app.user();
   friends_for(app, user, 2000);
   let id = profile(app, user)[0]["id"].as_str().expect("a text id").to_owned();
   assert!(app.press_badge(&id, user), "Discord's own window stays closed");
   {
      let page = app.page();
      let texts = page.texts();
      let (title, words) = texts.split_first().expect("a title");
      assert_eq!(*title, "Besties");
      assert_eq!(words.join(" "), "How do you even manage this??? (5 Years)");
      assert_eq!(page.images(), [
         "https://equicord.org/assets/plugins/friendshipRanks/besties.png"
      ]);
   }
   assert!(!app.press_badge("premium", user), "Discord's badges stay Discord's");
   assert_eq!(app.page().texts()[0], "Besties");
});
