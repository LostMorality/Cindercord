use phoenix_runtime::Surface;
use plugin_harness::{
   App,
   Channel,
   Event,
   Host,
   scenario,
};
use serde_json::json;

fn rows(app: &App, group: Channel) -> Vec<serde_json::Value> {
   app.menu_rows("gdm", &context(group))
}

fn context(group: Channel) -> serde_json::Value {
   json!({ "channel_id": group.id().to_string(), "type": 3 })
}

fn press(app: &App, row: &str, group: Channel) {
   app.press_menu_row("gdm", &context(group), &[row]);
}

fn list(hidden: &[Channel], show: bool) -> Option<serde_json::Value> {
   let mut ids = hidden.iter().map(|group| group.id()).collect::<Vec<_>>();
   ids.sort_unstable();
   let ids = ids.iter().map(u64::to_string).collect::<Vec<_>>();
   let (label, icon) = if show {
      ("Hide Hidden Groups", "Eye")
   } else {
      ("Show Hidden Groups", "EyeSlash")
   };
   Some(json!({
      "hidden": ids,
      "show": show,
      "button": { "label": label, "icon": icon },
   }))
}

fn starts(app: &App) -> bool {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return false;
   }
   app.offers(Surface::Menus);
   app.restart();
   true
}

scenario!(hides_groups_from_their_menu_and_shows_them_by_the_eye, |app| {
   if !starts(app) {
      return;
   }
   let (alice, bob) = (app.user(), app.user());
   let (first, second) = (app.group_dm(&[alice, bob]), app.group_dm(&[bob]));
   let row = |id: &str, label: &str, icon: &str| {
      [json!({ "id": id, "label": label, "icon": icon, "lead": ["leave-group"] })]
   };
   assert_eq!(app.dm_filter(), list(&[], false));
   assert_eq!(rows(app, first), row("hide", "Hide Group", "EyeSlash"));

   press(app, "hide", first);
   assert_eq!(app.dm_filter(), list(&[first], false));
   assert_eq!(rows(app, first), row("unhide", "Unhide Group", "Eye"));
   assert_eq!(rows(app, second), row("hide", "Hide Group", "EyeSlash"));

   app.press_dm_heading();
   assert_eq!(app.dm_filter(), list(&[first], true));
   app.press_dm_heading();
   assert_eq!(app.dm_filter(), list(&[first], false));

   app.press_dm_heading();
   press(app, "hide", second);
   assert_eq!(app.dm_filter(), list(&[first, second], false), "hiding one hides them again");

   app.press_dm_heading();
   press(app, "unhide", first);
   assert_eq!(app.dm_filter(), list(&[second], true), "unhiding leaves the eye as it was");
});

scenario!(hidden_groups_and_the_eye_outlast_a_restart, |app| {
   if !starts(app) {
      return;
   }
   let group = app.group_dm(&[app.user()]);
   press(app, "hide", group);
   app.press_dm_heading();
   app.turn(false);
   assert_eq!(app.dm_filter(), None);
   app.turn(true);
   assert_eq!(app.dm_filter(), list(&[group], true));
});

scenario!(a_message_unhides_its_group_only_when_asked_to, |app| {
   if !starts(app) {
      return;
   }
   let (group, other) = (app.group_dm(&[app.user()]), app.group_dm(&[app.user()]));
   let arrives = |channel: Channel| {
      app.gateway_json(
         Event::MessageCreate,
         &format!(r#"{{"id":"900","channel_id":"{}","content":"hi"}}"#, channel.id()),
      );
   };
   press(app, "hide", group);
   arrives(group);
   assert_eq!(app.dm_filter(), list(&[group], false));

   app.setting("unhideOnMessage").switch(true);
   arrives(other);
   assert_eq!(app.dm_filter(), list(&[group], false));
   arrives(group);
   assert_eq!(app.dm_filter(), list(&[], false));

   press(app, "hide", group);
   app.setting("unhideOnMessage").switch(false);
   arrives(group);
   assert_eq!(app.dm_filter(), list(&[group], false));
});

scenario!(a_client_that_cannot_filter_the_list_gets_no_menu_row, |app| {
   if !starts(app) {
      return;
   }
   app.plain_dm_list();
   app.restart();
   assert_eq!(app.dm_filter(), None);
   assert!(rows(app, app.group_dm(&[app.user()])).is_empty());
});
