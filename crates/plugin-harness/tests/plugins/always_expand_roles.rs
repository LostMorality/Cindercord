use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(expands_profile_roles, |app| {
   assert_eq!(app.tweaks(), [Tweak::OpenProfileRoles]);

   app.setting("hideArrow").switch(true);
   assert_eq!(app.tweaks(), [Tweak::ExpandProfileRoles]);

   app.setting("hideArrow").switch(false);
   assert_eq!(app.tweaks(), [Tweak::OpenProfileRoles]);
});
