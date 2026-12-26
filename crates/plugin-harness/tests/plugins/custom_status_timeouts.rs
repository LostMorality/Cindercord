use std::time::Duration;

use phoenix_runtime::account::current_user;
use plugin_harness::{
   App,
   UserAction,
   scenario,
};

#[path = "../../../../plugins/custom-status-timeouts/src/timeouts.rs"]
mod timeouts;
#[path = "../../../../plugins/custom-status-timeouts/src/told.rs"]
mod told;

use timeouts::{
   Extra,
   OWN,
   Timeout,
   build,
};
use told::Told;

fn row<'app>(app: &'app App, label: &str) -> UserAction<'app> {
   app.status_actions()
      .into_iter()
      .find(|row| row.label() == label)
      .expect("the status menu has the row")
}

fn labels(extra: &Extra<'_>, forever_on_top: bool) -> Vec<String> {
   let own = OWN
      .iter()
      .map(|(_, english, duration)| {
         Timeout {
            label:    (*english).to_owned(),
            duration: *duration,
         }
      })
      .collect();
   build(own, extra, forever_on_top)
      .into_iter()
      .map(|timeout| timeout.label)
      .collect()
}

const DEFAULTS: Extra<'_> = Extra {
   seconds: "15, 30, 45",
   minutes: "5, 10, 30",
   hours:   "2, 4, 6, 12",
   days:    "1, 2",
};

/// The place of the row called `label` with the settings as they come.
fn at(label: &str) -> u32 {
   labels(&DEFAULTS, true)
      .iter()
      .position(|row| row == label)
      .expect("there is such a row") as u32
}

#[test]
fn the_rows_go_from_short_to_long() {
   assert_eq!(labels(&DEFAULTS, true), [
      "Forever",
      "For 15 Seconds",
      "For 30 Seconds",
      "For 45 Seconds",
      "For 5 Minutes",
      "For 10 Minutes",
      "For 15 Minutes",
      "For 30 Minutes",
      "For 1 Hour",
      "For 2 Hours",
      "For 4 Hours",
      "For 6 Hours",
      "For 8 Hours",
      "For 12 Hours",
      "For 24 Hours",
      "For 1 Day",
      "For 2 Days",
      "For 3 Days",
      "For 1 Week",
      "For 2 Weeks",
      "For 3 Weeks",
      "For 2 Months",
      "For 4 Months",
   ]);
}

#[test]
fn what_is_no_number_is_left_out() {
   let extra = Extra {
      seconds: "1, x, 0, , 2.5",
      minutes: "",
      hours:   "",
      days:    "",
   };
   let rows = labels(&extra, false);
   assert_eq!(rows[..2], ["For 1 Second", "For 2.5 Seconds"]);
   assert_eq!(rows.last().map(String::as_str), Some("Forever"));
   assert_eq!(rows.len(), 13);
}

#[test]
fn a_refused_status_leaves_what_discord_told_meanwhile() {
   let mut told = Told::new();
   told.hear(Some("idle".to_owned()));
   let dnd = told.begin("dnd");
   assert_eq!(told.now().as_deref(), Some("dnd"));
   told.hear(Some("invisible".to_owned()));
   told.end(dnd, false);
   assert_eq!(told.now().as_deref(), Some("invisible"));

   // Another account came to the front meanwhile.
   let dnd = told.begin("dnd");
   told.hear(None);
   told.end(dnd, false);
   assert_eq!(told.now(), None);
}

#[test]
fn refused_statuses_go_back_to_the_last_one_taken() {
   let mut told = Told::new();
   told.hear(Some("idle".to_owned()));
   let (dnd, invisible) = (told.begin("dnd"), told.begin("invisible"));
   told.end(dnd, false);
   assert_eq!(told.now().as_deref(), Some("invisible"));
   told.end(invisible, false);
   assert_eq!(told.now().as_deref(), Some("idle"));

   let (dnd, invisible) = (told.begin("dnd"), told.begin("invisible"));
   told.end(dnd, true);
   told.end(invisible, false);
   assert_eq!(told.now().as_deref(), Some("dnd"));
}

#[test]
fn a_status_taken_after_a_newer_one_was_refused_is_the_one_told() {
   let mut told = Told::new();
   told.hear(Some("online".to_owned()));
   let (idle, dnd) = (told.begin("idle"), told.begin("dnd"));
   told.end(dnd, false);
   assert_eq!(told.now().as_deref(), Some("online"));
   told.end(idle, true);
   assert_eq!(told.now().as_deref(), Some("idle"));

   // The answers come the other way round.
   let (invisible, dnd) = (told.begin("invisible"), told.begin("dnd"));
   told.end(dnd, true);
   told.end(invisible, true);
   assert_eq!(told.now().as_deref(), Some("dnd"));
}

scenario!(a_refused_status_leaves_the_end_of_the_one_before, |app| {
   if app.status_actions().is_empty() || current_user().is_none() {
      return;
   }
   app.pick_status("online");
   app.setting("extraSeconds").text("2");
   row(app, "Idle").press_row(1, app.user());
   app.refuse_status(1);
   row(app, "Do Not Disturb").press_row(1, app.user());
   assert_eq!(app.status(), "idle");
   app.wait_until("the first status ends", |app| app.status() == "online");
});

scenario!(each_status_that_can_end_has_a_row, |app| {
   let rows = app.status_actions();
   let labels = rows.iter().map(UserAction::label).collect::<Vec<_>>();
   if !labels.is_empty() {
      assert_eq!(labels, ["Idle", "Do Not Disturb", "Invisible"]);
   }
});

scenario!(a_status_ends_after_its_time, |app| {
   if app.status_actions().is_empty() || current_user().is_none() {
      return;
   }
   app.pick_status("online");
   app.setting("extraSeconds").text("1");
   let first = row(app, "Idle");
   // Forever, then the only row of seconds.
   first.press_row(1, app.user());
   assert_eq!(app.status(), "idle");
   app.elapse(Duration::from_millis(1500));
   app.wait_until("the status ends", |app| app.status() == "online");
   assert!(app.raw_requests().is_empty());
});

scenario!(another_status_picked_meanwhile_stays, |app| {
   if app.status_actions().is_empty() {
      return;
   }
   app.pick_status("online");
   app.setting("extraSeconds").text("1");
   row(app, "Idle").press_row(1, app.user());
   app.pick_status("dnd");
   app.elapse(Duration::from_millis(1500));
   assert_eq!(app.status(), "dnd");
   // Nor does the first status end when it is picked again later.
   app.elapse(Duration::from_millis(3500));
   app.pick_status("idle");
   app.elapse(Duration::from_millis(1500));
   assert_eq!(app.status(), "idle");
});

scenario!(a_status_picked_right_after_another_still_ends, |app| {
   if app.status_actions().is_empty() || current_user().is_none() {
      return;
   }
   app.pick_status("online");
   app.setting("extraSeconds").text("5");
   row(app, "Idle").press_row(1, app.user());
   row(app, "Do Not Disturb").press_row(1, app.user());
   // Discord tells of both once the second is set.
   app.pick_status("idle");
   app.pick_status("dnd");
   app.wait_until("the status ends", |app| app.status() == "online");
});

scenario!(forever_and_the_row_itself_never_end, |app| {
   if app.status_actions().is_empty() {
      return;
   }
   app.pick_status("online");
   row(app, "Do Not Disturb").press_row(at("Forever"), app.user());
   assert_eq!(app.status(), "dnd");
   row(app, "Invisible").press(app.user());
   assert_eq!(app.status(), "invisible");
   app.elapse(Duration::from_millis(200));
   assert_eq!(app.status(), "invisible");
});
