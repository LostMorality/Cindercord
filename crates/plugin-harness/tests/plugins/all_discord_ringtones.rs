use phoenix_runtime::SoundSource;
use plugin_harness::scenario;

const YACHTY: &str = "https://discord.com/assets/0c4f59a03b74a68f6b2b48e12f63d025.mp3";
const CHAOS: &str = "https://discord.com/assets/9f67ccdbb9e9d03fc120192744fe1a5a.mp3";

fn bundled(name: &str) -> Option<SoundSource> {
   Some(SoundSource::Bundled(name.to_owned()))
}

fn file(source: Option<SoundSource>) -> Option<String> {
   match source {
      Some(SoundSource::File(id)) => id.split_once(' ').map(|(_, name)| name.to_owned()),
      _ => None,
   }
}

scenario!(plays_a_built_in_tune_all_year, |app| {
   app.setting("incoming.tune").pick("remix");
   for name in [
      "call_ringing",
      "winter_call_ringing",
      "halloween_call_ringing",
   ] {
      assert_eq!(app.sound(name), bundled("call_ringing_beat"), "{name}");
   }
   app.setting("incoming.volume").number(40.0);
   assert_eq!(app.sound_volume("call_ringing"), Some(40));
   app.setting("incoming.tune").pick("discord");
   assert_eq!(app.sound("call_ringing"), None);
});

scenario!(gets_an_old_tune_once, |app| {
   // Shuffle, on from the start, may have picked and asked for this one then.
   let before = app.fetched().len();
   app.web(YACHTY, 200, &"sound");
   app.setting("incoming.tune").pick("yachty");
   assert_eq!(
      file(app.sound("call_ringing")).as_deref(),
      Some("incoming yachty.mp3")
   );
   app.setting("incoming.tune").pick("classic");
   assert_eq!(app.sound("call_ringing"), bundled("call_ringing"));
   app.setting("incoming.tune").pick("yachty");
   assert_eq!(
      file(app.sound("call_ringing")).as_deref(),
      Some("incoming yachty.mp3")
   );
   let asked = app
      .fetched()
      .into_iter()
      .skip(before)
      .filter(|url| url == YACHTY)
      .count();
   assert_eq!(asked, 1);
});

scenario!(leaves_discords_sound_when_a_tune_is_gone, |app| {
   app.web(CHAOS, 404, &"");
   app.setting("outgoing.tune").pick("winter");
   assert_eq!(app.sound("call_calling"), bundled("winter_call_calling"));
   app.setting("outgoing.tune").pick("chaos");
   assert_eq!(app.sound("call_calling"), None);
   assert_eq!(
      app.toasts().last().map(String::as_str),
      Some("Couldn't get the Chaos ringtone.")
   );
});
