use plugin_harness::{
   Api,
   App,
   Host,
   Message,
   Method,
   scenario,
};
use serde::Serialize;

#[derive(Serialize)]
struct Reactor {
   id:     &'static str,
   avatar: Option<&'static str>,
}

const WITH_AVATAR: Reactor = Reactor {
   id:     "4194304",
   avatar: Some("abc"),
};
const WITHOUT_AVATAR: Reactor = Reactor {
   id:     "8388608",
   avatar: None,
};
const THUMB: &str = "%F0%9F%91%8D";

fn reactors(emoji: &str) -> Api {
   Api::Other {
      method: Method::Get,
      path:   format!("/channels/1/messages/900/reactions/{emoji}?limit=100&type=0"),
   }
}

/// Whether the client has reactions a plugin can draw in.
fn drawable(app: &App) -> bool {
   !matches!(app.host(), Host::Android | Host::Ios)
}

fn shows(app: &App, key: &str, count: usize) {
   app.wait_until("the reactors are drawn", |app| {
      app.reactors(900, key).len() == count
   });
}

scenario!(draws_everyone_who_reacted, |app| {
   if !drawable(app) {
      return;
   }
   app.draw_message(
      &Message::new(900)
         .reacted("👍", None, 2)
         .reacted("blob", Some(77), 1),
   );
   app.reply_with(reactors(THUMB), 200, &[WITH_AVATAR, WITHOUT_AVATAR]);
   app.reply_with(reactors("blob:77"), 200, &[WITH_AVATAR]);

   app.draw_reaction(900, "👍");
   app.draw_reaction(900, "77");

   shows(app, "👍", 2);
   shows(app, "77", 1);
   assert!(app.reactors(900, "77")[0].contains("/avatars/4194304/abc"));
   assert!(app.reactors(900, "👍")[1].ends_with("/embed/avatars/2.png"));
});

scenario!(asks_once_for_a_reaction_and_not_again_when_refused, |app| {
   if !drawable(app) {
      return;
   }
   app.draw_message(&Message::new(900).reacted("👍", None, 1));
   app.reply(reactors(THUMB), 403);

   app.draw_reaction(900, "👍");
   app.draw_reaction(900, "👍");
   app.wait_until("Discord is asked", |app| !app.requests().is_empty());

   assert_eq!(app.requests().len(), 1);
   assert!(app.reactors(900, "👍").is_empty());
});
