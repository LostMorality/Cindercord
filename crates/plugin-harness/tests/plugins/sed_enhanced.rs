use std::{
   sync::mpsc,
   time::Duration,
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

fn mine(app: &App, channel: u64, id: u64, text: &str) -> Message {
   Message::new(id)
      .in_channel(channel)
      .by(app.me())
      .saying(text)
}

fn said(app: &App, channel: u64, id: u64, text: &str) {
   app.gateway(Event::MessageCreate, &mine(app, channel, id, text));
}

/// The method, path and JSON body of each request sent.
fn sent(app: &App) -> Vec<(String, String, Value)> {
   app.raw_requests()
      .into_iter()
      .map(|request| {
         (
            request.method,
            request.url,
            serde_json::from_slice(&request.body).unwrap_or_default(),
         )
      })
      .collect()
}

/// Sends `sed`, which must not go out, and returns what message 100 becomes.
fn edits(app: &App, channel: u64, sed: &str) -> Option<String> {
   let before = app.raw_requests().len();
   assert_eq!(app.send(sed), None, "{sed} went out");
   // Its own work ends before a later message is taken in.
   said(app, channel, 50, "older");
   app.raw_requests().get(before..)?.first().map(|request| {
      let body: Value = serde_json::from_slice(&request.body).expect("an edit is JSON");
      body["content"].as_str().expect("it has content").to_owned()
   })
}

fn patch(channel: u64, id: u64) -> Api {
   Api::Other {
      method: Method::Patch,
      path:   format!("/channels/{channel}/messages/{id}"),
   }
}

scenario!(edits_the_last_message, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 100), 200, &json!({}));
   said(app, channel, 90, "a cat");
   said(app, channel, 100, "a cat and a cat");
   app.gateway(
      Event::MessageCreate,
      &Message::new(110).in_channel(channel).saying("another cat"),
   );

   assert_eq!(app.send("s/cat/dog/"), None);
   app.wait_until("the message is edited", |app| !app.requests().is_empty());

   let requests = sent(app);
   assert_eq!(requests.len(), 1);
   let (method, path, body) = &requests[0];
   assert_eq!(method, "PATCH");
   assert!(
      path.ends_with(&format!("/channels/{channel}/messages/100")),
      "{path}"
   );
   assert_eq!(*body, json!({ "content": "a dog and a cat" }));
});

scenario!(takes_flags_and_groups, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 100), 200, &json!({}));
   let again = || said(app, channel, 100, "a.c abc ABC");
   for (sed, becomes) in [
      ("s/a.c/x/", Some("x abc ABC")),
      ("s/a.c/x/g", Some("x abc ABC")),
      ("s|a.c|x|rg", Some("x x ABC")),
      ("s/a(.)c/$1/rgi", Some(". b B")),
      ("s/a.c/x/rgy", Some("x abc ABC")),
      ("s#abc##", Some("a.c  ABC")),
      ("s/[/x/r", None),
      ("s/abc/x/rgg", None),
      ("s/none/x/", None),
   ] {
      again();
      assert_eq!(edits(app, channel, sed).as_deref(), becomes, "{sed}");
   }
   again();
   app.setting("regexByDefault").switch(true);
   assert_eq!(edits(app, channel, "s/a.c/x/g").as_deref(), Some("x x ABC"));
   again();
   assert_eq!(
      edits(app, channel, "s/a.c/x/gr").as_deref(),
      Some("x abc ABC")
   );
});

scenario!(deletes_a_message_left_empty, |app| {
   let channel = app.dm().open().id();
   app.reply(
      Api::DeleteMessage {
         channel,
         message: 100,
      },
      204,
   );
   said(app, channel, 100, "typo");

   assert_eq!(app.send("s/typo//"), None);
   app.wait_until("the message is deleted", |app| !app.requests().is_empty());

   assert_eq!(app.requests(), [Api::DeleteMessage {
      channel,
      message: 100,
   }]);
});

