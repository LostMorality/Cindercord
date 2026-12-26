use plugin_harness::{
   Api,
   App,
   Event,
   scenario,
};
use serde_json::json;

fn sent(app: &App) -> Vec<String> {
   app.requests()
      .into_iter()
      .map(|request| {
         match request {
            Api::SendMessage { content, .. } => content,
            other => panic!("it asked for {other:?}"),
         }
      })
      .collect()
}

/// Signs in with Nitro of `kind`, 0 for none, and opens a DM.
fn open(app: &App, kind: u8) -> u64 {
   app.gateway_json(
      Event::Ready,
      &json!({ "user": { "id": app.me().to_string(), "premium_type": kind } }).to_string(),
   );
   app.dm().open().id()
}

/// Has Discord take `parts` in `channel`.
fn takes(app: &App, channel: u64, parts: &[&str]) {
   for part in parts {
      app.reply_with(
         Api::SendMessage {
            channel,
            content: (*part).to_owned(),
         },
         200,
         &json!({}),
      );
   }
}

/// Sends `parts` joined and checks they go out as they are.
fn splits(app: &App, channel: u64, parts: &[&str]) {
   takes(app, channel, parts);
   let before = sent(app).len();
   assert_eq!(app.send(&parts.concat()), None);
   app.wait_until("every part is sent", |app| {
      sent(app).len() == before + parts.len()
   });
   assert_eq!(sent(app)[before..], *parts);
}

scenario!(leaves_a_message_that_fits_alone, |app| {
   let _channel = open(app, 0);
   let text = "a".repeat(2000);

   assert_eq!(app.send(&text), Some(text));
   assert!(app.requests().is_empty());
});

scenario!(splits_at_the_last_newline, |app| {
   let channel = open(app, 0);
   app.setting("sendDelay").number(0.5);
   let first = format!("{} b\n", "a".repeat(1500));
   let second = "c d".repeat(300);

   splits(app, channel, &[&first, &second]);
   assert!(app.toasts().is_empty());
});

scenario!(splits_at_a_space_without_newlines, |app| {
   let channel = open(app, 0);
   app.setting("sendDelay").number(0.5);
   let first = format!("{} ", "a".repeat(1900));

   splits(app, channel, &[&first, &"b".repeat(500)]);
});

scenario!(the_mode_picks_the_boundary, |app| {
   let channel = open(app, 0);
   app.setting("sendDelay").number(0.5);
   app.setting("splitMode").pick("spaces");
   let first = format!("{}\n{} ", "a".repeat(1000), "b".repeat(500));
   splits(app, channel, &[&first, &"c".repeat(900)]);

   app.setting("splitMode").pick("characters");
   let first = format!("{} {}", "a".repeat(1000), "b".repeat(999));
   splits(app, channel, &[&first, &"b".repeat(3)]);
});

scenario!(never_cuts_an_emoji, |app| {
   let channel = open(app, 0);
   app.setting("sendDelay").number(0.5);
   let first = "a".repeat(1999);

   splits(app, channel, &[&first, "\u{1f431}b"]);
});

scenario!(nitro_doubles_the_limit, |app| {
   let channel = open(app, 2);
   app.setting("sendDelay").number(0.5);
   let text = "a".repeat(4000);
   assert_eq!(app.send(&text), Some(text.clone()));

   splits(app, channel, &[&text, "b"]);
});

scenario!(gives_back_what_was_not_sent, |app| {
   let channel = open(app, 0);
   app.setting("sendDelay").number(0.5);
   let (first, second) = ("a".repeat(2000), "b".repeat(10));
   takes(app, channel, &[&first]);

   assert_eq!(app.send(&format!("{first}{second}")), None);
   app.wait_until("it says so", |app| !app.toasts().is_empty());

   assert_eq!(app.toasts(), ["Only 1/2 message parts were sent."]);
   assert_eq!(app.composed(), [second]);
});

scenario!(a_rehearsal_sends_nothing, |app| {
   let _channel = open(app, 0);
   let text = "a".repeat(3000);

   assert_eq!(app.rehearse(&text), Some(text));
   assert!(app.requests().is_empty());
});

scenario!(waits_only_as_long_as_it_may, |app| {
   let channel = open(app, 0);
   let first = "a".repeat(2000);
   let text = format!("{first}b");
   for (error, tries) in [
      (json!({ "retry_after": 0.01 }), 5),
      (json!({ "retry_after": 600 }), 1),
      (json!({ "code": 20016, "retry_after": 0.01 }), 1),
   ] {
      let (before, toasts) = (sent(app).len(), app.toasts().len());
      app.reply_with(
         Api::SendMessage {
            channel,
            content: first.clone(),
         },
         429,
         &error,
      );

      assert_eq!(app.send(&text), None);
      app.wait_until("it gives up", |app| app.toasts().len() > toasts);

      assert_eq!(sent(app)[before..], vec![first.clone(); tries], "{error}");
      assert_eq!(app.composed().last(), Some(&text));
   }
});

scenario!(stops_when_the_account_changes, |app| {
   let channel = open(app, 0);
   let first = "a".repeat(2000);
   takes(app, channel, &[&first, "b"]);

   assert_eq!(app.send(&format!("{first}b")), None);
   app.accounts(77, false);
   app.wait_until("it says so", |app| !app.toasts().is_empty());

   assert!(!sent(app).contains(&"b".to_owned()));
   // The message box on screen is another account's.
   assert!(app.composed().is_empty());
   assert!(app.copied().last().is_some_and(|text| text.ends_with('b')));
});

scenario!(does_not_try_again_as_another_account, |app| {
   let channel = open(app, 0);
   let first = "a".repeat(2000);
   let text = format!("{first}b");
   app.reply_with(
      Api::SendMessage {
         channel,
         content: first.clone(),
      },
      429,
      &json!({ "retry_after": 1 }),
   );

   assert_eq!(app.send(&text), None);
   app.wait_until("the first part is refused", |app| !sent(app).is_empty());
   app.accounts(77, false);
   app.wait_until("it gives up", |app| !app.toasts().is_empty());

   assert_eq!(sent(app), [first]);
   assert_eq!(app.copied(), [text]);
   assert!(app.composed().is_empty());
});

scenario!(texts_go_out_one_after_another, |app| {
   let channel = open(app, 0);
   app.setting("sendDelay").number(0.5);
   let (first, second) = ("a".repeat(2000), "c".repeat(2000));
   let parts = [&*first, "b", &*second, "d"];
   takes(app, channel, &parts);

   assert_eq!(app.send(&format!("{first}b")), None);
   assert_eq!(app.send(&format!("{second}d")), None);
   app.wait_until("both are sent", |app| sent(app).len() == 4);

   assert_eq!(sent(app), parts);
   assert!(app.toasts().is_empty());
});

scenario!(leaves_a_message_with_files_alone, |app| {
   let _channel = open(app, 0);
   let text = "a".repeat(3000);
   let _names = app.upload(&["a.png"]);

   assert_eq!(app.send(&text), Some(text));
   assert!(app.requests().is_empty());
});
