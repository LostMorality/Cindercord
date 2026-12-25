use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(has_no_limit_until_one_is_set, |app| {
   assert_eq!(app.tweaks(), [Tweak::MaxAccounts(0)]);

   app.setting("maxAccounts").number(12.0);
   assert_eq!(app.tweaks(), [Tweak::MaxAccounts(12)]);

   app.setting("maxAccounts").number(2.5);
   assert_eq!(app.tweaks(), [Tweak::MaxAccounts(3)]);

   app.setting("maxAccounts").number(-1.0);
   assert_eq!(app.tweaks(), [Tweak::MaxAccounts(0)]);
});
