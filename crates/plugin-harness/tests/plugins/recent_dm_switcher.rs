use std::{
   thread,
   time::Duration,
};

use phoenix_runtime::{
   wasm::OWNED,
   wasm_button_pressed,
};
use plugin_harness::{
   App,
   Channel,
   Host,
   scenario,
};

/// Longer than the plugin takes to see that another channel is open.
const SEEN: Duration = Duration::from_millis(700);
const SHORT: Duration = Duration::from_millis(200);
/// Longer than a pick waits where the system can't say whether Ctrl is held.
const DONE: Duration = Duration::from_millis(1200);

fn visit(app: &App, channel: Channel) -> Channel {
   let channel = channel.open();
   app.elapse(SEEN);
   channel
}

fn url(channel: Channel) -> String {
   format!("discord://-/channels/@me/{}", channel.id())
}

/// The plugin's two shortcuts, the first things it holds.
const NEXT: u64 = OWNED | 1;
const PREVIOUS: u64 = OWNED | 2;

fn tab(app: &App) {
   wasm_button_pressed(NEXT);
   app.elapse(DONE);
}

scenario!(goes_back_to_the_dm_before, |app| {
   let first = visit(app, app.dm_with(app.user()));
   let _second = visit(app, app.dm_with(app.user()));
   tab(app);
   assert_eq!(app.opened(), [url(first)]);
});

scenario!(servers_are_not_remembered, |app| {
   let dm = visit(app, app.dm_with(app.user()));
   visit(app, app.server().channel());
   visit(app, app.server().channel());
   tab(app);
   assert_eq!(app.opened(), [url(dm)]);
});

scenario!(names_the_dm_in_a_toast, |app| {
   app.setting("visualStyle").pick("toast");
   let person = app.user();
   let dm = visit(app, app.dm_with(person));
   visit(app, app.dm_with(app.user()));
   tab(app);
   assert_eq!(app.toasts(), [format!(
      "Switching to: {}",
      person.username()
   )]);
   assert_eq!(app.opened(), [url(dm)]);
});

// Only macOS keeps a cycle open here: elsewhere no key is held in a scenario,
// which ends it at once.
scenario!(cycles_both_ways_before_it_opens_one, |app| {
   if !matches!(app.host(), Host::Macos) {
      return;
   }
   app.setting("visualStyle").pick("toast");
   let people = [app.user(), app.user(), app.user()];
   let dms = people.map(|user| visit(app, app.dm_with(user)));
   for (before, id) in [NEXT, NEXT, PREVIOUS].into_iter().enumerate() {
      wasm_button_pressed(id);
      // Presses made while the cache is still being read count as one step.
      for _ in 0..50 {
         if app.toasts().len() > before {
            break;
         }
         thread::sleep(Duration::from_millis(10));
      }
   }
   let named = |at: usize| format!("Switching to: {}", people[at].username());
   assert_eq!(app.toasts(), [named(1), named(0), named(1)]);
   assert!(
      app.opened().is_empty(),
      "nothing opens before the last press is over"
   );
   app.elapse(DONE);
   assert_eq!(app.opened(), [url(dms[1])]);
});

scenario!(shows_a_page_of_cards, |app| {
   if !matches!(app.host(), Host::Macos) {
      return;
   }
   app.setting("overlayRowLength").number(3.0);
   let people = [app.user(), app.user(), app.user(), app.user()];
   for user in people {
      visit(app, app.dm_with(user));
   }
   let names = |range: &[usize]| {
      range
         .iter()
         .map(|&at| people[at].username())
         .collect::<Vec<_>>()
   };
   wasm_button_pressed(NEXT);
   thread::sleep(SHORT);
   assert_eq!(app.page().texts(), names(&[3, 2, 1]));
   let plain = vec!["#00000026"];
   assert_eq!(app.page().shadows(), [
      vec!["#00000040"],
      plain.clone(),
      vec!["brand-500", "#00000040"],
      plain,
   ]);
   wasm_button_pressed(PREVIOUS);
   thread::sleep(SHORT);
   wasm_button_pressed(PREVIOUS);
   thread::sleep(SHORT);
   assert_eq!(
      app.page().texts(),
      names(&[0]),
      "the fourth is on the next page"
   );
   app.elapse(DONE);
   assert_eq!(app.opened().len(), 1);
});

scenario!(a_pick_goes_to_the_front_of_the_history, |app| {
   app.setting("visualStyle").pick("off");
   let first = visit(app, app.dm_with(app.user()));
   let second = visit(app, app.dm_with(app.user()));
   tab(app);
   visit(app, first);
   tab(app);
   assert_eq!(app.opened(), [url(first), url(second)]);
   assert!(app.toasts().is_empty());
});

scenario!(the_history_outlives_a_restart, |app| {
   let dm = visit(app, app.dm_with(app.user()));
   visit(app, app.server().channel());
   app.restart();
   // The shortcuts held anew have the next ids.
   for id in 3..10 {
      wasm_button_pressed(OWNED | id);
   }
   app.elapse(DONE);
   assert_eq!(app.opened().first(), Some(&url(dm)));
});

scenario!(turned_off_it_takes_no_keys, |app| {
   visit(app, app.dm_with(app.user()));
   visit(app, app.dm_with(app.user()));
   app.turn(false);
   tab(app);
   assert!(app.opened().is_empty());
});

scenario!(the_history_can_be_cleared, |app| {
   visit(app, app.dm_with(app.user()));
   let last = visit(app, app.dm_with(app.user()));
   visit(app, app.server().channel());
   app.setting("clearRdms").press();
   assert_eq!(app.toasts(), ["Cleared RDMS history"]);
   tab(app);
   assert!(app.opened().is_empty(), "{} was forgotten", last.id());
});
