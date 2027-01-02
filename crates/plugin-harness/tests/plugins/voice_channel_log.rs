use std::time::Duration;

use phoenix_runtime::MountSlot;
use plugin_harness::{
   Api,
   App,
   Change,
   Channel,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const FRIEND: u64 = 77;

/// A voice channel of a server, with this client in it.
fn call(app: &App) -> Channel {
   let channel = app.server().channel();
   event(
      app,
      "CHANNEL_UPDATE",
      &json!({ "id": channel.id().to_string(), "type": 2 }),
   );
   app.change(Change::SignedIn);
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(channel.id()),
   });
   channel
}

/// Past the time in which others count as having been there already.
fn settle(app: &App) {
   app.elapse(Duration::from_millis(5_100));
}

fn voice(app: &App, channel: Option<u64>, changed: &Value) {
   let mut state = json!({
      "user_id": FRIEND.to_string(),
      "channel_id": channel.map(|id| id.to_string()),
      "session_id": "other",
      "mute": false, "deaf": false, "self_video": false, "self_stream": false,
      "member": { "user": { "id": FRIEND.to_string(), "username": "ada", "global_name": "Ada" } },
   });
   for (key, value) in changed.as_object().expect("an object") {
      state[key] = value.clone();
   }
   event(app, "VOICE_STATE_UPDATE", &state);
}

/// Tells the plugin of `event`, which the harness has no name for.
fn event(app: &App, name: &str, body: &Value) {
   let id = phoenix_runtime::gateway::event(name).expect("the build has the event");
   phoenix_runtime::gateway::observe(id, &body.to_string());
   app.elapse(Duration::from_millis(100));
}

fn open(app: &App) {
   app.button(MountSlot::HeaderActions).press();
}

/// What the open dialog says happened, top first.
fn said(app: &App) -> Vec<String> {
   const WORDS: [&str; 8] = [
      "Joined", "Left", "Moved", "Server ", "Turned", "Started", "Stopped", "Played",
   ];
   app.page()
      .texts()
      .into_iter()
      .filter(|text| WORDS.iter().any(|word| text.starts_with(word)))
      .map(str::to_owned)
      .collect()
}

scenario!(only_voice_channels_get_the_row, |app| {
   let voice = call(app);
   let text = app.server().channel();
   let rows = app.channel_actions();
   let [row] = &rows[..] else {
      panic!("one row");
   };
   assert_eq!(row.label(), "View Voice Channel Logs");
   assert!(row.shown_on(voice));
   assert!(!row.shown_on(text));
});

scenario!(the_header_button_opens_the_calls_log, |app| {
   call(app);
   assert_eq!(
      app.button(MountSlot::HeaderActions).label(),
      "Voice Channel Logs"
   );
   open(app);
   assert!(app.page().title().ends_with(" logs"));
   assert_eq!(said(app), ["Joined the channel"]);
   assert!(app.page().texts().contains(&"start of call"));
});

scenario!(a_row_names_its_person_and_takes_the_themes_colors, |app| {
   let channel = call(app).id();
   settle(app);
   open(app);
   voice(app, Some(channel), &json!({}));
   let page = app.page();
   assert_eq!(page.tooltips().last(), Some(&"Ada"));
   assert_eq!(page.icon_colors(), ["status-positive", "status-positive"]);
});

scenario!(logs_what_others_do_and_follows_it_live, |app| {
   let channel = call(app).id();
   settle(app);
   open(app);
   voice(app, Some(channel), &json!({}));
   voice(app, Some(channel), &json!({ "mute": true }));
   voice(
      app,
      Some(channel),
      &json!({ "mute": true, "self_video": true }),
   );
   voice(
      app,
      Some(channel),
      &json!({ "mute": true, "self_stream": true }),
   );
   voice(
      app,
      Some(channel + 1),
      &json!({ "mute": true, "self_stream": true }),
   );
   voice(
      app,
      Some(channel),
      &json!({ "mute": true, "self_stream": true }),
   );
   voice(app, None, &json!({}));
   assert_eq!(said(app), [
      "Joined the channel",
      "Joined the channel",
      "Server muted",
      "Turned on camera",
      "Turned off camera",
      "Started screensharing",
      "Moved to another channel",
      "Moved from another channel",
      "Left the channel",
   ]);
   assert!(app.page().texts().contains(&"Ada"));
});

