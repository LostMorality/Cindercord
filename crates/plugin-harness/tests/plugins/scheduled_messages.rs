use std::time::Duration;

use phoenix_runtime::{
   Decoration,
   MountSlot,
};
use plugin_harness::{
   Api,
   App,
   Channel,
   Draft,
   Method,
   Surface,
   scenario,
};
use serde_json::json;

const ON: &str = "Schedule Mode ON (click to disable, right-click for list)";
const OFF: &str = "Schedule Mode OFF (click to enable, right-click for list)";

fn press(app: &App, label: &str) {
   let page = app.page();
   let index = page
      .buttons()
      .iter()
      .position(|shown| *shown == label)
      .unwrap_or_else(|| panic!("no {label:?} in {:?}", page.buttons()));
   page.press(index);
}

/// Has the user send `text` with schedule mode on.
fn ask(app: &App, text: &str) {
   app.button(MountSlot::ComposerActions).press();
   assert_eq!(app.button(MountSlot::ComposerActions).label(), ON);
   assert_eq!(app.send(text), None);
   app.elapse(Duration::from_millis(100));
   assert_eq!(app.button(MountSlot::ComposerActions).label(), OFF);
   assert_eq!(app.page().title(), "Schedule Message");
}

fn list(app: &App) {
   app.composer_event(
      "button-context",
      &json!({ "mouse": "right", "place": "composer" }),
   );
   assert_eq!(app.page().title(), "Scheduled Messages");
}

fn holds(app: &App, channel: Channel, text: &str) {
   app.hold_draft(json!({ "channel": channel.id().to_string(), "text": text, "editing": false }));
}

fn set(text: &str) -> (String, serde_json::Value) {
   ("set-draft".to_owned(), json!({ "text": text }))
}

fn chat(app: &App) -> Channel {
   let person = app.user();
   person.display_name("Somebody");
   app.dm_with(person).open()
}

scenario!(
   sends_as_usual_while_off,
   offers = Surface::Composer,
   |app| {
      let _channel = chat(app);
      assert_eq!(app.button(MountSlot::ComposerActions).label(), OFF);
      assert_eq!(app.send("hello").as_deref(), Some("hello"));
   }
);

scenario!(
   schedules_after_a_delay_and_lists_it,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app);
      // Discord empties the box before the plugin is asked.
      holds(app, channel, "");
      ask(app, "see you later");
      assert_eq!(app.composer_calls(), [set("see you later")]);
      holds(app, channel, "see you later");
      assert!(app.page().texts().contains(&"Somebody"));
      press(app, "Schedule");
      assert_eq!(app.toasts(), ["Message scheduled!"]);
      assert_eq!(app.composer_calls(), [set("")]);
      let phantom = app.added().expect("it shows in the chat");
      assert_eq!(phantom.content(), "see you later");
      let id = phantom.id().expect("an id");
      let timer = &app.decorations(Decoration::MessageContentMarkup, id)[0];
      let text = timer.text();
      assert!(text.starts_with("Scheduled for <t:"));
      assert!(text.ends_with("(5m remaining)") || text.ends_with("(4m remaining)"));
      assert_eq!(timer.pieces[0].icons.len(), 1);
      let chip = timer.detail.chip.expect("a small box");
      assert_eq!((chip.text, chip.icon, chip.gap, chip.padding, chip.above), (12, 14, 6, [4, 8], 4));
      let row = &app.decorations(Decoration::MessageRow, id)[0];
      assert_eq!(row.detail.opacity, Some([50, 70]));
      assert!(app.decorations(Decoration::MessageRow, id + 1).is_empty());

      // Reactions on it stay here and are drawn on it.
      assert!(!app.reacts(channel, id, "%F0%9F%91%8D", true));
      app.elapse(Duration::from_millis(400));
      let again = app.added().expect("it shows anew");
      assert_eq!(again.reactions(), [("\u{1F44D}".to_owned(), 1)]);
      let id = again.id().expect("an id");
      assert!(!app.reacts(channel, id, "%F0%9F%91%8D", false));
      app.elapse(Duration::from_millis(400));
      assert!(app.added().expect("it shows anew").reactions().is_empty());
      assert!(app.reacts(channel, 5, "%F0%9F%91%8D", true));
      assert!(app.requests().is_empty());

      list(app);
      assert!(app.page().texts().contains(&"see you later"));
      press(app, "Delete");
      assert_eq!(
         app.toasts().last().map(String::as_str),
         Some("Scheduled message removed")
      );
      assert!(app.page().texts().contains(&"No scheduled messages"));
      assert!(!app.page().buttons().contains(&"Clear All"));
   }
);

