use plugin_harness::{
   App,
   Channel,
   Event,
   Message,
   Surface,
   scenario,
};

const SOUNDS: &str = "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/animalese";
/// The signed-in account.
const ACCOUNT: u64 = 1;
/// Eight samples of 16-bit mono PCM at 8 kHz.
const WAV: &str = "RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\0\0\0\0\x02\0\x10\0data\x10\0\0\0aabbccddeeffgghh";

fn url(quality: &str, number: usize) -> String {
   format!("{SOUNDS}/{quality}/sound{number:02}.wav")
}

fn serve(app: &App, quality: &str) {
   for number in 1..=30 {
      app.page_at(&url(quality, number), WAV);
   }
}

/// Starts the plugin anew with every clip of `quality` there, on a host that
/// plays sounds over each other.
fn start(app: &App, quality: &str) {
   app.offers(Surface::Audio);
   app.turn(false);
   serve(app, quality);
   app.turn(true);
   app.wait_until("the last clip loads", |app| app.fetched().contains(&url(quality, 30)));
}

/// How many sounds `message` plays.
fn sounds(app: &App, message: &Message) -> usize {
   let before = app.playing().len();
   app.gateway(Event::MessageCreate, message);
   app.playing().len() - before
}

fn saying(channel: Channel, id: u64, text: &str) -> Message {
   Message::new(id).in_channel(channel.id()).saying(text)
}

scenario!(speaks_messages_in_the_open_channel, |app| {
   let channel = app.server().channel().open();
   start(app, "high");
   assert_eq!(sounds(app, &saying(channel, 100, "Hello there?")), 1);
   assert_eq!(sounds(app, &saying(channel, 101, "hello").in_channel(channel.id() + 1)), 0);
   assert_eq!(sounds(app, &saying(channel, 102, "")), 0);
   assert_eq!(sounds(app, &saying(channel, 103, "123 \u{1f5ff}")), 0);
   assert_eq!(sounds(app, &saying(channel, 104, "look https://example.com")), 0);
   assert_eq!(sounds(app, &saying(channel, 105, "just https:// alone")), 1);
   let before = app.playing().len();
   app.gateway_json(
      Event::MessageCreate,
      &format!(
         r#"{{"id":"106","channel_id":"{}","author":{{"id":"77","username":"b","bot":true}},"content":"hello"}}"#,
         channel.id()
      ),
   );
   assert_eq!(app.playing().len(), before, "a bot spoke");
});

scenario!(long_messages_stay_quiet, |app| {
   let channel = app.server().channel().open();
   start(app, "high");
   assert_eq!(sounds(app, &saying(channel, 100, &"ab".repeat(25))), 1);
   assert_eq!(sounds(app, &saying(channel, 101, &"ab".repeat(26))), 0);
   app.setting("messageLengthLimit").number(0.0);
   assert_eq!(sounds(app, &saying(channel, 102, &"ab".repeat(50))), 1);
   assert_eq!(sounds(app, &saying(channel, 103, &"ab".repeat(51))), 0);
});

scenario!(own_messages_can_stay_quiet, |app| {
   let channel = app.server().channel().open();
   start(app, "high");
   assert_eq!(sounds(app, &saying(channel, 100, "hello").by(ACCOUNT)), 1);
   app.setting("processOwnMessages").switch(false);
   assert_eq!(sounds(app, &saying(channel, 101, "hello").by(ACCOUNT)), 0);
   assert_eq!(sounds(app, &saying(channel, 102, "hello")), 1);
});

scenario!(quality_applies_on_the_next_start, |app| {
   start(app, "high");
   serve(app, "low");
   app.setting("soundQuality").pick("low");
   assert!(!app.fetched().iter().any(|url| url.contains("/low/")));
   app.restart();
   app.wait_until("the low clips load", |app| app.fetched().contains(&url("low", 30)));
});

scenario!(offline_it_stays_quiet, |app| {
   let channel = app.dm().open();
   let tried = app.fetched().len();
   assert_eq!(tried, 1, "it went on after the first clip failed");
   assert_eq!(sounds(app, &saying(channel, 100, "hello")), 0);
});

scenario!(messages_speak_over_each_other, |app| {
   let channel = app.server().channel().open();
   start(app, "high");
   app.setting("volume").number(0.25);
   for id in 100..103 {
      app.gateway(Event::MessageCreate, &saying(channel, id, "hello"));
   }
   let playing = app.playing();
   assert_eq!(playing.len(), 3);
   for sound in &playing {
      assert!(sound.file.starts_with(b"RIFF"));
      assert!((sound.volume - 25.0).abs() < 1e-9, "{}", sound.volume);
   }
   app.turn(false);
   assert!(app.playing().is_empty(), "still speaking while off");
});

/// Numbers its files in turn, so two of these tell how many came between.
fn number() -> usize {
   let platform = phoenix_runtime::platform().expect("a platform runs");
   let file = platform
      .keep_sound_file("probe", "probe", b"")
      .expect("desktop keeps sounds");
   platform.delete_sound_file("probe", &file.id).expect("it was kept");
   file.id
      .split(' ')
      .next()
      .and_then(|number| number.parse().ok())
      .expect("a number")
}

scenario!(speaks_one_at_a_time_on_an_older_host, |app| {
   let channel = app.server().channel().open();
   app.turn(false);
   serve(app, "high");
   app.turn(true);
   app.wait_until("the last clip loads", |app| app.fetched().contains(&url("high", 30)));
   let before = number();
   app.gateway(Event::MessageCreate, &saying(channel, 100, "hello"));
   assert_eq!(number() - before, 2, "one sound in between");
   let left = phoenix_runtime::platform()
      .expect("a platform runs")
      .sound_files("animalese")
      .expect("desktop keeps sounds");
   assert!(left.is_empty(), "a played sound was left behind");
});
