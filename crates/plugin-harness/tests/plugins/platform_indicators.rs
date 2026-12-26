use std::time::Duration;

use phoenix_runtime::{
   Decoration,
   Tweak,
   gateway,
};
use plugin_harness::{
   Host,
   scenario,
};
use serde_json::json;

scenario!(names_each_platform_in_its_tooltip, |app| {
   let friend = app.user();
   let presence = json!({
      "user": { "id": friend.id().to_string() },
      "status": "online",
      "client_status": { "desktop": "online", "mobile": "idle" },
   });
   let id = gateway::event("PRESENCE_UPDATE").expect("the Discord build has the event");
   gateway::observe(id, &presence.to_string());
   app.elapse(Duration::ZERO);

   let drawn = app.decorations(Decoration::MemberName, friend.id());
   assert_eq!(drawn.len(), 1);
   let mut tooltips = drawn[0]
      .pieces
      .iter()
      .map(|piece| piece.detail.tooltip.as_deref())
      .collect::<Vec<_>>();
   tooltips.sort_unstable();
   if matches!(app.host(), Host::Android | Host::Ios) {
      assert_eq!(tooltips, [None]);
   } else {
      assert_eq!(tooltips, [Some("Desktop"), Some("Mobile")]);
      assert!(drawn[0].pieces.iter().all(|piece| piece.icons.len() == 1));
   }
});

scenario!(colors_the_phones_unless_told_not_to, |app| {
   assert_eq!(app.tweaks(), [Tweak::ColorMobileStatus]);
   app.setting("colorMobileIndicator").switch(false);
   assert!(app.tweaks().is_empty());
});
