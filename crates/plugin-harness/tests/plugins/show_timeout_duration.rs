use std::time::Duration;

use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Event,
   Host,
   Message,
   Server,
   User,
   scenario,
};

/// Phones draw it above the message, desktops beside the author's name.
fn drawn(app: &App, message: u64, author: User) -> Vec<String> {
   let (spot, id) = if matches!(app.host(), Host::Android | Host::Ios) {
      (Decoration::MessageHeader, message)
   } else {
      (Decoration::AuthorName, author.id())
   };
   app.decorations(spot, id)
      .iter()
      .map(|drawn| drawn.text())
      .collect()
}

/// Starts the plugin with a channel of `server` on screen, whose names it
/// draws beside.
fn look_at(app: &App, server: Server) {
   let _channel = server.channel().open();
   app.restart();
}

scenario!(reads_a_timeout_from_the_cache, |app| {
   let server = app.server();
   let user = app.user();
   server
      .member(user)
      .time_out_until("2099-01-01T00:00:00.000000+00:00");
   look_at(app, server);

   let message = Message::new(900).by(user.id()).in_server(server);
   app.gateway(Event::MessageCreate, &message);

   assert_eq!(drawn(app, 900, user).len(), 1);
});

scenario!(leaves_a_member_who_is_not_timed_out_alone, |app| {
   let server = app.server();
   let user = app.user();
   server.member(user);
   look_at(app, server);

   let message = Message::new(900).by(user.id()).in_server(server);
   app.gateway(Event::MessageCreate, &message);

   assert_eq!(drawn(app, 900, user), [""; 0]);
});

scenario!(draws_the_time_left_in_its_two_largest_units, |app| {
   let server = app.server();
   let (hours, day) = (app.user(), app.user());
   server
      .member(hours)
      .time_out_for(Duration::from_secs(3 * 3600 + 20 * 60 + 30));
   server
      .member(day)
      .time_out_for(Duration::from_secs(86_400 + 5 * 60 + 30));
   look_at(app, server);

   app.gateway(
      Event::MessageCreate,
      &Message::new(900).by(hours.id()).in_server(server),
   );
   app.gateway(
      Event::MessageCreate,
      &Message::new(901).by(day.id()).in_server(server),
   );

   assert_eq!(drawn(app, 900, hours), ["3h 20m timeout remaining"]);
   assert_eq!(drawn(app, 901, day), ["1d timeout remaining"]);
});

scenario!(leaves_a_timeout_that_has_ended, |app| {
   let server = app.server();
   let user = app.user();
   server
      .member(user)
      .time_out_until("2001-01-01T00:00:00.000000+00:00");
   look_at(app, server);

   let message = Message::new(900).by(user.id()).in_server(server);
   app.gateway(Event::MessageCreate, &message);

   assert_eq!(drawn(app, 900, user), [""; 0]);
});

scenario!(leaves_a_timed_out_member_alone_elsewhere, |app| {
   let (strict, other) = (app.server(), app.server());
   let user = app.user();
   strict
      .member(user)
      .time_out_until("2099-01-01T00:00:00.000000+00:00");
   other.member(user);

   look_at(app, other);
   app.gateway(
      Event::MessageCreate,
      &Message::new(900).by(user.id()).in_server(other),
   );
   app.gateway(Event::MessageCreate, &Message::new(901).by(user.id()));
   assert_eq!(drawn(app, 900, user), [""; 0]);
   assert_eq!(drawn(app, 901, user), [""; 0]);

   look_at(app, strict);
   app.gateway(
      Event::MessageCreate,
      &Message::new(902).by(user.id()).in_server(strict),
   );
   assert_eq!(drawn(app, 902, user).len(), 1);
});

scenario!(reads_the_author_of_an_edited_message, |app| {
   let server = app.server();
   let user = app.user();
   server
      .member(user)
      .time_out_for(Duration::from_secs(3 * 3600 + 20 * 60 + 30));
   look_at(app, server);

   let message = Message::new(900).by(user.id()).in_server(server);
   app.gateway(Event::MessageUpdate, &message);

   assert_eq!(drawn(app, 900, user), ["3h 20m timeout remaining"]);
});
