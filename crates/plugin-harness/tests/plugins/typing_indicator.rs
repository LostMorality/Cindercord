use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Change,
   Event,
   Message,
   scenario,
};

fn dots(app: &App, channel: u64) -> usize {
   app.decorations(Decoration::ChannelEnd, channel).len()
}

scenario!(draws_dots_until_the_typist_sends, |app| {
   let user = app.user().id();

   app.change(Change::Typing { user, channel: 500 });
   assert_eq!(dots(app, 500), 1);
   assert_eq!(dots(app, 501), 0);

   app.gateway(
      Event::MessageCreate,
      &Message::new(900).in_channel(500).by(user),
   );
   assert_eq!(dots(app, 500), 0);
});

scenario!(drops_what_it_read_for_the_account_before, |app| {
   let user = app.user().id();
   app.switch_on_read("relationships", app.user().id());

   app.change(Change::Typing { user, channel: 500 });
   assert_eq!(dots(app, 500), 0);

   app.change(Change::Typing { user, channel: 500 });
   assert_eq!(dots(app, 500), 1);
});

scenario!(names_who_types_in_the_tooltip, |app| {
   let (one, other) = (app.user(), app.user());
   one.display_name("One");
   other.display_name("Other");
   let tooltip = || {
      app.decorations(Decoration::ChannelEnd, 500)[0].pieces[0]
         .detail
         .tooltip
         .clone()
   };

   app.change(Change::Typing {
      user:    one.id(),
      channel: 500,
   });
   assert_eq!(tooltip().as_deref(), Some("One is typing..."));

   app.change(Change::Typing {
      user:    other.id(),
      channel: 500,
   });
   let both = tooltip().expect("a tooltip");
   assert!(
      ["One and Other are typing...", "Other and One are typing..."].contains(&both.as_str()),
      "{both}"
   );
});

scenario!(ignores_my_own_typing, |app| {
   app.change(Change::Typing {
      user:    app.me(),
      channel: 500,
   });

   assert_eq!(dots(app, 500), 0);
});

scenario!(shows_the_faces_of_who_types, |app| {
   for _ in 0..4 {
      app.change(Change::Typing {
         user:    app.user().id(),
         channel: 500,
      });
   }
   let drawn = app.decorations(Decoration::ChannelEnd, 500);
   let faces = &drawn[0].pieces[0].detail.images;
   assert_eq!(faces.len(), 3);
   assert!(
      faces
         .iter()
         .all(|face| face.starts_with("https://cdn.discordapp.com/"))
   );
});
