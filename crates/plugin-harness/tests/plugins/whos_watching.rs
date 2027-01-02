use plugin_harness::{
   Change,
   scenario,
};
use serde_json::json;

scenario!(names_everyone_watching_over_the_count_of_the_rest, |app| {
   app.change(Change::SignedIn);
   let key = format!("call:500:{}", app.me());
   app.gateway_event("STREAM_CREATE", &json!({ "stream_key": key, "viewer_ids": [] }));
   let panel = app.panel().expect("the panel is drawn");
   assert_eq!((&*panel.title, &*panel.subtitle), ("SPECTATORS - 0", "No spectators"));
   assert_eq!(app.panel_buttons(), [""; 0]);
   assert!(app.panel_under_activity());

   // Nobody the client knows.
   app.gateway_event(
      "STREAM_UPDATE",
      &json!({ "stream_key": key, "viewer_ids": ["9001", "9002"] }),
   );
   assert_eq!(app.panel_buttons(), ["+2\nSPECTATORS - 2\n+2 users"]);

   app.gateway_event("STREAM_DELETE", &json!({ "stream_key": key }));
   assert_eq!(app.panel(), None);
});
