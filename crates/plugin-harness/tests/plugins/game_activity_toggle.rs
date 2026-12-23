use phoenix_runtime::MountSlot;
use plugin_harness::{
   Change,
   scenario,
};

scenario!(shows_whether_game_activity_is_shared, |app| {
   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Disable Game Activity"
   );

   app.hide_game_activity();
   app.change(Change::Settings);

   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Enable Game Activity"
   );
});

scenario!(toggles_game_activity_through_discord_settings, |app| {
   app.button(MountSlot::AccountActions).press();
   assert!(!app.shows_game_activity());
   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Enable Game Activity"
   );

   app.button(MountSlot::AccountActions).press();
   assert!(app.shows_game_activity());
   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Disable Game Activity"
   );
   // It reads the linked accounts for its Spotify rows, and writes nothing.
   assert!(app.raw_requests().iter().all(|sent| sent.method == "GET"));
   assert!(app.toasts().is_empty());
});
