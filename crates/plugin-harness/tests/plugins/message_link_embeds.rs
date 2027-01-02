use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Event,
   Host,
   Message,
   Page,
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

/// Links to a message with files in a chat whose texts have boxes.
fn link(app: &App) {
   let author = app.user();
   let channel = app.dm_at(CHANNEL, author).id();
   app.cache_message(
      &Message::new(LINKED)
         .in_channel(channel)
         .by(author.id())
         .saying("the linked words")
         .picture("wide.png", 1_600, 800)
         .picture("tall.png", 300, 900)
         .sticker(),
   );
   app.draw_box(&format!("message-content-{LINKING}"), LINKING);
   app.gateway(
      Event::MessageCreate,
      &Message::new(LINKING)
         .in_channel(channel)
         .by(author.id())
         .saying(&format!(
            "https://discord.com/channels/@me/{channel}/{LINKED}"
         )),
   );
   assert!(
      app.decorations(Decoration::MessageContentMarkup, LINKING)
         .is_empty()
   );
   app.wait_until("the preview is drawn", |app| !boxes(app).is_empty());
}

fn boxes(app: &App) -> Vec<Page<'_>> {
   app.boxes(&format!("message-content-{LINKING}"), LINKING)
}

scenario!(draws_pictures_as_a_message_does, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   link(app);
   let page = boxes(app).remove(0);
   assert!(page.texts().contains(&"the linked words"));
   assert!(page.markups()[0].starts_with("Direct Message"));
   assert_eq!(page.image_sizes(), [(550, 275), (117, 350), (160, 160)]);
   page.press_box(0);
   assert_eq!(boxes(app).len(), 1);
});

scenario!(limits_the_longer_side_in_automod_style, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.setting("automodEmbeds").pick("always");
   link(app);
   let page = boxes(app).remove(0);
   assert_eq!(page.image_sizes(), [(400, 200), (100, 300)]);
});
