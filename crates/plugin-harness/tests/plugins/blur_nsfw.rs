use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Change,
   Event,
   Host,
   Message,
   scenario,
};

fn post(channel: u64) -> Message {
   Message::new(900)
      .in_channel(channel)
      .file("photo.png")
      .file("clip.mp4")
      .file("notes.txt")
}

/// Whether the client blurs pictures itself, and nothing turns into a spoiler.
fn blurs(app: &App) -> bool {
   matches!(app.host(), Host::Linux | Host::Windows)
}

/// How far the client blurs the pictures of message 900.
fn blur(app: &App) -> Option<u16> {
   app.decorations(Decoration::MessageMedia, 900)
      .first()
      .and_then(|drawn| drawn.detail.blur)
}

scenario!(blurs_media_until_the_pointer_is_on_it, |app| {
   if !blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });

   let shown = app
      .receive(Event::MessageCreate, &post(500))
      .expect("Discord takes the message");

   assert_eq!(shown.spoilered(), [""; 0]);
   assert_eq!(blur(app), Some(10));
   app.setting("blurAmount").number(25.0);
   assert_eq!(blur(app), Some(25));
   app.setting("ignoredChannels").text("7, 500");
   assert_eq!(blur(app), None);
});

scenario!(an_edit_without_the_files_leaves_their_kinds, |app| {
   if !blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });
   app.receive(Event::MessageCreate, &post(500))
      .expect("Discord takes the message");

   app.gateway_json(
      Event::MessageUpdate,
      r#"{"id":"900","channel_id":"500","embeds":[{"type":"video","url":"https://example.com/clip","video":{"url":"https://example.com/clip.mp4","width":4,"height":4}}]}"#,
   );
   app.setting("blurVideos").switch(false);

   assert_eq!(blur(app), Some(10), "the picture is still there");
});

scenario!(blurs_elsewhere_only_in_all_channels, |app| {
   if !blurs(app) {
      return;
   }
   app.receive(Event::MessageCreate, &post(501))
      .expect("Discord takes the message");

   assert_eq!(blur(app), None);
   app.setting("blurAllChannels").switch(true);
   assert_eq!(blur(app), Some(10));
});

scenario!(blurs_what_was_drawn_before_it_heard_of_it, |app| {
   if !blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });

   app.draw_message(&post(500));

   assert_eq!(blur(app), Some(10));
});

scenario!(spoilers_media_in_an_age_restricted_channel, |app| {
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });

   let shown = app
      .receive(Event::MessageCreate, &post(500))
      .expect("Discord takes the message");

   assert_eq!(shown.spoilered(), ["photo.png", "clip.mp4"]);
});

scenario!(leaves_other_channels_alone, |app| {
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });

   let shown = app
      .receive(Event::MessageCreate, &post(501))
      .expect("Discord takes the message");

   assert_eq!(shown.spoilered(), [""; 0]);
});

scenario!(leaves_the_kinds_that_are_switched_off, |app| {
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });
   app.setting("blurVideos").switch(false);

   let shown = app
      .receive(Event::MessageCreate, &post(500))
      .expect("Discord takes the message");

   assert_eq!(shown.spoilered(), ["photo.png"]);
});

scenario!(spoilers_gifs_unless_switched_off, |app| {
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });
   let message = post(500).file("party.gif");

   let blurred = app
      .receive(Event::MessageCreate, &message)
      .expect("Discord takes the message");
   assert_eq!(blurred.spoilered(), ["photo.png", "clip.mp4", "party.gif"]);

   app.setting("blurGifs").switch(false);
   let shown = app
      .receive(Event::MessageCreate, &message)
      .expect("Discord takes the message");
   assert_eq!(shown.spoilered(), ["photo.png", "clip.mp4"]);
});

scenario!(leaves_images_with_blur_images_off, |app| {
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });
   app.setting("blurImages").switch(false);

   let shown = app
      .receive(Event::MessageCreate, &post(500))
      .expect("Discord takes the message");

   assert_eq!(shown.spoilered(), ["clip.mp4"]);
});

scenario!(leaves_the_accounts_own_media_when_set_to, |app| {
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });
   app.setting("ignoreOwnMessages").switch(true);

   let own = app
      .receive(Event::MessageCreate, &post(500).by(app.me()))
      .expect("Discord takes the message");
   let theirs = app
      .receive(Event::MessageCreate, &post(500))
      .expect("Discord takes the message");

   assert_eq!(own.spoilered(), [""; 0]);
   assert_eq!(theirs.spoilered(), ["photo.png", "clip.mp4"]);
});

scenario!(hides_a_video_link_behind_a_spoiler, |app| {
   const LINK: &str = "https://example.com/clip.mp4";
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });
   let message = Message::new(900)
      .in_channel(500)
      .saying(&format!("look {LINK}"))
      .video(LINK, "clip");

   let shown = app
      .receive(Event::MessageCreate, &message)
      .expect("Discord takes the message");

   assert_eq!(shown.content(), format!("look || {LINK} ||"));
});

scenario!(spoilers_media_in_an_edited_message, |app| {
   if blurs(app) {
      return;
   }
   app.change(Change::AgeRestricted { channel: 500 });

   let shown = app
      .receive(Event::MessageUpdate, &post(500))
      .expect("Discord takes the message");

   assert_eq!(shown.spoilered(), ["photo.png", "clip.mp4"]);
});