scenario!(passes_over_deleted_messages, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 90), 200, &json!({}));
   app.cache_message(&mine(app, channel, 90, "a cat"));
   said(app, channel, 100, "a cat");
   app.gateway(Event::MessageDelete, &mine(app, channel, 100, "a cat"));

   assert_eq!(app.send("s/cat/dog/"), None);
   app.wait_until("a message is edited", |app| !app.requests().is_empty());

   assert_eq!(app.requests(), [patch(channel, 90)]);
});

scenario!(other_messages_go_out, |app| {
   let channel = app.dm().open().id();
   said(app, channel, 100, "a cat");

   for text in ["hello", "s/one", "yes/no/maybe", "see s/a/b/"] {
      assert_eq!(app.send(text).as_deref(), Some(text));
   }
   assert!(app.requests().is_empty());
});

scenario!(a_rehearsal_edits_nothing, |app| {
   let channel = app.dm().open().id();
   said(app, channel, 100, "a cat");

   assert_eq!(app.rehearse("s/cat/dog/"), None);
   assert!(app.requests().is_empty());
});

scenario!(files_go_out_without_the_text, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 100), 200, &json!({}));
   said(app, channel, 100, "a cat");
   let _names = app.upload(&["a.png"]);

   let posted = app
      .post(Draft::new("s/cat/dog/").attachment("a.png"))
      .expect("the file is sent");

   assert_eq!(posted.content(), "");
   assert_eq!(posted.attachments(), ["a.png"]);
   assert_eq!(app.requests(), [patch(channel, 100)]);
});

scenario!(edits_build_on_each_other, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 100), 200, &json!({}));
   said(app, channel, 100, "a cat");

   // Discord tells of neither edit.
   assert_eq!(edits(app, channel, "s/cat/dog/").as_deref(), Some("a dog"));
   assert_eq!(edits(app, channel, "s/a/the/").as_deref(), Some("the dog"));
});

scenario!(files_taken_off_again_do_not_send_it, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 100), 200, &json!({}));
   said(app, channel, 100, "a cat");
   let _names = app.upload(&["a.png"]);

   assert!(app.post(Draft::new("s/cat/dog/")).is_none());
   app.wait_until("the message is edited", |app| !app.requests().is_empty());
   assert_eq!(app.requests(), [patch(channel, 100)]);
});

scenario!(a_message_that_never_went_out_leaves_the_next_alone, |app| {
   let channel = app.dm().open().id();
   said(app, channel, 100, "a cat");
   let _names = app.upload(&["a.png"]);
   assert_eq!(app.send("s/cat/dog/").as_deref(), Some("s/cat/dog/"));

   let posted = app
      .post(Draft::new("look").attachment("b.png"))
      .expect("the file is sent");

   assert_eq!(posted.content(), "look");
   assert!(app.requests().is_empty());
});

scenario!(edits_text_that_is_not_ascii, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 100), 200, &json!({}));
   for (sed, becomes) in [
      ("s/\u{e9}/\u{65e5}/", "\u{65e5}\u{e9}\u{1f431}a"),
      ("s/\u{e9}/e/rgy", "ee\u{1f431}a"),
      ("s/\u{1f431}/cat/", "\u{e9}\u{e9}cata"),
   ] {
      said(app, channel, 100, "\u{e9}\u{e9}\u{1f431}a");
      assert_eq!(edits(app, channel, sed).as_deref(), Some(becomes), "{sed}");
   }
});

scenario!(edits_nothing_as_another_account, |app| {
   let channel = app.dm().open().id();
   app.reply_with(patch(channel, 100), 200, &json!({}));
   said(app, channel, 100, "a cat");
   let (go, wait) = mpsc::channel::<()>();
   let (begun, started) = mpsc::channel::<()>();
   app.before_reply(move || {
      let _ = begun.send(());
      let _ = wait.recv_timeout(Duration::from_secs(5));
   });

   assert_eq!(app.send("s/cat/dog/"), None);
   started
      .recv_timeout(Duration::from_secs(5))
      .expect("the first edit is sent");
   assert_eq!(app.send("s/dog/cow/"), None);
   app.accounts(77, false);
   go.send(()).expect("the first edit waits");
   said(app, channel, 50, "older");

   assert_eq!(app.requests(), [patch(channel, 100)]);
});