scenario!(those_already_there_are_not_logged_as_joining, |app| {
   let channel = call(app).id();
   voice(app, Some(channel), &json!({}));
   open(app);
   assert_eq!(said(app), ["Joined the channel"]);
});

scenario!(the_first_change_of_someone_already_there_is_logged, |app| {
   let channel = call(app).id();
   app.change(Change::Voice {
      user:    app.me(),
      channel: None,
   });
   // Only the host takes in this one, like a call from before the start.
   phoenix_runtime::voice::follow(
      "GUILD_CREATE",
      &json!({ "id": "9", "voice_states": [{
         "user_id": FRIEND.to_string(), "channel_id": channel.to_string(), "self_video": true,
      }] })
      .to_string(),
   );
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(channel),
   });
   voice(
      app,
      Some(channel),
      &json!({ "guild_id": "9", "mute": true, "self_video": true }),
   );
   open(app);
   let said = said(app);
   assert_eq!(said.last().map(String::as_str), Some("Server muted"));
   assert!(!said.iter().any(|line| line.contains("camera")), "{said:?}");
});

scenario!(a_switched_off_kind_is_left_out, |app| {
   app.setting("logJoinLeave").switch(false);
   let channel = call(app).id();
   settle(app);
   voice(app, Some(channel), &json!({}));
   voice(app, Some(channel), &json!({ "deaf": true }));
   open(app);
   assert_eq!(said(app), ["Server deafened"]);
});

scenario!(blocked_people_are_left_out_when_asked, |app| {
   app.setting("ignoreBlockedUsers").switch(true);
   app.change(Change::Blocked { user: FRIEND });
   let channel = call(app).id();
   settle(app);
   voice(app, Some(channel), &json!({}));
   open(app);
   assert_eq!(said(app), ["Joined the channel"]);
});

scenario!(clearing_empties_the_log, |app| {
   call(app);
   open(app);
   let page = app.page();
   let clear = page
      .buttons()
      .iter()
      .position(|label| *label == "Clear logs")
      .expect("the button is there");
   page.press(clear);
   assert!(app.page().texts().contains(&"No logs to display."));
});

scenario!(sounds_can_be_played_and_saved, |app| {
   let channel = call(app).id();
   let sound = |channel: u64| {
      json!({
         "channel_id": channel.to_string(),
         "user_id": FRIEND.to_string(),
         "sound_id": "4242",
         "emoji": { "id": null, "name": "\u{1f986}" },
      })
   };
   event(app, "VOICE_CHANNEL_EFFECT_SEND", &sound(channel + 1));
   event(app, "VOICE_CHANNEL_EFFECT_SEND", &sound(channel));
   open(app);
   assert_eq!(said(app), [
      "Joined the channel",
      "Played a soundboard sound"
   ]);
   let page = app.page();
   let buttons = page.buttons();
   let save = buttons
      .iter()
      .position(|label| *label == "Save sound")
      .expect("the button is there");
   assert!(buttons.contains(&"Play sound"));
   // Not answered, so nothing is saved.
   page.press(save);
   assert_eq!(app.fetched(), [
      "https://cdn.discordapp.com/soundboard-sounds/4242"
   ]);
});

scenario!(names_the_activity_people_start_and_stop, |app| {
   let channel = call(app).id();
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   "/applications/55/public".to_owned(),
      },
      200,
      &json!({ "id": "55", "name": "Chess", "icon": null }),
   );
   let activity = |people: Value| {
      json!({
         "application_id": "55",
         "location": { "channel_id": channel.to_string() },
         "participants": people,
      })
   };
   let friend = json!([{ "user_id": FRIEND.to_string(), "session_id": "other" }]);
   event(
      app,
      "EMBEDDED_ACTIVITY_UPDATE_V2",
      &activity(friend.clone()),
   );
   event(app, "EMBEDDED_ACTIVITY_UPDATE_V2", &activity(friend));
   event(app, "EMBEDDED_ACTIVITY_UPDATE_V2", &activity(json!([])));
   open(app);
   assert_eq!(said(app), [
      "Joined the channel",
      "Started Chess",
      "Stopped Chess"
   ]);
   assert_eq!(app.requests().len(), 1, "the name is asked for once");
});

