use plugin_harness::{
   Api,
   App,
   Change,
   Host,
   User,
   scenario,
};
use phoenix_runtime::Surface;
use serde_json::json;

const SERVER: u64 = 40;
const STAGE: u64 = 41;

fn streams(app: &App, user: User) {
   app.change(Change::Streaming {
      user:    user.id(),
      server:  Some(SERVER),
      channel: STAGE,
   });
}

fn preview(user: User) -> Api {
   Api::StreamPreview {
      user:    user.id(),
      server:  Some(SERVER),
      channel: STAGE,
   }
}

scenario!(shows_its_row_only_on_someone_streaming, |app| {
   let user = app.user();
   let row = app.user_action();
   assert_eq!(row.label(), "View Stream Preview");
   assert!(!row.shown_on(user));

   streams(app, user);
   assert!(row.shown_on(user));

   app.change(Change::Voice {
      user:    user.id(),
      channel: Some(STAGE),
   });
   assert!(!row.shown_on(user));
});

scenario!(opens_the_frame_discord_keeps_of_the_stream, |app| {
   let user = app.user();
   streams(app, user);
   app.reply(preview(user), 200);

   app.user_action().press(user);

   let page = app.page();
   assert_eq!(page.title(), "Stream Preview");
   assert_eq!(page.images(), [user.stream_frame()]);
});

scenario!(reads_a_call_without_a_server, |app| {
   let user = app.user();
   app.change(Change::Streaming {
      user:    user.id(),
      server:  None,
      channel: STAGE,
   });

   app.user_action().press(user);

   assert_eq!(app.requests(), [Api::StreamPreview {
      user:    user.id(),
      server:  None,
      channel: STAGE,
   }]);
});

scenario!(says_when_a_stream_has_no_preview_yet, |app| {
   let user = app.user();
   streams(app, user);
   app.reply(preview(user), 404);

   app.user_action().press(user);

   assert_eq!(app.toasts(), ["This stream has no preview yet"]);
});

scenario!(a_streams_own_menu_has_the_row_too, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.offers(Surface::Menus);
   app.restart();
   let user = app.user();
   app.reply(preview(user), 404);
   let stream = json!({
      "user_id": user.id().to_string(),
      "channel_id": STAGE.to_string(),
      "guild_id": SERVER.to_string(),
   });

   let rows = app.menu_rows("stream", &stream);
   assert_eq!(rows.len(), 1);
   assert_eq!(rows[0]["label"], "View Stream Preview");
   app.press_menu_row("stream", &stream, &["view-stream-preview"]);

   assert_eq!(app.requests(), [preview(user)]);
});
