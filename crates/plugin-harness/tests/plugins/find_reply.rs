use plugin_harness::{
   Event,
   Message,
   scenario,
};

fn reply(id: u64, to: u64) -> String {
   format!(
      r#"{{"id":"{id}","channel_id":"1","type":19,"author":{{"id":"77","username":"a"}},"content":"","message_reference":{{"message_id":"{to}","channel_id":"1"}}}}"#
   )
}

scenario!(only_replied_messages_have_the_button, |app| {
   let (replied, quiet) = (Message::new(900), Message::new(901));
   app.gateway_json(Event::MessageCreate, &reply(950, 900));
   assert!(app.action().shown_on(&replied), "a replied message has no button");
   assert!(!app.action().shown_on(&quiet), "a message without replies has the button");
});

scenario!(deleted_replies_hide_the_button, |app| {
   app.gateway_json(Event::MessageCreate, &reply(950, 900));
   app.gateway_json(Event::MessageDelete, r#"{"id":"950","channel_id":"1"}"#);
   assert!(!app.action().shown_on(&Message::new(900)), "the button outlived its reply");
});

scenario!(the_earliest_reply_opens_first, |app| {
   let replied = Message::new(900);
   app.gateway_json(Event::MessageCreate, &reply(960, 900));
   app.gateway_json(Event::MessageCreate, &reply(950, 900));
   app.action().press(&replied);
   let opened = app.opened();
   assert!(
      opened.last().is_some_and(|url| url.ends_with("/1/950")),
      "opened {opened:?}"
   );
});
