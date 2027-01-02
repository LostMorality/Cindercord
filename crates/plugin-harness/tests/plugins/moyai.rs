use std::{
   thread,
   time::{
      Duration,
      Instant,
   },
};

use plugin_harness::{
   App,
   Change,
   Channel,
   Event,
   Message,
   scenario,
};
use serde_json::json;

const MP3: &str = "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/moyai/moyai.mp3";
const WAV: &str = "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/moyai/moyai.wav";

/// Takes away the sound files the plugin kept, and returns their names. It
/// keeps one again for each sound it plays.
fn taken() -> Vec<String> {
   let platform = phoenix_runtime::platform().expect("a platform runs");
   platform
      .sound_files("moyai")
      .expect("desktop keeps sounds")
      .into_iter()
      .map(|file| {
         platform
            .delete_sound_file("moyai", &file.id)
            .expect("it was kept");
         file.name
      })
      .collect()
}

/// The sounds played until none came for longer than the gap between two.
/// Also whether each was seen on its own: two count as one where this thread
/// stood still for the gap between them.
fn watched() -> (Vec<String>, bool) {
   let mut played = Vec::new();
   let mut last = Instant::now();
   let mut looked = last;
   let mut each = true;
   while last.elapsed() < Duration::from_millis(900) {
      each &= looked.elapsed() < Duration::from_millis(200);
      looked = Instant::now();
      let new = taken();
      if !new.is_empty() {
         last = Instant::now();
         played.extend(new);
      }
      thread::sleep(Duration::from_millis(5));
   }
   (played, each)
}

fn played() -> Vec<String> {
   watched().0
}

/// How many sounds `happen` plays, which is done again where a busy machine
/// kept them from being counted.
fn count(happen: impl Fn()) -> usize {
   for _ in 0..5 {
      taken();
      happen();
      if let (played, true) = watched() {
         return played.len();
      }
   }
   panic!("the machine is too busy to count sounds");
}

fn booms(app: &App, message: &Message) -> usize {
   count(|| app.gateway(Event::MessageCreate, message))
}

fn event(app: &App, name: &str, json: &str) -> usize {
   let id = phoenix_runtime::gateway::event(name).expect("the build has the event");
   count(|| {
      phoenix_runtime::gateway::observe(id, json);
      app.elapse(Duration::from_millis(50));
   })
}

fn start(app: &App) -> Channel {
   app.page_at(MP3, "mp3");
   app.page_at(WAV, "wav");
   app.server().channel().open()
}

fn said(channel: Channel, id: u64, text: &str) -> Message {
   Message::new(id).in_channel(channel.id()).saying(text)
}

scenario!(counts_every_moyai_up_to_ten, |app| {
   let channel = start(app);
   assert_eq!(booms(app, &said(channel, 100, "\u{1f5ff}")), 1);
   let mixed = "\u{1f5ff}a\u{1f5ff} <:bigMOYAI:12345678901234567> <a:moai_2:12345678901234567890>";
   assert_eq!(booms(app, &said(channel, 101, mixed)), 4);
   let wrong = ":moyai: <:moyai:123> <:mooyai:12345678901234567> <:mo-yai:12345678901234567> moai";
   assert_eq!(booms(app, &said(channel, 102, wrong)), 0);
   assert_eq!(booms(app, &said(channel, 103, &"\u{1f5ff}".repeat(14))), 10);
   assert_eq!(app.fetched(), [MP3], "the sound loads once");
});

scenario!(only_the_open_channel_counts, |app| {
   let channel = start(app);
   assert_eq!(booms(app, &said(channel, 100, "\u{1f5ff}").in_channel(channel.id() + 1)), 0);
   assert_eq!(booms(app, &said(channel, 101, "hello")), 0);
   assert!(app.fetched().is_empty());
});

scenario!(bots_and_blocked_users_are_ignored, |app| {
   let channel = start(app);
   let bot = format!(
      r#"{{"id":"100","channel_id":"{}","author":{{"id":"77","username":"b","bot":true}},"content":"🗿"}}"#,
      channel.id()
   );
   app.gateway_json(Event::MessageCreate, &bot);
   assert_eq!(played().len(), 0);
   app.setting("ignoreBots").switch(false);
   app.gateway_json(Event::MessageCreate, &bot);
   assert_eq!(played().len(), 1);

   let message = said(channel, 101, "\u{1f5ff}").by(500);
   app.change(Change::Blocked { user: 500 });
   assert_eq!(booms(app, &message), 0);
   app.setting("ignoreBlocked").switch(false);
   assert_eq!(booms(app, &message), 1);
   app.setting("ignoreBlocked").switch(true);
   app.change(Change::Forgiven { user: 500 });
   assert_eq!(booms(app, &message), 1);
});

