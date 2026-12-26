use plugin_harness::{
   Api,
   App,
   Message,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const BUTTON: &str = "Repeat (Click) / Repeat and Reply (Shift + Click)";

fn posted(app: &App) -> Vec<Value> {
   app.raw_requests()
      .iter()
      .filter(|request| request.url.ends_with("/channels/1/messages"))
      .map(|request| serde_json::from_slice(&request.body).expect("the body is JSON"))
      .collect()
}

fn press_button(app: &App, message: &Message) {
   let buttons = app.message_buttons();
   assert_eq!(buttons.len(), 1);
   assert_eq!(buttons[0].label(), BUTTON);
   buttons[0].press(message);
}

fn takes(app: &App, content: &str) {
   app.reply(
      Api::SendMessage {
         channel: 1,
         content: content.to_owned(),
      },
      200,
   );
}

scenario!(repeats_a_message_without_pinging_anyone, |app| {
   takes(app, "hi <@5> \"you\"");
   press_button(app, &Message::new(900).saying("hi <@5> \"you\""));

   assert_eq!(posted(app), [json!({
      "content": "hi <@5> \"you\"",
      "tts": false,
      "allowed_mentions": {"parse": [], "replied_user": false},
      "sticker_ids": [],
   })]);
   assert!(app.toasts().is_empty());
});

scenario!(lists_the_files_of_a_message_and_its_forwards, |app| {
   let message = Message::new(900)
      .saying("look")
      .file("a.png")
      .forwarding(Message::new(901).file("b.txt"));
   press_button(app, &message);

   assert_eq!(
      posted(app)[0]["content"],
      "look\nAttachments:\n - a.png (https://cdn.discordapp.com/attachments/900/1/a.png)\n - b.txt \
       (https://cdn.discordapp.com/attachments/901/1/b.txt)"
   );
});

scenario!(repeats_a_sticker, |app| {
   press_button(app, &Message::new(900).sticker());

   let sent = posted(app);
   assert_eq!(sent[0]["content"], "");
   assert_eq!(sent[0]["sticker_ids"], json!(["1"]));
});

scenario!(has_a_menu_row_on_messages_with_text, |app| {
   let row = app.action();
   assert_eq!(row.label(), "Repeat");
   assert!(row.shown_on(&Message::new(900).saying("hi")));
   assert!(!row.shown_on(&Message::new(901).file("a.png")));

   takes(app, "hi");
   row.press(&Message::new(900).saying("hi"));
   assert_eq!(posted(app).len(), 1);
});

scenario!(says_when_discord_refuses, |app| {
   app.reply(
      Api::SendMessage {
         channel: 1,
         content: "hi".to_owned(),
      },
      403,
   );
   press_button(app, &Message::new(900).saying("hi"));

   assert_eq!(app.toasts(), ["Could not repeat the message (HTTP 403)"]);
});
