use phoenix_runtime::Decoration;
use plugin_harness::{
   Event,
   Host,
   Message,
   scenario,
};

const CHANNEL: u64 = 1_100_000_000_000_000_500;
const LINKED: u64 = 1_100_000_000_000_000_900;
const LINKING: u64 = 1_100_000_000_000_000_901;

scenario!(boxes_the_message_a_link_leads_to, |app| {
   let author = app.user();
   let channel = app.dm_at(CHANNEL, author).id();
   app.cache_message(
      &Message::new(LINKED)
         .in_channel(channel)
         .by(author.id())
         .saying("the linked words"),
   );
   app.gateway(
      Event::MessageCreate,
      &Message::new(LINKING)
         .in_channel(channel)
         .by(author.id())
         .saying(&format!(
            "https://discord.com/channels/@me/{channel}/{LINKED}"
         )),
   );

   let drawn = app.decorations(Decoration::MessageContentMarkup, LINKING);
   assert_eq!(drawn.len(), 1);
   let text = drawn[0].text();
   assert!(text.contains("the linked words"), "{text}");
   let phone = matches!(app.host(), Host::Android | Host::Ios);
   assert_eq!(text.starts_with(">>> "), phone);
   assert_eq!(drawn[0].detail.background.is_none(), phone);
   assert_eq!(drawn[0].detail.border.is_none(), phone);
});