scenario!(
   says_what_is_wrong_with_the_time,
   offers = Surface::Composer,
   |app| {
      let _channel = chat(app);
      ask(app, "soon");
      app.page().type_text(0, "0");
      press(app, "Schedule");
      assert!(
         app.page()
            .texts()
            .contains(&"Please enter a valid delay (minimum 1 minute)")
      );
      press(app, "Specific Time");
      app.page().type_text(0, "01/01/2020, 1:00 PM");
      press(app, "Schedule");
      assert!(
         app.page()
            .texts()
            .contains(&"Please select a future date and time")
      );
      app.page().type_text(0, "01/01/2090, 1:00 PM");
      press(app, "Schedule");
      assert_eq!(app.toasts(), ["Message scheduled!"]);
   }
);

scenario!(
   a_date_is_picked_from_the_month,
   offers = Surface::Composer,
   |app| {
      let _channel = chat(app);
      ask(app, "later");
      press(app, "Specific Time");
      assert!(app.page().texts().contains(&"yyyy"));
      // A key at a time, as a person types.
      for text in [" 0", " 01", " 013", " 0131", " 01312", " 013120", " 0131209", " 01312090"] {
         app.page().type_text(0, text);
      }
      for part in ["01", "31", "2090", "--"] {
         assert!(app.page().texts().contains(&part), "{part}");
      }
      // The button after the six parts.
      app.page().press_box(6);
      assert!(app.page().texts().contains(&"January 2090"));
      // After the two buttons of the month, which starts on a Sunday.
      app.page().press_box(10);
      let picked = app.page().texts()[..15].join("");
      assert!(picked.contains("01/02/2090"), "{picked}");
      press(app, "Schedule");
      assert_eq!(app.toasts(), ["Message scheduled!"]);
   }
);

scenario!(
   holds_to_the_most_per_minute,
   offers = Surface::Composer,
   |app| {
      app.setting("maxMessagesPerMinute").number(1.0);
      let _channel = chat(app);
      for _ in 0..2 {
         ask(app, "again");
         press(app, "Specific Time");
         app.page().type_text(0, "2090-01-01 13:00");
         press(app, "Schedule");
      }
      assert_eq!(app.toasts(), ["Message scheduled!"]);
      assert!(
         app.page()
            .texts()
            .contains(&"Maximum of 1 messages per channel per minute reached")
      );
   }
);

scenario!(
   sends_what_is_due_for_this_account_only,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"42","channelId":"77","content":"theirs","scheduledTime":1,"createdAt":1},
         {"id":"2","account":"1","channelId":"77","content":"mine","scheduledTime":2,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.offers(Surface::Composer);
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(
         *app.requests().last().expect("one is due"),
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         }
      );
      // Nothing is signed in here yet, so it waits and is tried again.
      assert!(app.toasts().is_empty());
      list(app);
      assert!(app.page().texts().contains(&"mine"));
      assert!(!app.page().texts().contains(&"theirs"));

      app.reply(
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         },
         200,
      );
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.toasts(), ["Scheduled message sent to Unknown"]);
      list(app);
      assert!(app.page().texts().contains(&"No scheduled messages"));
      let sent = app.requests().len();
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.requests().len(), sent);
   }
);

scenario!(
   reactions_do_not_hold_up_the_next_message,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"first","scheduledTime":2,"createdAt":1,
          "reactions":[{"name":"x","count":1}]},
         {"id":"2","account":"1","channelId":"77","content":"second","scheduledTime":3,"createdAt":1}
      ]}"#
   ),
   |app| {
      for (content, id) in [("first", "501"), ("second", "502")] {
         let request = Api::SendMessage {
            channel: 77,
            content: content.to_owned(),
         };
         app.reply_with(request, 200, &json!({ "id": id }));
      }
      app.reply(
         Api::Other {
            method: Method::Put,
            path:   "/channels/77/messages/501/reactions/%78/@me".to_owned(),
         },
         404,
      );
      app.restart();
      // The reaction is tried for 15 seconds.
      app.elapse(Duration::from_secs(4));
      assert_eq!(app.toasts(), ["Scheduled message sent to Unknown"; 2]);
      let requests = app.raw_requests();
      assert!(
         requests
            .iter()
            .any(|request| request.url.contains("/501/reactions/%78"))
      );
   }
);

