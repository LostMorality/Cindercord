use std::time::Duration;

use plugin_harness::{
   Api,
   App,
   Method,
   scenario,
};
use serde_json::json;

const API: &str = "https://manti.vendicated.dev/api/reviewdb";
const BLOCKED: u64 = 500;

fn review(id: u64, from: u64, comment: &str) -> serde_json::Value {
   json!({
      "id": id, "comment": comment, "type": 0, "timestamp": 1_790_000_000, "score": 0,
      "sender": { "id": id, "discordID": from.to_string(), "username": format!("user{from}"), "badges": [] },
   })
}

/// Gives `user` a review by someone blocked and one by someone else.
fn answer(app: &App, user: u64) {
   app.web(
      &format!("{API}/users/{user}/reviews?flags=0&offset=0"),
      200,
      &json!({
         "success": true, "reviewCount": 2, "hasNextPage": false,
         "reviews": [review(1, BLOCKED, "from a blocked one"), review(2, 600, "from another")],
      }),
   );
   app.web(
      &format!("{API}/users/{user}/rating"),
      200,
      &json!({ "rating": 0 }),
   );
}

fn block(app: &App) {
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   "/users/@me/relationships".to_owned(),
      },
      200,
      &json!([{ "id": BLOCKED.to_string(), "type": 2 }, { "id": "600", "type": 1 }]),
   );
}

/// Whether the open reviews hold the blocked one's, and the other's.
fn shown(app: &App) -> (bool, bool) {
   let page = app.page();
   let has = |text: &str| page.texts().iter().any(|one| *one == text);
   (has("user500"), has("user600"))
}

scenario!(my_own_reviews_show_blocked_people_too, |app| {
   answer(app, app.me());
   block(app);
   app.setting("mine").press();
   assert_eq!(shown(app), (true, true));
});

scenario!(blocked_people_are_left_out_on_others, |app| {
   let other = app.user();
   answer(app, other.id());
   block(app);
   app.user_action().press(other);
   assert_eq!(shown(app), (false, true));
   app.setting("hideBlockedUsers").switch(false);
   app.user_action().press(other);
   assert_eq!(shown(app), (true, true));
});

/// Whose login the votes on `user`'s reviews were asked for with.
fn voted_with(app: &App, user: u64) -> Vec<String> {
   let url = format!("{API}/users/{user}/reviews/votes");
   app.raw_requests()
      .into_iter()
      .filter(|request| request.url == url)
      .flat_map(|request| request.headers)
      .filter(|(name, _)| name == "Authorization")
      .map(|(_, token)| token)
      .collect()
}

/// Has ReviewDB say that every login is `owner`'s.
fn belongs_to(app: &App, owner: u64) {
   app.web(
      &format!("{API}/users"),
      200,
      &json!({ "discordID": owner.to_string(), "username": "someone", "lastReviewID": 0 }),
   );
}

const OLD_LOGIN: Option<&str> = Some(r#"{ "token": "old" }"#);

scenario!(
   an_old_login_goes_to_the_account_it_belongs_to,
   storage = OLD_LOGIN,
   |app| {
      const OWNER: u64 = 42;
      let (first, second) = (app.user(), app.user());
      belongs_to(app, OWNER);
      answer(app, first.id());
      answer(app, second.id());
      block(app);

      app.user_action().press(first);
      assert!(voted_with(app, first.id()).is_empty());

      app.accounts(OWNER, false);
      app.user_action().press(second);
      assert_eq!(voted_with(app, second.id()), ["old"]);
   }
);

scenario!(
   an_old_login_of_nobody_known_is_not_used,
   storage = OLD_LOGIN,
   |app| {
      let (first, second) = (app.user(), app.user());
      app.web(&format!("{API}/users"), 500, &json!({}));
      answer(app, first.id());
      block(app);
      app.user_action().press(first);
      assert!(voted_with(app, first.id()).is_empty());

      // It is still there once ReviewDB answers.
      belongs_to(app, app.me());
      answer(app, second.id());
      app.user_action().press(second);
      assert_eq!(voted_with(app, second.id()), ["old"]);
   }
);

/// Opens the reviews of someone while logged in and votes on the first shown.
fn vote(app: &App) {
   let page = app.page();
   let up = page
      .buttons()
      .iter()
      .position(|label| *label == "\u{25b2}" || *label == "Upvote")
      .unwrap_or_else(|| panic!("no vote among {:?}", page.buttons()));
   page.press(up);
}

/// The reviews of someone, opened by an account that is logged in.
fn opened(app: &App) {
   let other = app.user();
   belongs_to(app, app.me());
   answer(app, other.id());
   app.web(
      &format!("{API}/users/{}/reviews/votes", other.id()),
      200,
      &json!({ "votes": [] }),
   );
   block(app);
   app.user_action().press(other);
}

fn scored(app: &App) -> bool {
   app.page().texts().contains(&"1")
}

scenario!(a_vote_counts, storage = OLD_LOGIN, |app| {
   opened(app);
   app.web(
      &format!("{API}/reviews/2/vote"),
      200,
      &json!({ "success": true }),
   );
   vote(app);
   assert!(scored(app));
});

scenario!(
   a_vote_of_the_last_account_changes_nothing,
   storage = OLD_LOGIN,
   |app| {
      opened(app);
      app.web(
         &format!("{API}/reviews/2/vote"),
         200,
         &json!({ "success": true }),
      );
      app.switch_on_fetch(42);
      vote(app);
      assert!(!scored(app));
   }
);

scenario!(
   an_answer_that_is_no_json_is_no_success,
   storage = OLD_LOGIN,
   |app| {
      opened(app);
      app.web_bytes(&format!("{API}/reviews/2/vote"), 200, b"<html>");
      vote(app);
      assert!(!scored(app));
      assert_eq!(app.toasts(), ["ReviewDB: unexpected answer"]);

      app.web_bytes(&format!("{API}/reviews/2/vote"), 200, b"");
      vote(app);
      assert!(scored(app));
   }
);

scenario!(a_profile_shows_who_left_reviews, |app| {
   let friend = app.user();
   let answers = |count: u32, opted_out: bool| {
      app.web(
         &format!("{API}/users/{}/reviews?flags=0&offset=0", friend.id()),
         200,
         &json!({
            "success": true, "reviewCount": count, "hasNextPage": false, "hasOptedOut": opted_out,
            "reviews": (1..=u64::from(count)).map(|id| review(id, 600 + id, "hi")).collect::<Vec<_>>(),
         }),
      );
   };
   answers(9, false);
   let _ = app.profile_buttons(friend);
   app.elapse(Duration::from_millis(100));
   let card = &app.profile_buttons(friend)[0];
   assert_eq!(card["label"], "User Reviews");
   assert_eq!(card["place"], "card");
   assert_eq!(card["images"].as_array().map(Vec::len), Some(4));
   assert_eq!(card["more"], "+6");
   assert!(card.get("note").is_none() && card.get("disabled").is_none());
});

scenario!(a_profile_without_reviews_says_so, |app| {
   let friend = app.user();
   app.web(
      &format!("{API}/users/{}/reviews?flags=0&offset=0", friend.id()),
      200,
      &json!({ "success": true, "reviewCount": 0, "hasNextPage": false, "hasOptedOut": true, "reviews": [] }),
   );
   assert_eq!(app.profile_buttons(friend)[0]["note"], "No reviews yet");
   app.elapse(Duration::from_millis(100));
   let card = &app.profile_buttons(friend)[0];
   assert_eq!(card["note"], "User opted out");
   assert_eq!(card["disabled"], true);
});
