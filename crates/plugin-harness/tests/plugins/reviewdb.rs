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