scenario!(
   canceling_leaves_the_text_in_the_box,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app);
      holds(app, channel, "");
      ask(app, "say \"hi\"\nlater");
      press(app, "Cancel");
      assert_eq!(app.composer_calls(), [set("say \"hi\"\nlater")]);
      assert!(app.toasts().is_empty() && app.requests().is_empty());
      assert_eq!(app.send("now").as_deref(), Some("now"));
   }
);

scenario!(
   never_writes_over_what_was_typed_since,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app);
      holds(app, channel, "something new");
      ask(app, "old words");
      assert!(app.composer_calls().is_empty());
   }
);

scenario!(
   holds_back_a_message_with_files,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app);
      holds(app, channel, "");
      app.button(MountSlot::ComposerActions).press();
      assert!(app.post(Draft::new("look").attachment("a.txt")).is_none());
      app.elapse(Duration::from_millis(100));
      assert_eq!(app.toasts(), ["Failed to schedule message"]);
      assert_eq!(app.composer_calls(), [set("look")]);
      assert_eq!(app.button(MountSlot::ComposerActions).label(), ON);
      assert!(app.requests().is_empty());
   }
);

scenario!(
   leaves_voice_messages_forwards_and_polls_alone,
   offers = Surface::Composer,
   |app| {
      let _channel = chat(app);
      app.button(MountSlot::ComposerActions).press();
      for body in [
         json!({ "flags": 8192, "attachments": [{ "id": "0" }] }),
         json!({ "message_reference": { "type": 1, "message_id": "2" } }),
         json!({ "poll": {} }),
      ] {
         let sending = phoenix_runtime::sending::Sending::new(&body);
         assert_eq!(app.send("note").as_deref(), Some("note"), "{body}");
         drop(sending);
      }
      assert!(app.toasts().is_empty());
      assert_eq!(app.button(MountSlot::ComposerActions).label(), ON);
   }
);

scenario!(
   shows_what_waits_when_its_chat_opens,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"later","scheduledTime":4102444800000,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.offers(Surface::Window);
      app.restart();
      assert!(app.added().is_none());
      let _channel = app.dm_at(77, app.user()).open();
      app.elapse(Duration::from_millis(900));
      let phantom = app.added().expect("it shows in the chat");
      assert_eq!(phantom.content(), "later");
      let id = phantom.id().expect("an id");
      assert!(
         app.decorations(Decoration::MessageContentMarkup, id)[0]
            .text()
            .starts_with("Scheduled for <t:4102444800:S> (")
      );
      assert!(app.requests().is_empty());
   }
);

scenario!(
   clears_what_waits,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"mine","scheduledTime":4102444800000,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.offers(Surface::Composer);
      app.restart();
      list(app);
      press(app, "Clear All");
      assert_eq!(app.toasts(), ["All scheduled messages cleared"]);
      assert!(app.page().texts().contains(&"No scheduled messages"));
   }
);

scenario!(
   a_refused_message_is_not_tried_again,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"mine","scheduledTime":2,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.reply(
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         },
         403,
      );
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.toasts(), ["Failed to send scheduled message"]);
      let tries = app.requests().len();
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.requests().len(), tries);
   }
);

scenario!(
   one_that_may_have_gone_out_stays_listed_and_is_not_sent_again,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"mine","scheduledTime":2,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.offers(Surface::Composer);
      app.reply(
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         },
         500,
      );
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.toasts(), ["Failed to send scheduled message"]);
      let tries = app.requests().len();
      app.reply(
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         },
         200,
      );
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.requests().len(), tries);
      list(app);
      assert!(app.page().texts().contains(&"mine"));
      press(app, "Delete");
      assert!(app.page().texts().contains(&"No scheduled messages"));
   }
);

scenario!(
   one_that_was_going_out_at_a_crash_is_not_sent_again,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"mine","scheduledTime":2,"createdAt":1,"sending":true}
      ]}"#
   ),
   |app| {
      app.offers(Surface::Composer);
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert!(app.requests().is_empty());
      list(app);
      assert!(app.page().texts().contains(&"mine"));
   }
);

scenario!(
   one_discord_was_too_busy_for_is_tried_again,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"mine","scheduledTime":2,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.offers(Surface::Composer);
      app.reply(
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         },
         429,
      );
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert!(app.toasts().is_empty());
      list(app);
      assert!(app.page().texts().contains(&"mine"));
      app.reply(
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         },
         200,
      );
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.toasts(), ["Scheduled message sent to Unknown"]);
   }
);

