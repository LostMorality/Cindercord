use std::panic::{
   AssertUnwindSafe,
   catch_unwind,
};

use plugin_harness::{
   App,
   HeldKeys,
   Message,
   scenario,
};

const CROISSANT: &str =
   "https://github.com/Equicord/Equibored/raw/main/sounds/equissant/croissant.mp3";

/// How often the croissant played. The harness only tells what a plugin called
/// when it panics, as asking for a page that isn't open does.
fn plays(app: &App) -> usize {
   let refused = catch_unwind(AssertUnwindSafe(|| {
      let _ = app.page();
   }))
   .expect_err("the plugin has no page");
   let calls = refused
      .downcast_ref::<String>()
      .expect("the panic says what the plugin called");
   assert!(calls.contains("the plugin called:"), "{calls}");
   calls
      .lines()
      .filter(|line| line.contains("preview_sound"))
      .inspect(|line| assert!(line.contains("croissant.mp3") && line.ends_with(" 100"), "{line}"))
      .count()
}

fn click(app: &App, times: u64) {
   for _ in 0..times {
      assert!(app.click_window(), "the plugin hears of the click");
   }
}

/// Turns the plugin on anew with the sound there to download.
fn online(app: &App) {
   app.web(CROISSANT, 200, &"sound");
   app.restart();
}

scenario!(plays_on_every_tenth_click, |app| {
   online(app);
   click(app, 9);
   assert_eq!(plays(app), 0);
   click(app, 1);
   assert_eq!(plays(app), 1);
   click(app, 9);
   assert_eq!(plays(app), 1);
   click(app, 1);
   assert_eq!(plays(app), 2);
});

scenario!(a_click_on_a_message_counts_once, |app| {
   online(app);
   app.setting("amount").number(2.0);
   let taken = app.click(&Message::new(900), HeldKeys::default());
   assert!(!taken, "Discord still gets the click");
   click(app, 1);
   assert_eq!(plays(app), 0);
   click(app, 1);
   assert_eq!(plays(app), 1);
});

scenario!(a_new_amount_applies_to_the_running_count, |app| {
   online(app);
   click(app, 4);
   app.setting("amount").number(5.0);
   click(app, 1);
   assert_eq!(plays(app), 1);
   app.setting("amount").number(1.0);
   click(app, 3);
   assert_eq!(plays(app), 4);
});

scenario!(an_amount_past_the_count_waits_for_a_multiple, |app| {
   online(app);
   click(app, 7);
   app.setting("amount").number(5.0);
   click(app, 2);
   assert_eq!(plays(app), 0);
   click(app, 1);
   assert_eq!(plays(app), 1);
});

scenario!(odd_amounts_do_as_a_remainder_does, |app| {
   online(app);
   app.setting("amount").number(0.0);
   click(app, 12);
   assert_eq!(plays(app), 0);
   app.restart();
   app.setting("amount").number(2.5);
   click(app, 4);
   assert_eq!(plays(app), 0);
   click(app, 1);
   assert_eq!(plays(app), 1);
   app.setting("amount").number(-2.0);
   click(app, 2);
   assert_eq!(plays(app), 2);
});

scenario!(turning_it_off_forgets_the_count, |app| {
   online(app);
   click(app, 9);
   app.turn(false);
   assert!(!app.click_window());
   app.turn(true);
   click(app, 9);
   assert_eq!(plays(app), 0);
   click(app, 1);
   assert_eq!(plays(app), 1);
});

scenario!(downloads_the_sound_before_it_is_needed_and_once, |app| {
   online(app);
   let asked = || app.fetched().iter().filter(|url| *url == CROISSANT).count();
   let before = asked();
   app.setting("amount").number(1.0);
   click(app, 3);
   assert_eq!(plays(app), 3);
   assert_eq!(asked(), before);
});

scenario!(a_failed_download_stays_silent_until_one_works, |app| {
   app.web(CROISSANT, 404, &"");
   app.restart();
   app.setting("amount").number(1.0);
   click(app, 2);
   assert_eq!(plays(app), 0);
   assert!(app.toasts().is_empty());
   app.web(CROISSANT, 200, &"sound");
   click(app, 1);
   assert_eq!(plays(app), 1);
});
