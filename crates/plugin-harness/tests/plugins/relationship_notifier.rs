use std::time::Duration;

use phoenix_runtime::{
   Surface,
   gateway,
};
use plugin_harness::{
   App,
   scenario,
};
use serde_json::json;

const GONE: &str = "pal removed you as a friend.";

/// Has a friend named `pal` remove the account, and tells their id.
fn removed(app: &App) -> u64 {
   let id = app.user().id();
   let entry = json!({
      "id": id.to_string(),
      "type": 1,
      "user": { "id": id.to_string(), "username": "pal", "discriminator": "0" },
   });
   for name in ["RELATIONSHIP_ADD", "RELATIONSHIP_REMOVE"] {
      let event = gateway::event(name).expect("the Discord build has the event");
      gateway::observe(event, &entry.to_string());
      app.elapse(Duration::ZERO);
   }
   id
}

scenario!(a_click_opens_the_profile_of_who_left, |app| {
   app.offers(Surface::Notices);
   app.restart();
   let friend = removed(app);

   let shown = app.notices();
   assert_eq!(shown.iter().map(|notice| notice.op.as_str()).collect::<Vec<_>>(), ["notify"]);
   assert_eq!(shown[0].args["title"], "Relationship Notifier");
   assert_eq!(shown[0].args["body"], GONE);
   assert_eq!(shown[0].args["sticky"], false);

   app.press_notice(&shown[0]);
   assert_eq!(app.opened(), [format!("discord://-/users/{friend}")]);
});

scenario!(the_notices_setting_adds_the_bar, |app| {
   app.offers(Surface::Notices);
   app.setting("notices").switch(true);
   app.restart();
   removed(app);

   let shown = app.notices();
   assert_eq!(shown.len(), 2);
   assert_eq!(shown[0].op, "show-bar");
   assert_eq!(shown[0].args, json!({ "text": GONE, "kind": "warning" }));
   assert_eq!((shown[1].op.as_str(), &shown[1].args["sticky"]), ("notify", &false.into()));
});
