use std::{
   thread,
   time::Duration,
};

use phoenix_runtime::Chosen;
use plugin_harness::{
   App,
   Channel,
   Draft,
   Event,
   Host,
   Message,
   Surface,
   scenario,
};
use serde_json::json;

/// Marks the ids of what plugins hold.
const HELD: u64 = 1 << 63;
/// The plugin's shortcuts, which are the first things it holds.
const REPLY_UP: u64 = HELD | 1;
const REPLY_DOWN: u64 = HELD | 2;
const EDIT_UP: u64 = HELD | 3;

/// Messages 900 to 902 of someone else and 903 of the account's own.
fn chat(app: &App) -> Channel {
   let channel = app.dm().open();
   for (id, author) in [(900, 77), (901, 77), (902, 78), (903, app.me())] {
      let message = Message::new(id).by(author).in_channel(channel.id());
      app.gateway(Event::MessageCreate, &message);
   }
   channel
}

fn press(app: &App, shortcut: u64) {
   phoenix_runtime::wasm_button_pressed(shortcut);
   // The press runs apart from the runtime's own count of what is running.
   thread::sleep(Duration::from_millis(200));
   app.elapse(Duration::from_millis(200));
}

/// Whether sending a reply to `message` still pings. With pings off, only the
/// reply the keys opened doesn't.
fn pings(app: &App, message: u64) -> bool {
   app.post(Draft::new("hi").replying_to(message))
      .expect("the reply is sent")
      .pings_reply()
}

scenario!(
   the_keys_go_through_the_messages,
   storage = None,
   settings = &[("shouldMention", Chosen::Text("0".to_owned()))],
   |app| {
      chat(app);
      press(app, REPLY_UP);
      assert!(
         pings(app, 902),
         "a reply the keys didn't open lost its ping"
      );
      assert!(!pings(app, 903), "the first press is the newest message");

      // Sending closed that reply, so the keys start at the newest again.
      for _ in 0..3 {
         press(app, REPLY_UP);
      }
      assert!(!pings(app, 901));
      for shortcut in [REPLY_UP, REPLY_UP, REPLY_UP, REPLY_DOWN] {
         press(app, shortcut);
      }
      assert!(!pings(app, 902));
   }
);

scenario!(
   deleted_messages_are_passed_over,
   storage = None,
   settings = &[("shouldMention", Chosen::Text("0".to_owned()))],
   |app| {
      let channel = chat(app);
      app.gateway_json(
         Event::MessageDelete,
         &format!(r#"{{"id":"903","channel_id":"{}"}}"#, channel.id()),
      );
      press(app, REPLY_UP);
      assert!(!pings(app, 902));
      assert!(pings(app, 903));
   }
);

scenario!(
   editing_opens_no_reply,
   storage = None,
   settings = &[("shouldMention", Chosen::Text("0".to_owned()))],
   |app| {
      chat(app);
      press(app, EDIT_UP);
      assert!(pings(app, 903));
   }
);

scenario!(replies_ping_unless_that_is_off, |app| {
   chat(app);
   press(app, REPLY_UP);
   assert!(pings(app, 903));
   app.setting("shouldMention").pick("1");
   press(app, REPLY_UP);
   assert!(pings(app, 903));
});

scenario!(
   cached_messages_are_known_from_the_start,
   storage = None,
   settings = &[("shouldMention", Chosen::Text("0".to_owned()))],
   |app| {
      let channel = app.dm().open();
      for id in [900, 901] {
         app.cache_message(&Message::new(id).by(77).in_channel(channel.id()));
      }
      app.restart();
      // The new start's shortcuts come after the old one's, Ctrl+Up first.
      let opened = (REPLY_UP + 4..HELD + 40).any(|shortcut| {
         press(app, shortcut);
         !pings(app, 901)
      });
      assert!(opened, "the newest cached message was not opened");
   }
);

scenario!(
   messages_with_a_blocked_word_are_passed_over,
   storage = None,
   settings = &[("shouldMention", Chosen::Text("0".to_owned()))],
   |app| {
      let channel = app.dm().open();
      for (id, content) in [(900, "fine"), (901, "a Spoiler here")] {
         let message = Message::new(id).by(77).in_channel(channel.id()).saying(content);
         app.gateway(Event::MessageCreate, &message);
      }
      let words = json!({ "sources": ["\\bspoiler\\b"], "ignoreCase": true, "unicode": false });
      // BlockKeywords alone hides nothing from the keys, as in the original.
      app.offer_shared("block-keywords", "blocked", true, &words);
      press(app, REPLY_UP);
      assert!(!pings(app, 901));
      app.offer_shared("no-blocked-messages", "applyToIgnored", true, &json!(true));
      press(app, REPLY_UP);
      assert!(pings(app, 901));
      assert!(!pings(app, 900));
      app.offer_shared("block-keywords", "blocked", false, &words);
      press(app, REPLY_UP);
      assert!(!pings(app, 901));
   }
);

scenario!(a_message_near_the_edge_is_jumped_to, |app| {
   if matches!(app.host(), Host::Macos) {
      return;
   }
   let channel = chat(app);
   app.place_message(903, Some((300.0, 340.0)));
   press(app, REPLY_UP);
   assert!(app.opened().is_empty());
   app.place_message(902, Some((652.0, 674.0)));
   press(app, REPLY_UP);
   app.place_message(901, Some((100.0, 149.0)));
   press(app, REPLY_UP);
   let link = |id: u64| format!("discord://-/channels/@me/{}/{id}", channel.id());
   assert_eq!(app.opened(), [link(902), link(901)]);
   assert_eq!(app.quiet_jumps(), 2);
});

scenario!(
   a_jump_is_given_up_with_the_chat_or_by_escape,
   offers = Surface::Composer,
   |app| {
      if matches!(app.host(), Host::Macos) {
         return;
      }
      let channel = chat(app).id();
      let draft = |channel: u64| json!({ "channel": channel.to_string(), "text": "" });
      app.composer_event("draft-changed", &draft(channel));
      app.hold_place(903);
      press(app, REPLY_UP);
      app.composer_event("draft-changed", &draft(channel + 1));
      app.place_message(903, Some((652.0, 674.0)));
      app.elapse(Duration::from_millis(200));
      assert!(app.opened().is_empty(), "the chat was left");

      // Back there, the keys start at the newest again.
      app.composer_event("draft-changed", &draft(channel));
      app.hold_place(903);
      press(app, REPLY_UP);
      let _ = app.composer_filter("key", &json!({ "key": "escape" }));
      app.place_message(903, Some((652.0, 674.0)));
      app.elapse(Duration::from_millis(200));
      assert!(app.opened().is_empty(), "Escape closed the reply");
   }
);

scenario!(
   the_keys_close_the_edit_past_the_newest,
   offers = Surface::Composer,
   |app| {
      chat(app);
      press(app, EDIT_UP);
      assert!(app.composer_calls().is_empty());
      press(app, EDIT_UP);
      let calls = app.composer_calls();
      assert_eq!(calls.len(), 1);
      assert_eq!(calls[0].0, "end-edit");
   }
);