scenario!(
   an_activity_left_before_its_name_came_still_reads_in_order,
   |app| {
      let channel = call(app).id();
      app.reply_with(
         Api::Other {
            method: Method::Get,
            path:   "/applications/55/public".to_owned(),
         },
         200,
         &json!({ "id": "55", "name": "Chess", "icon": null }),
      );
      let activity = move |people: Value| {
         json!({
            "application_id": "55",
            "location": { "channel_id": channel.to_string() },
            "participants": people,
         })
      };
      let left = activity(json!([])).to_string();
      app.before_reply(move || {
         let id = phoenix_runtime::gateway::event("EMBEDDED_ACTIVITY_UPDATE_V2")
            .expect("the build has the event");
         phoenix_runtime::gateway::observe(id, &left);
         // The second name comes before the first.
         std::thread::sleep(Duration::from_millis(500));
      });
      event(
         app,
         "EMBEDDED_ACTIVITY_UPDATE_V2",
         &activity(json!([{ "user_id": FRIEND.to_string(), "session_id": "other" }])),
      );
      open(app);
      assert_eq!(said(app), [
         "Joined the channel",
         "Started Chess",
         "Stopped Chess"
      ]);
   }
);

scenario!(leaving_another_servers_call_late_is_no_leave, |app| {
   let channel = call(app).id();
   settle(app);
   voice(app, Some(channel + 1), &json!({ "guild_id": "8" }));
   voice(app, Some(channel), &json!({ "guild_id": "9" }));
   voice(app, None, &json!({ "guild_id": "8" }));
   open(app);
   assert_eq!(said(app), [
      "Joined the channel",
      "Moved from another channel"
   ]);
   voice(app, None, &json!({ "guild_id": "9" }));
   assert_eq!(
      said(app).last().map(String::as_str),
      Some("Left the channel")
   );
});

scenario!(a_batch_of_states_counts_like_single_ones, |app| {
   let channel = call(app).id();
   settle(app);
   let state =
      |user: u64| json!({ "user_id": user.to_string(), "channel_id": channel.to_string() });
   event(
      app,
      "VOICE_STATE_UPDATE_BATCH",
      &json!({ "guild_id": "9", "voice_states": [state(FRIEND), state(FRIEND + 1)] }),
   );
   event(app, "VOICE_STATE_UPDATE_BATCH", &json!([state(FRIEND + 2)]));
   open(app);
   assert_eq!(said(app), ["Joined the channel"; 4]);
});

scenario!(leaving_the_call_ends_it_and_keeps_its_log, |app| {
   let channel = call(app);
   app.change(Change::Voice {
      user:    app.me(),
      channel: None,
   });
   app.channel_actions()[0].press(channel);
   assert_eq!(said(app), ["Joined the channel", "Left the channel"]);
   assert!(!app.page().texts().iter().any(|text| text.contains("call")));
   settle(app);
   voice(app, Some(channel.id()), &json!({}));
   assert_eq!(said(app).len(), 2, "only the own call is logged");
});

scenario!(a_change_the_host_knows_ahead_of_a_server_is_logged, |app| {
   let channel = call(app).id();
   settle(app);
   voice(app, Some(channel), &json!({ "guild_id": "9" }));
   phoenix_runtime::voice::follow(
      "GUILD_CREATE",
      &json!({ "id": "9", "voice_states": [{
         "user_id": FRIEND.to_string(), "channel_id": channel.to_string(), "mute": true,
      }] })
      .to_string(),
   );
   event(
      app,
      "GUILD_CREATE",
      &json!({ "id": "8", "voice_states": [] }),
   );
   voice(
      app,
      Some(channel),
      &json!({ "guild_id": "9", "mute": true }),
   );
   open(app);
   assert_eq!(said(app).last().map(String::as_str), Some("Server muted"));
});

scenario!(a_new_session_forgets_where_people_were, |app| {
   let channel = call(app).id();
   settle(app);
   voice(app, Some(channel + 1), &json!({}));
   event(
      app,
      "READY",
      &json!({ "user": { "id": app.me().to_string() }, "session_id": "new", "guilds": [] }),
   );
   voice(app, Some(channel), &json!({}));
   open(app);
   assert_eq!(said(app), ["Joined the channel"; 2]);
});
