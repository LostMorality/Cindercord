use phoenix_runtime::{
   Chosen,
   Surface,
   Tweak,
};
use plugin_harness::scenario;

scenario!(waits_ten_minutes_and_never_less_than_discord, |app| {
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(10)]);

   app.setting("idleTimeout").number(0.0);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(0)]);

   app.setting("idleTimeout").number(0.25);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(10)]);

   app.setting("idleTimeout").number(4.0);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(10)]);

   app.setting("idleTimeout").number(-3.0);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(0)]);

   app.setting("idleTimeout").number(45.4);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(45)]);

   // The original's slider ends at an hour.
   app.setting("idleTimeout").number(90.4);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(60)]);
});

scenario!(
   takes_over_the_minutes_of_the_setting_before,
   storage = None,
   settings = &[("minutes", Chosen::Number(45.0))],
   |app| {
      assert_eq!(app.tweaks(), [Tweak::IdleTimeout(45)]);

      app.setting("idleTimeout").number(20.0);
      app.restart();
      assert_eq!(app.tweaks(), [Tweak::IdleTimeout(20)]);
   }
);

scenario!(stays_idle_until_told_to_go_online, |app| {
   app.offers(Surface::Notices);
   app.offers(Surface::Presence);
   app.restart();

   app.come_back();
   app.come_back();
   let notices = app.notices();
   let [notice] = &notices[..] else {
      panic!("one bar, however often: {}", notices.len());
   };
   assert_eq!(
      notice.args["text"],
      "Welcome back! Click the button to go online. Click the X to stay idle until reload."
   );
   assert_eq!(notice.args["button"], "Exit idle");
   assert_eq!(app.idle_exits(), 0);

   app.press_notice(notice);
   assert_eq!(app.idle_exits(), 1);

   app.come_back();
   app.close_notice(&app.notices()[0]);
   assert_eq!(app.idle_exits(), 0);
});

scenario!(asks_again_after_the_setting_was_off, |app| {
   app.offers(Surface::Notices);
   app.offers(Surface::Presence);
   app.restart();
   app.come_back();
   assert_eq!(app.notices().len(), 1);

   app.setting("remainInIdle").switch(false);
   app.setting("remainInIdle").switch(true);
   app.come_back();
   assert_eq!(app.notices().len(), 1);
});

scenario!(goes_online_by_itself_with_the_setting_off, |app| {
   app.offers(Surface::Notices);
   app.offers(Surface::Presence);
   app.restart();
   app.setting("remainInIdle").switch(false);

   app.come_back();
   assert!(app.notices().is_empty());
});
