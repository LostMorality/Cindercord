use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(keeps_the_rpc_server_off, |app| {
   assert_eq!(app.tweaks(), [Tweak::NoRpc]);
   app.restart();
   assert_eq!(app.tweaks(), [Tweak::NoRpc]);
});
