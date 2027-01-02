use std::time::Duration;

use plugin_harness::{
   App,
   Host,
   Message,
   Page,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const FORWARD: u64 = 1_100_000_000_000_000_901;
const ORIGINAL: u64 = 1_100_000_000_000_000_900;

fn phone(app: &App) -> bool {
   matches!(app.host(), Host::Android | Host::Ios)
}

fn footer(app: &App) -> Page<'_> {
   app.draw_box("forward-footer", FORWARD);
   app.wait_until("the footer is drawn", |app| {
      !app.boxes("forward-footer", FORWARD).is_empty()
   });
   app.boxes("forward-footer", FORWARD).remove(0)
}

/// Opens the forward dialog on the message, where only the Windows client
/// tells of it and others draw its preview.
fn open(app: &App) {
   if matches!(app.host(), Host::Windows) {
      app.open_forward(Some(ORIGINAL));
   } else {
      app.draw_box("forward-preview", ORIGINAL);
   }
   app.elapse(Duration::from_millis(300));
}

fn drawn(app: &App) -> Vec<Page<'_>> {
   let names: &[&str] = if matches!(app.host(), Host::Windows) {
      &["forward-message-input"]
   } else {
      &["forward-preview"]
   };
   names
      .iter()
      .flat_map(|name| app.boxes(name, ORIGINAL))
      .collect()
}

/// The tags and the checkbox.
fn dialog(app: &App) -> [Page<'_>; 2] {
   let mut pages = drawn(app).into_iter();
   [
      pages.next().expect("the tags"),
      pages.next().expect("the checkbox"),
   ]
}

fn forwarded(app: &App) -> Value {
   let body = json!({
      "message_reference": {
         "type": 1,
         "channel_id": "1",
         "message_id": ORIGINAL.to_string(),
      }
   });
   let body = app
      .outgoing("messages", body.to_string().into_bytes())
      .expect("the forward goes out");
   let body = serde_json::from_slice::<Value>(&body).expect("JSON");
   body["message_reference"]["forward_only"].clone()
}

scenario!(says_which_server_and_channel_it_is_from, |app| {
   if phone(app) {
      return;
   }
   let server = app.server();
   let from = server.channel().id();
   let here = app.server().channel().open().id();
   app.cache_message(
      &Message::new(FORWARD)
         .in_channel(here)
         .from(Some(server.id()), from, ORIGINAL),
   );

   // The harness names neither.
   let lines = footer(app).lines();
   assert_eq!(lines.len(), 2, "{lines:?}");
   assert_eq!(lines[0], "View server");
   assert!(lines[1].ends_with('M'), "{lines:?}");
   assert_eq!(footer(app).markups(), ["*unknown channel*"]);
   assert_eq!(footer(app).pressable_lines(), ["View server", ""]);

   footer(app).press_line("");
   assert_eq!(app.opened().last(), Some(&format!(
      "discord://-/channels/{}/{from}/{ORIGINAL}",
      server.id()
   )));
});

scenario!(leaves_the_server_out_where_it_is_the_same, |app| {
   if phone(app) {
      return;
   }
   let server = app.server();
   let here = server.channel().open().id();
   app.cache_message(
      &Message::new(FORWARD)
         .in_channel(here)
         .from(Some(server.id()), here, ORIGINAL),
   );
   assert_eq!(footer(app).pressable_lines(), [""]);
});

scenario!(says_when_it_does_not_know_the_channel, |app| {
   if phone(app) {
      return;
   }
   let here = app.server().channel().open().id();
   app.cache_message(&Message::new(FORWARD).in_channel(here).from(None, 5, ORIGINAL));
   assert_eq!(footer(app).markups(), ["*Unknown User*"]);
});

scenario!(picks_what_of_a_message_goes_along, |app| {
   if phone(app) {
      return;
   }
   let _channel = app.server().channel().open();
   app.cache_message(
      &Message::new(ORIGINAL)
         .file("a.png")
         .file("b.zip")
         .video("https://example.com/v", "A video"),
   );
   open(app);
   let [tags, everything] = dialog(app);
   assert_eq!(tags.lines(), ["a.png", "b.zip", "A video", "Embed"]);
   assert!(tags.pressable_lines().is_empty());
   assert_eq!(everything.checkboxes(), [("Forward everything", true)]);
   assert_eq!(everything.tooltips(), [
      "Message text will not be forwarded when this option is disabled"
   ]);
   assert_eq!(forwarded(app), Value::Null);

   everything.click_checkbox("Forward everything");
   let [tags, _] = dialog(app);
   assert_eq!(tags.pressable_lines(), ["a.png", "b.zip", "Embed"]);
   assert_eq!(
      forwarded(app),
      json!({ "attachment_ids": ["1", "2"], "embed_indices": [0] })
   );
   tags.press_line("a.png");
   dialog(app)[0].press_line("Embed");
   assert_eq!(
      forwarded(app),
      json!({ "attachment_ids": ["2"], "embed_indices": [] })
   );
   dialog(app)[0].press_line("b.zip");
   assert_eq!(
      forwarded(app),
      json!({ "attachment_ids": ["0"], "embed_indices": [] })
   );

   if matches!(app.host(), Host::Windows) {
      app.open_forward(None);
      assert!(drawn(app).is_empty());
      assert_eq!(forwarded(app), Value::Null);
   }
});

scenario!(leaves_the_dialog_alone_for_words_only, |app| {
   if phone(app) {
      return;
   }
   app.cache_message(&Message::new(ORIGINAL).saying("words"));
   open(app);
   assert!(drawn(app).is_empty());
});

scenario!(
   picks_embeds_of_a_message_without_files_under_its_text,
   |app| {
      if !matches!(app.host(), Host::Windows) {
         return;
      }
      let _channel = app.server().channel().open();
      app.cache_message(&Message::new(ORIGINAL).video("https://example.com/v", "A video"));
      open(app);
      let pages = app.boxes("forward-message-input", ORIGINAL);
      assert_eq!(pages.len(), 2);
      assert_eq!(pages[0].lines(), ["A video", "Embed"]);
   }
);