scenario!(
   says_so_when_the_queue_cannot_be_saved,
   storage = Some("not JSON"),
   |app| {
      app.offers(Surface::Composer);
      app.restart();
      let channel = chat(app);
      holds(app, channel, "");
      ask(app, "see you later");
      assert_eq!(app.composer_calls(), [set("see you later")]);
      holds(app, channel, "see you later");
      press(app, "Schedule");
      assert!(app.page().texts().contains(&"Failed to schedule message"));
      assert!(app.toasts().is_empty() && app.composer_calls().is_empty());
      assert!(app.added().is_none());
   }
);

scenario!(
   scheduling_leaves_a_newer_draft_alone,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app);
      holds(app, channel, "");
      ask(app, "old words");
      assert_eq!(app.composer_calls(), [set("old words")]);
      holds(app, channel, "something new");
      press(app, "Schedule");
      assert_eq!(app.toasts(), ["Message scheduled!"]);
      assert!(app.composer_calls().is_empty());
   }
);

scenario!(holds_back_what_the_client_cannot_describe, |app| {
   let _channel = chat(app);
   app.button(MountSlot::ComposerActions).press();
   assert_eq!(app.send("look"), None);
   app.elapse(Duration::from_millis(100));
   assert_eq!(app.toasts(), ["Failed to schedule message"]);
   assert_eq!(app.button(MountSlot::ComposerActions).label(), ON);
});

scenario!(
   a_dialog_schedules_nothing_for_another_account,
   offers = Surface::Composer,
   |app| {
      let _channel = chat(app);
      ask(app, "for me alone");
      app.accounts(42, false);
      press(app, "Schedule");
      assert!(app.toasts().is_empty() && app.added().is_none());
      list(app);
      assert!(app.page().texts().contains(&"No scheduled messages"));
      app.accounts(app.me(), false);
      list(app);
      assert!(app.page().texts().contains(&"No scheduled messages"));
   }
);

fn message(channel: u64, content: &str) -> Api {
   Api::SendMessage {
      channel,
      content: content.to_owned(),
   }
}

scenario!(
   a_limited_chat_waits_as_long_as_discord_asks,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"first","scheduledTime":2,"createdAt":1},
         {"id":"2","account":"1","channelId":"77","content":"second","scheduledTime":3,"createdAt":1},
         {"id":"3","account":"1","channelId":"78","content":"elsewhere","scheduledTime":4,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.setting("checkIntervalSeconds").number(5.0);
      app.reply_with(
         message(77, "first"),
         429,
         &json!({ "retry_after": 60.0, "global": false }),
      );
      app.reply(message(78, "elsewhere"), 200);
      app.restart();
      app.elapse(Duration::from_millis(300));
      let sent = app.requests().len();
      assert!(
         app.requests()
            .ends_with(&[message(77, "first"), message(78, "elsewhere")])
      );
      app.elapse(Duration::from_millis(5_500));
      assert_eq!(app.requests().len(), sent);
   }
);

scenario!(
   a_limit_on_the_account_holds_every_chat_until_it_ends,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"first","scheduledTime":2,"createdAt":1},
         {"id":"2","account":"1","channelId":"78","content":"elsewhere","scheduledTime":3,"createdAt":1}
      ]}"#
   ),
   |app| {
      app.setting("checkIntervalSeconds").number(5.0);
      app.reply_with(
         message(77, "first"),
         429,
         &json!({ "retry_after": 1.5, "global": true }),
      );
      app.reply(message(78, "elsewhere"), 200);
      app.restart();
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.requests().last(), Some(&message(77, "first")));
      assert!(app.toasts().is_empty());
      app.reply(message(77, "first"), 200);
      app.elapse(Duration::from_millis(5_500));
      assert!(
         app.requests()
            .ends_with(&[message(77, "first"), message(78, "elsewhere")])
      );
      assert_eq!(app.toasts().len(), 2);
   }
);

scenario!(
   the_toolbox_opens_the_list,
   offers = Surface::Composer,
   |app| {
      assert_eq!(app.toolbox()[0]["label"], "View Scheduled Messages");
      app.press_toolbox("view");
      assert_eq!(app.page().title(), "Scheduled Messages");
   }
);

/// The start of a PNG, 7 by 5 pixels.
const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x07\0\0\0\x05\x08\x06\0\0\0";

