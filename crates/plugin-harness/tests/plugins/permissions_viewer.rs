use phoenix_runtime::Surface;
use plugin_harness::scenario;
use serde_json::json;

scenario!(only_channels_of_a_server_get_the_row, |app| {
   app.offers(Surface::Menus);
   app.restart();
   for (kind, rows) in [(0, 1), (2, 1), (4, 1), (1, 0), (3, 0), (11, 0)] {
      let context = json!({ "channel_id": "7", "type": kind });
      assert_eq!(
         app.menu_rows("channel", &context).len(),
         rows,
         "channel type {kind}"
      );
   }
   assert!(
      app.menu_rows("thread", &json!({ "channel_id": "7", "type": 11 }))
         .is_empty()
   );
});