scenario!(a_new_session_knows_who_was_blocked_meanwhile, |app| {
   let channel = start(app);
   let message = said(channel, 100, "\u{1f5ff}").by(500);
   let connects = |blocked: serde_json::Value| {
      let ready = json!({
         "user": {"id": app.me().to_string()},
         "guilds": [],
         "relationships": blocked,
      });
      app.gateway_json(Event::Ready, &ready.to_string());
   };
   app.change(Change::Blocked { user: 500 });
   assert_eq!(booms(app, &message), 0);
   connects(json!([{"id": "500", "type": 1}]));
   assert_eq!(booms(app, &message), 1, "another device unblocked them");
   connects(json!([{"id": "500", "type": 2}]));
   assert_eq!(booms(app, &message), 0, "another device blocked them");
});

scenario!(reactions_with_a_moyai, |app| {
   let channel = start(app).id();
   let reaction = |channel: u64, name: &str, author: u64, bot: bool| {
      format!(
         r#"{{"user_id":"77","channel_id":"{channel}","message_id":"5","message_author_id":"{author}","member":{{"user":{{"id":"77","bot":{bot}}}}},"emoji":{{"id":null,"name":{name}}}}}"#
      )
   };
   let add = |json: String| event(app, "MESSAGE_REACTION_ADD", &json);
   assert_eq!(add(reaction(channel, r#""🗿""#, 500, false)), 1);
   assert_eq!(add(reaction(channel, r#""BigMoai""#, 500, false)), 1);
   assert_eq!(add(reaction(channel, r#""👍""#, 500, false)), 0);
   assert_eq!(add(reaction(channel, "null", 500, false)), 0);
   assert_eq!(add(reaction(channel + 1, r#""🗿""#, 500, false)), 0);
   assert_eq!(add(reaction(channel, r#""🗿""#, 500, true)), 0);
   app.change(Change::Blocked { user: 77 });
   assert_eq!(add(reaction(channel, r#""🗿""#, 500, false)), 1);
   app.change(Change::Blocked { user: 500 });
   assert_eq!(add(reaction(channel, r#""🗿""#, 500, false)), 0);
});

scenario!(works_in_a_dm, |app| {
   start(app);
   let channel = app.dm().open();
   assert_eq!(booms(app, &said(channel, 100, "\u{1f5ff}")), 1);
   // Reactions in a DM come without a member, and may name nobody the client knows.
   let user = app.user().id();
   for user in [user, 77] {
      let json = format!(
         r#"{{"user_id":"{user}","channel_id":"{}","message_id":"100","emoji":{{"id":null,"name":"🗿"}}}}"#,
         channel.id()
      );
      assert_eq!(event(app, "MESSAGE_REACTION_ADD", &json), 1);
   }
});

scenario!(voice_effects_with_a_moyai, |app| {
   start(app);
   let effect = |emoji: &str| {
      event(
         app,
         "VOICE_CHANNEL_EFFECT_SEND",
         &format!(r#"{{"channel_id":"9","guild_id":"8","user_id":"77","emoji":{emoji}}}"#),
      )
   };
   assert_eq!(effect(r#"{"id":null,"name":"🗿"}"#), 1);
   assert_eq!(effect(r#"{"id":"4","name":"Moyai_dance"}"#), 1);
   assert_eq!(effect(r#"{"id":null,"name":"🎉"}"#), 0);
   assert_eq!(effect("null"), 0);
});

scenario!(quality_and_focus, |app| {
   let channel = start(app);
   app.setting("quality").pick("HD");
   app.gateway(Event::MessageCreate, &said(channel, 100, "\u{1f5ff}"));
   assert_eq!(played(), ["moyai.wav"]);
   app.setting("triggerWhenUnfocused").switch(false);
   assert_eq!(booms(app, &said(channel, 101, "\u{1f5ff}")), 1);
   let _game = app.front_window("A game");
   assert_eq!(booms(app, &said(channel, 102, "\u{1f5ff}")), 0);
   app.setting("triggerWhenUnfocused").switch(true);
   assert_eq!(booms(app, &said(channel, 103, "\u{1f5ff}")), 1);
});

scenario!(offline_it_stays_quiet, |app| {
   let channel = app.server().channel().open();
   assert_eq!(booms(app, &said(channel, 100, "\u{1f5ff}")), 0);
   app.page_at(MP3, "mp3");
   assert_eq!(booms(app, &said(channel, 101, "\u{1f5ff}")), 1);
});
