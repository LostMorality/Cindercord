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
   Message,
   scenario,
};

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
