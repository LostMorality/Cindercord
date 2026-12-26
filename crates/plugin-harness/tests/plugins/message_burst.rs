use std::{
   sync::mpsc,
   time::{
      Duration,
      SystemTime,
      UNIX_EPOCH,
   },
};

use plugin_harness::{
   Api,
   App,
   Draft,
   Event,
   Message,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// The id of a message sent `ago` before now.
fn id(ago: Duration) -> u64 {
   let sent = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .expect("the clock is past 1970")
      - ago;
   (u64::try_from(sent.as_millis()).expect("it fits") - 1_420_070_400_000) << 22
}

fn mine(app: &App, channel: u64, id: u64, text: &str) -> Message {
   Message::new(id)
      .in_channel(channel)
      .by(app.me())
      .saying(text)
}

fn takes_edits(app: &App, channel: u64, id: u64) {
   app.reply_with(
      Api::Other {
         method: Method::Patch,
         path:   format!("/channels/{channel}/messages/{id}"),
      },
      200,
      &json!({}),
   );
}

/// What each edit sent says.
fn edits(app: &App) -> Vec<String> {
   app.raw_requests()
      .iter()
      .map(|request| {
         assert_eq!(request.method, "PATCH");
         let body: Value = serde_json::from_slice(&request.body).expect("an edit is JSON");
         body["content"].as_str().expect("it has content").to_owned()
      })
      .collect()
}

scenario!(merges_into_the_last_message, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   let first = id(Duration::from_secs(1));
   takes_edits(app, channel, first);
   app.gateway(Event::MessageCreate, &mine(app, channel, first, "one"));

   assert_eq!(app.send("two"), None);
   app.wait_until("the message is edited", |app| {
      !app.raw_requests().is_empty()
   });
   app.setting("useSpace").switch(true);
   assert_eq!(app.send("three"), None);
   app.wait_until("it is edited again", |app| app.raw_requests().len() == 2);

   assert_eq!(edits(app), ["one\ntwo", "one\ntwo three"]);
});

scenario!(sends_on_its_own_after_the_period, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(60.0);
   app.gateway(
      Event::MessageCreate,
      &mine(app, channel, id(Duration::from_secs(120)), "one"),
   );

   assert_eq!(app.send("two").as_deref(), Some("two"));
   assert!(app.raw_requests().is_empty());
});

scenario!(sends_on_its_own_after_someone_else, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   let first = id(Duration::from_secs(2));
   let reply = id(Duration::from_secs(1));
   takes_edits(app, channel, first);
   app.gateway(Event::MessageCreate, &mine(app, channel, first, "one"));
   app.gateway(
      Event::MessageCreate,
      &Message::new(reply).in_channel(channel).saying("hey"),
   );
   assert_eq!(app.send("two").as_deref(), Some("two"));

   app.gateway(
      Event::MessageDelete,
      &Message::new(reply).in_channel(channel),
   );
   assert_eq!(app.send("two"), None);
});

scenario!(leaves_a_message_with_files_alone, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   let first = id(Duration::from_secs(1));
   takes_edits(app, channel, first);
   app.gateway(
      Event::MessageCreate,
      &mine(app, channel, first, "one").file("a.png"),
   );
   assert_eq!(app.send("two").as_deref(), Some("two"));

   app.setting("shouldMergeWithAttachment").switch(true);
   assert_eq!(app.send("two"), None);
});

scenario!(its_own_files_still_go_out, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   let first = id(Duration::from_secs(1));
   takes_edits(app, channel, first);
   app.gateway(Event::MessageCreate, &mine(app, channel, first, "one"));
   let _names = app.upload(&["a.png"]);

   let posted = app
      .post(Draft::new("two").attachment("a.png"))
      .expect("the file is sent");

   assert_eq!(posted.content(), "");
   assert_eq!(posted.attachments(), ["a.png"]);
   assert_eq!(edits(app), ["one\ntwo"]);
});

scenario!(gives_the_text_back_when_the_edit_fails, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   app.gateway(
      Event::MessageCreate,
      &mine(app, channel, id(Duration::from_secs(1)), "one"),
   );

   assert_eq!(app.send("two"), None);
   app.wait_until("the text is back", |app| !app.composed().is_empty());
   assert_eq!(app.composed(), ["two"]);
});

scenario!(copies_the_text_when_its_channel_was_left, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   app.gateway(
      Event::MessageCreate,
      &mine(app, channel, id(Duration::from_secs(1)), "one"),
   );
   let other = app.dm();
   app.before_reply(move || {
      let _other = other.open();
   });

   assert_eq!(app.send("two"), None);
   app.wait_until("the text is back", |app| !app.toasts().is_empty());

   assert_eq!(app.copied(), ["two"]);
   assert_eq!(app.toasts(), ["Unsent message copied to clipboard."]);
   assert!(app.composed().is_empty());
});

scenario!(edits_nothing_as_another_account, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   let first = id(Duration::from_secs(1));
   takes_edits(app, channel, first);
   app.gateway(Event::MessageCreate, &mine(app, channel, first, "one"));
   let (go, wait) = mpsc::channel::<()>();
   app.before_reply(move || {
      let _ = wait.recv_timeout(Duration::from_secs(5));
   });

   assert_eq!(app.send("two"), None);
   assert_eq!(app.send("three"), None);
   app.accounts(77, false);
   go.send(()).expect("the first edit waits");
   app.wait_until("the text is back", |app| !app.toasts().is_empty());

   assert!(!edits(app).contains(&"one\ntwo\nthree".to_owned()));
   assert!(
      app.copied()
         .last()
         .is_some_and(|text| text.ends_with("three"))
   );
   assert!(app.composed().is_empty());
});

scenario!(a_rehearsal_changes_nothing, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   app.gateway(
      Event::MessageCreate,
      &mine(app, channel, id(Duration::from_secs(1)), "one"),
   );

   assert_eq!(app.rehearse("two").as_deref(), Some("two"));
   assert!(app.raw_requests().is_empty());
});

scenario!(gives_everything_back_when_edits_fail, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   app.gateway(
      Event::MessageCreate,
      &mine(app, channel, id(Duration::from_secs(1)), "one"),
   );

   assert_eq!(app.send("two"), None);
   assert_eq!(app.send("three"), None);
   app.wait_until("the texts are back", |app| {
      app.composed().join("\n") == "two\nthree"
   });
});

scenario!(leaves_edits_of_messages_alone, |app| {
   let channel = app.dm().open().id();
   app.setting("timePeriod").number(600.0);
   let first = id(Duration::from_secs(1));
   takes_edits(app, channel, first);
   app.gateway(Event::MessageCreate, &mine(app, channel, first, "one"));

   assert_eq!(app.send("s/one/two/").as_deref(), Some("s/one/two/"));
   assert_eq!(app.send("s/o"), None);
});

scenario!(merges_in_a_group, |app| {
   let user = app.user();
   let channel = app.group_dm(&[user]).open().id();
   app.setting("timePeriod").number(600.0);
   let first = id(Duration::from_secs(1));
   takes_edits(app, channel, first);
   app.gateway(Event::MessageCreate, &mine(app, channel, first, "one"));

   assert_eq!(app.send("two"), None);
});
