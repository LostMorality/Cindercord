use std::time::Duration;

use phoenix_runtime::gateway::observe_send;
use plugin_harness::{
   App,
   scenario,
};

fn start(app: &App, status: &str) {
   app.pick_status(status);
}

scenario!(a_game_sets_do_not_disturb_and_its_end_brings_the_status_back, |app| {
   start(app, "idle");
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.running_games(2);
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.running_games(0);
   assert_eq!(app.status(), "idle");
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
});

scenario!(a_status_never_picked_counts_as_online, |app| {
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.running_games(0);
   assert_eq!(app.status(), "online");
});

scenario!(invisible_stays_invisible, |app| {
   start(app, "invisible");
   app.running_games(1);
   assert_eq!(app.status(), "invisible");
   app.running_games(0);
   assert_eq!(app.status(), "invisible");
});

scenario!(a_status_picked_while_playing_is_kept, |app| {
   start(app, "online");
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.pick_status("idle");
   app.running_games(0);
   assert_eq!(app.status(), "idle");
});

scenario!(the_picked_status_is_set_and_one_already_on_is_left_alone, |app| {
   app.setting("statusToSet").pick("invisible");
   start(app, "online");
   app.running_games(1);
   assert_eq!(app.status(), "invisible");
   app.running_games(0);
   assert_eq!(app.status(), "online");
   app.setting("statusToSet").pick("online");
   app.running_games(1);
   assert_eq!(app.status(), "online");
   app.pick_status("idle");
   app.running_games(0);
   assert_eq!(app.status(), "idle");
});

scenario!(it_writes_nothing_over_http, |app| {
   start(app, "online");
   app.running_games(1);
   app.running_games(0);
   assert!(app.raw_requests().is_empty());
   assert!(app.toasts().is_empty());
});

scenario!(a_status_that_was_not_brought_back_is_tried_again, |app| {
   start(app, "idle");
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.refuse_status(1);
   app.running_games(0);
   assert_eq!(app.status(), "dnd");
   app.wait_until("the status comes back", |app| app.status() == "idle");
});

scenario!(the_next_game_still_brings_back_a_status_that_failed, |app| {
   start(app, "idle");
   app.running_games(1);
   app.refuse_status(1);
   app.running_games(0);
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.running_games(0);
   assert_eq!(app.status(), "idle");
});

scenario!(a_status_picked_after_a_failure_is_kept, |app| {
   start(app, "idle");
   app.running_games(1);
   app.refuse_status(1);
   app.running_games(0);
   app.pick_status("invisible");
   app.elapse(Duration::from_millis(2_500));
   assert_eq!(app.status(), "invisible");
});

scenario!(a_status_read_for_the_last_account_changes_nothing, |app| {
   app.switch_on_read("user_settings_proto", 42);
   app.running_games(1);
   assert_eq!(app.status(), "online", "the status was set");
});

scenario!(discord_telling_of_the_plugins_own_change_is_no_pick, |app| {
   start(app, "idle");
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.pick_status("dnd");
   app.running_games(0);
   assert_eq!(app.status(), "idle");
});

/// Discord sends an account's presence with `game` in it. Its status says
/// nothing about the account in front, which another account may have sent.
fn presence(app: &App, game: Option<&str>) {
   let activities = game.map(|name| serde_json::json!({ "type": 0, "name": name }));
   let frame = serde_json::json!({
      "op": 3,
      "d": {
         "since": 0,
         "status": "invisible",
         "afk": false,
         "activities": Vec::from_iter(activities),
      },
   });
   let _ = observe_send(&frame.to_string());
   app.elapse(Duration::ZERO);
}

scenario!(sets_do_not_disturb_for_a_game_and_goes_back, |app| {
   presence(app, None);
   assert_eq!(app.status(), "online");

   presence(app, Some("Celeste"));
   assert_eq!(app.status(), "dnd");
   presence(app, Some("Celeste"));

   presence(app, None);
   app.wait_until("restoring Online", |app| app.status() == "online");

   // At once, while the cache can still hold the last game's status.
   presence(app, Some("Hades"));
   assert_eq!(app.status(), "dnd");
});

scenario!(keeps_a_status_picked_during_the_game, |app| {
   presence(app, Some("Celeste"));
   presence(app, None);
   // Discord flushes the manual change after the last game presence.
   assert_eq!(app.status(), "dnd");
   app.set_status("idle");
   app.elapse(Duration::from_millis(5200));
   assert_eq!(app.status(), "idle");
});

scenario!(goes_back_when_the_setting_changed_during_the_game, |app| {
   presence(app, Some("Celeste"));
   app.setting("statusToSet").pick("idle");
   presence(app, None);
   app.wait_until("restoring Online", |app| app.status() == "online");
   presence(app, Some("Hades"));
   assert_eq!(app.status(), "idle");
   presence(app, None);
   app.wait_until("restoring Online again", |app| app.status() == "online");
});

scenario!(leaves_another_account_alone, |app| {
   let me = app.me();
   presence(app, Some("Celeste"));
   assert_eq!(app.status(), "dnd");

   app.accounts(me + 1, true);
   presence(app, None);
   assert_eq!(app.status(), "dnd");

   app.accounts(me, true);
   presence(app, None);
   app.wait_until("restoring Online", |app| app.status() == "online");
});

scenario!(goes_back_when_turned_off_during_a_game, |app| {
   presence(app, Some("Celeste"));
   assert_eq!(app.status(), "dnd");
   app.turn(false);
   assert_eq!(app.status(), "online");
});

scenario!(leaves_the_invisible_alone, |app| {
   app.set_status("invisible");
   presence(app, Some("Celeste"));
   assert_eq!(app.status(), "invisible");

   presence(app, None);
   app.setting("keep-invisible").switch(false);
   presence(app, Some("Celeste"));
   assert_eq!(app.status(), "dnd");
});

scenario!(skips_games_on_the_list, |app| {
   app.setting("ignored").text("my rpc\n");
   presence(app, Some("My RPC"));
   assert_eq!(app.status(), "online");

   presence(app, Some("Celeste"));
   assert_eq!(app.status(), "dnd");
});

// Discord closing doesn't stop the plugin, so what it kept is all that's left.
scenario!(
   goes_back_after_discord_closed_during_a_game,
   storage = Some(r#"{"before":{"account":1,"before":"idle","set":"online"}}"#),
   |app| {
      presence(app, None);
      assert_eq!(app.status(), "idle");
   }
);
