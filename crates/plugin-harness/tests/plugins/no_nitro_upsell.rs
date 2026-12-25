use std::time::Duration;

use phoenix_runtime::gateway;
use plugin_harness::{
   Api,
   App,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// `event` as Discord's handler gets it once the plugin saw it, `None` when
/// the plugin left it alone.
fn rewritten(event: &str, payload: &Value) -> Option<Value> {
   let event = gateway::event(event).expect("the build has the event");
   gateway::intercept(event, &payload.to_string())
      .map(|json| serde_json::from_str(&json).expect("the plugin leaves JSON"))
}

fn me() -> Api {
   Api::Other {
      method: Method::Get,
      path:   "/users/@me".to_owned(),
   }
}

fn asked(app: &App) -> usize {
   app.requests().iter().filter(|request| **request == me()).count()
}

scenario!(gives_the_account_nitro_when_discord_connects, |app| {
   let before = asked(app);
   let ready = |premium: Value| {
      json!({
         "user": { "id": app.me().to_string(), "username": "me", "premium_type": premium },
         "session_id": "s",
         "users": [{ "id": "7", "premium_type": 0 }],
      })
   };

   for premium in [json!(0), json!(1), json!(3), Value::Null] {
      assert_eq!(rewritten("READY", &ready(premium)), Some(ready(json!(2))));
   }

   assert_eq!(asked(app), before, "a rewritten READY needs no request");
});

scenario!(gives_nitro_to_a_ready_without_a_premium_type, |app| {
   let id = app.me().to_string();
   let got = rewritten("READY", &json!({ "user": { "id": id } }));

   assert_eq!(
      got,
      Some(json!({ "user": { "id": id, "premium_type": 2 } }))
   );
});

scenario!(keeps_nitro_when_the_account_changes, |app| {
   let user = |premium: u8, name: &str| {
      json!({ "id": app.me().to_string(), "global_name": name, "premium_type": premium })
   };

   assert_eq!(
      rewritten("USER_UPDATE", &user(0, "New \"name\"")),
      Some(user(2, "New \"name\""))
   );
});

scenario!(leaves_an_account_with_nitro_alone, |app| {
   let user = json!({ "id": app.me().to_string(), "premium_type": 2 });

   assert_eq!(rewritten("USER_UPDATE", &user), None);
   assert_eq!(rewritten("READY", &json!({ "user": user })), None);
   assert_eq!(rewritten("READY", &json!({ "session_id": "s" })), None);
});

scenario!(takes_effect_at_once_when_turned_on, |app| {
   app.reply_with(
      me(),
      200,
      &json!({ "id": app.me().to_string(), "premium_type": 0, "content": "the account" }),
   );

   app.restart();

   let update = app.edited().expect("Discord gets the account again");
   assert_eq!(update.content(), "the account");
});

scenario!(an_older_account_never_replaces_a_newer_one, |app| {
   let user = |premium: u8| json!({ "id": app.me().to_string(), "premium_type": premium });
   app.reply_with(me(), 200, &user(0));
   let newer = user(2);
   app.before_reply(move || {
      rewritten("USER_UPDATE", &newer);
   });

   app.restart();

   assert!(app.edited().is_none());
   assert!(app.enqueued(|app| app.turn(false)).is_empty(), "there is nothing to give back");
});

scenario!(a_late_answer_raises_nobody_once_discord_closes, |app| {
   app.reply_with(
      me(),
      200,
      &json!({ "id": app.me().to_string(), "premium_type": 0 }),
   );
   app.before_reply(|| phoenix_runtime::closing(Duration::from_secs(5)));

   app.restart();

   assert!(app.edited().is_none());
});

scenario!(adds_no_update_for_an_account_with_nitro, |app| {
   app.reply_with(
      me(),
      200,
      &json!({ "id": app.me().to_string(), "premium_type": 2 }),
   );

   app.restart();

   assert!(app.edited().is_none());
});

scenario!(never_updates_the_wrong_account, |app| {
   app.reply_with(me(), 200, &json!({ "id": "7", "premium_type": 0 }));
   app.restart();
   assert!(app.edited().is_none());

   let before = asked(app);
   app.accounts(app.me(), true);
   app.restart();
   assert_eq!(asked(app), before);
});

scenario!(turning_it_off_gives_the_account_back, |app| {
   let user = |premium: u8| {
      json!({ "id": app.me().to_string(), "username": "me", "premium_type": premium })
   };
   rewritten("READY", &json!({ "user": user(1) }));
   assert_eq!(app.enqueued(|app| app.turn(false)), [user(1)]);

   app.turn(true);
   rewritten("READY", &json!({ "user": user(1) }));
   rewritten("USER_UPDATE", &user(0));
   assert_eq!(app.enqueued(|app| app.turn(false)), [user(0)], "the latest one");
});

scenario!(turning_it_off_leaves_real_nitro_alone, |app| {
   let user = |premium: u8| json!({ "id": app.me().to_string(), "premium_type": premium });
   rewritten("USER_UPDATE", &user(0));
   rewritten("USER_UPDATE", &user(2));
   assert!(app.enqueued(|app| app.turn(false)).is_empty());
});

scenario!(stops_when_turned_off, |app| {
   app.turn(false);

   let user = json!({ "id": app.me().to_string(), "premium_type": 0 });
   assert_eq!(rewritten("USER_UPDATE", &user), None);
});
