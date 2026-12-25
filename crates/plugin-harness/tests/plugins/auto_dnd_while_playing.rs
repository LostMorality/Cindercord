use std::time::Duration;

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
   assert_eq!(app.status(), "", "the status was set");
});

scenario!(discord_telling_of_the_plugins_own_change_is_no_pick, |app| {
   start(app, "idle");
   app.running_games(1);
   assert_eq!(app.status(), "dnd");
   app.pick_status("dnd");
   app.running_games(0);
   assert_eq!(app.status(), "idle");
});