/// Has the user send files with schedule mode on.
fn ask_with_files(app: &App) {
   app.attach(&[("a.png", PICTURE), ("b.txt", b"words")]);
   app.button(MountSlot::ComposerActions).press();
   let draft = Draft::new("").attachment("a.png").attachment("b.txt");
   assert!(app.post(draft).is_none());
   app.elapse(Duration::from_millis(100));
   assert_eq!(app.toasts(), Vec::<String>::new());
   assert_eq!(app.page().title(), "Schedule Message");
}

scenario!(
   a_message_with_files_waits_with_them,
   offers = Surface::Composer,
   |app| {
      let _channel = chat(app);
      ask_with_files(app);
      press(app, "Schedule");
      app.wait_until("it is saved", |app| app.toasts() == ["Message scheduled!"]);
      let phantom = app.added().expect("it shows in the chat");
      assert_eq!(phantom.files(), ["a.png", "b.txt"]);
      assert!(app.staged_files().is_empty(), "they went back in the box");
   }
);

scenario!(
   canceling_puts_the_files_back,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app).id();
      ask_with_files(app);
      press(app, "Cancel");
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.staged_files(), [
         (channel, "a.png".to_owned(), PICTURE.to_vec()),
         (channel, "b.txt".to_owned(), b"words".to_vec()),
      ]);
   }
);

scenario!(
   files_of_one_name_keep_what_each_holds,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app).id();
      app.attach(&[("a.txt", b"one"), ("a.txt", b"two")]);
      app.button(MountSlot::ComposerActions).press();
      let draft = Draft::new("").attachment("a.txt").attachment("a.txt");
      assert!(app.post(draft).is_none());
      app.elapse(Duration::from_millis(100));
      press(app, "Cancel");
      app.elapse(Duration::from_millis(300));
      assert_eq!(app.staged_files(), [
         (channel, "a.txt".to_owned(), b"one".to_vec()),
         (channel, "a.txt".to_owned(), b"two".to_vec()),
      ]);
   }
);

scenario!(
   a_file_that_is_not_here_is_not_scheduled,
   offers = Surface::Composer,
   |app| {
      let channel = chat(app);
      holds(app, channel, "");
      app.attach(&[("a.png", PICTURE)]);
      app.button(MountSlot::ComposerActions).press();
      let draft = Draft::new("look").attachment("a.png").attachment("image.png");
      assert!(app.post(draft).is_none());
      app.elapse(Duration::from_millis(100));
      assert_eq!(app.toasts(), ["Failed to schedule message"]);
      assert_eq!(app.composer_calls().last(), Some(&set("look")));
   }
);

scenario!(
   uploads_its_files_when_it_is_due,
   storage = Some(
      r#"{"ScheduledMessages_queue": [
         {"id":"1","account":"1","channelId":"77","content":"mine","scheduledTime":2,"createdAt":1,
          "attachments":[{"filename":"none.txt","type":"text/plain","size":0},
                         {"filename":"lost.txt","type":"text/plain","size":9}]}
      ]}"#
   ),
   |app| {
      let place = "https://discord-attachments-uploads-prd.storage.googleapis.com/a";
      app.reply_with(
         Api::Other {
            method: Method::Post,
            path:   "/channels/77/attachments".to_owned(),
         },
         200,
         &json!({"attachments": [{"upload_url": place, "upload_filename": "up/none.txt"}]}),
      );
      app.web(place, 200, &"");
      app.reply(
         Api::SendMessage {
            channel: 77,
            content: "mine".to_owned(),
         },
         200,
      );
      app.restart();
      app.wait_until("it is sent", |app| !app.toasts().is_empty());
      assert_eq!(app.toasts(), ["Scheduled message sent to Unknown"]);
      let requests = app.raw_requests();
      let put = requests
         .iter()
         .find(|request| request.method == "PUT")
         .expect("the file is uploaded");
      assert_eq!(put.url, place);
      let message = requests
         .iter()
         .filter(|request| request.url.ends_with("/messages"))
         .next_back()
         .expect("a message");
      let mut message =
         serde_json::from_slice::<serde_json::Value>(&message.body).expect("JSON");
      message["nonce"].take();
      assert_eq!(
         message,
         json!({
            "content": "mine",
            "nonce": null,
            "channel_id": "77",
            "sticker_ids": [],
            "type": 0,
            "attachments": [
               {"id": "0", "filename": "none.txt", "uploaded_filename": "up/none.txt"}
            ],
         })
      );
   }
);
