use phoenix_runtime::{
   SoundSource,
   UiRefusal,
};
use plugin_harness::scenario;

fn shown(key: &str) -> bool {
   phoenix_runtime::plugins()
      .into_iter()
      .find(|plugin| plugin.name == "custom-sounds")
      .expect("custom-sounds runs")
      .settings
      .iter()
      .any(|setting| setting.key == key)
}

fn bundled(name: &str) -> Option<SoundSource> {
   Some(SoundSource::Bundled(name.to_owned()))
}

scenario!(changes_only_the_enabled_sound, |app| {
   assert!(!shown("message1.volume"));
   app.setting("message1.on").switch(true);
   assert_eq!(app.sound("message1"), None);
   app.setting("message1.volume").number(40.0);
   assert_eq!(app.sound("message1"), bundled("message1"));
   assert_eq!(app.sound_volume("message1"), Some(40));
   assert_eq!(app.sound("call_ringing"), None);
   app.setting("message1.source").pick("halloween_message1");
   assert_eq!(app.sound("message1"), bundled("halloween_message1"));
   app.setting("message1.on").switch(false);
   assert_eq!(app.sound("message1"), None);
   assert!(!shown("message1.volume"));
});

scenario!(plays_the_chosen_soundpack, |app| {
   app.setting("soundpack").pick("retro");
   assert_eq!(app.sound("message1"), bundled("bit_message1"));
   app.setting("soundpack").pick("winter_holiday");
   assert_eq!(app.sound("message1"), None);
   assert_eq!(app.sound("call_ringing"), bundled("winter_call_ringing"));
   app.setting("call_ringing.on").switch(true);
   app.setting("call_ringing.volume").number(10.0);
   assert_eq!(app.sound("call_ringing"), bundled("winter_call_ringing"));
   assert_eq!(app.sound_volume("call_ringing"), Some(10));
   app.setting("soundpack").pick("");
   assert_eq!(app.sound("call_ringing"), bundled("call_ringing"));
});

scenario!(uploads_keeps_and_deletes_a_file, |app| {
   app.setting("message1.on").switch(true);
   app.setting("message1.source").pick("custom");
   assert!(!shown("message1.delete"));
   app.setting("message1.upload").press();
   assert_eq!(app.sound("message1"), None);
   app.pick_sound(Err(UiRefusal::Failed));
   app.setting("message1.upload").press();
   assert_eq!(
      app.toasts().last().map(String::as_str),
      Some("Invalid file type. Please upload an audio file.")
   );
   app.pick_sound(Ok(true));
   app.setting("message1.upload").press();
   assert!(matches!(app.sound("message1"), Some(SoundSource::File(_))));
   app.turn(false);
   assert_eq!(app.sound("message1"), None);
   app.turn(true);
   assert!(matches!(app.sound("message1"), Some(SoundSource::File(_))));
   app.setting("message1.delete").press();
   assert_eq!(app.sound("message1"), None);
   assert!(!shown("message1.file"));
});

scenario!(search_and_reset, |app| {
   app.setting("search").text("RINGING");
   assert!(shown("call_ringing.on"));
   assert!(!shown("message1.on"));
   app.setting("call_ringing.on").switch(true);
   app.setting("call_ringing.volume").number(0.0);
   assert_eq!(app.sound_volume("call_ringing"), Some(0));
   app.setting("reset").press();
   assert_eq!(app.sound("call_ringing"), None);
   assert!(!shown("call_ringing.volume"));
   app.setting("search").text("");
   assert!(shown("message1.on"));
});
