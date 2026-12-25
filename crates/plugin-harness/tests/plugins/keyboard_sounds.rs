use std::time::Duration;

use plugin_harness::{
   App,
   Playing,
   Surface,
   scenario,
};

const SOUNDS: &str =
   "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/keyboardSounds";
const OPERA_GX: [&str; 4] = ["backspace.wav", "click1.wav", "click2.wav", "click3.wav"];
const OSU: [&str; 7] = [
   "key-delete.mp3",
   "key-confirm.mp3",
   "key-movement.mp3",
   "key-press-1.mp3",
   "key-press-2.mp3",
   "key-press-3.mp3",
   "key-press-4.mp3",
];
/// Set in the ids the runtime hands out.
const OWNED: u64 = 1 << 63;

/// How the plugin holds its keys, each with and without Shift: Backspace,
/// Enter, the arrows, then the rest.
#[derive(Clone, Copy)]
enum Key {
   Backspace      = 0,
   ShiftBackspace = 1,
   Enter          = 2,
   Arrow          = 4,
   LastArrow      = 11,
   Space          = 12,
   Letter         = 200,
}

fn urls(pack: &str, files: &[&str]) -> Vec<String> {
   files
      .iter()
      .map(|file| format!("{SOUNDS}/{pack}/{file}"))
      .collect()
}

fn serve(app: &App) {
   for (pack, files) in [("operagx", &OPERA_GX[..]), ("osu", &OSU[..])] {
      for (url, file) in urls(pack, files).iter().zip(files) {
         app.page_at(url, &format!("{pack}-{file}"));
      }
   }
}

/// Presses the key of shortcut `id` and has its sound play to the end. What
/// it played, by the name its file has as its content.
fn press_id(app: &App, id: u64) -> Option<String> {
   let sound = press_over(app, id)?;
   app.finish(&sound);
   Some(name(&sound))
}

/// [`press_id`] whose sound goes on.
fn press_over(app: &App, id: u64) -> Option<Playing> {
   let before = app.playing();
   phoenix_runtime::wasm_button_pressed(OWNED | id);
   app.elapse(Duration::ZERO);
   app.playing().into_iter().find(|sound| !before.contains(sound))
}

fn name(sound: &Playing) -> String {
   String::from_utf8(sound.file.clone()).expect("a name")
}

/// Takes away the sound files the plugin kept, and returns their names. It
/// keeps one again for each sound it plays on a host with no audio surface.
fn taken() -> Vec<String> {
   let platform = phoenix_runtime::platform().expect("a platform runs");
   platform
      .sound_files("keyboard-sounds")
      .expect("desktop keeps sounds")
      .into_iter()
      .map(|file| {
         platform
            .delete_sound_file("keyboard-sounds", &file.id)
            .expect("it was kept");
         file.name
      })
      .collect()
}

/// Presses keys by the ids the runtime gave their shortcuts.
struct Keyboard<'a> {
   app:   &'a App,
   first: u64,
}

impl<'a> Keyboard<'a> {
   /// Starts the plugin with its sounds there. Its first key is Backspace.
   fn start(app: &'a App) -> Self {
      app.offers(Surface::Audio);
      app.turn(false);
      serve(app);
      app.turn(true);
      let last = urls("operagx", &OPERA_GX).pop();
      app.wait_until("the sounds load", |app| app.fetched().last() == last.as_ref());
      let first = (0..2_000)
         .find(|&id| press_id(app, id).is_some())
         .expect("a key plays a sound");
      Self { app, first }
   }

   fn press(&self, key: Key) -> Option<String> {
      press_id(self.app, self.first + key as u64)
   }
}

fn is_click(sound: Option<&str>) -> bool {
   sound.is_some_and(|sound| sound.starts_with("operagx-click"))
}

scenario!(opera_gx_keys, |app| {
   let keyboard = Keyboard::start(app);
   assert_eq!(keyboard.press(Key::Backspace).as_deref(), Some("operagx-backspace.wav"));
   assert_eq!(keyboard.press(Key::ShiftBackspace).as_deref(), Some("operagx-backspace.wav"));
   assert!(is_click(keyboard.press(Key::Enter).as_deref()));
   assert_eq!(keyboard.press(Key::Arrow), None);
   assert_eq!(keyboard.press(Key::LastArrow), None);
   assert!(is_click(keyboard.press(Key::Space).as_deref()));
   assert!(is_click(keyboard.press(Key::Letter).as_deref()));
});

scenario!(osu_keys, |app| {
   let keyboard = Keyboard::start(app);
   app.setting("soundPack").pick("osu");
   assert_eq!(app.fetched().last(), urls("osu", &OSU).last());
   assert_eq!(keyboard.press(Key::Backspace).as_deref(), Some("osu-key-delete.mp3"));
   assert_eq!(keyboard.press(Key::Enter).as_deref(), Some("osu-key-confirm.mp3"));
   assert_eq!(keyboard.press(Key::Arrow).as_deref(), Some("osu-key-movement.mp3"));
   assert_eq!(keyboard.press(Key::LastArrow).as_deref(), Some("osu-key-movement.mp3"));
   let other = keyboard.press(Key::Space).expect("space plays a sound");
   assert!(other.starts_with("osu-key-press-"), "{other}");
   let loads = app.fetched().len();
   app.setting("soundPack").pick("operagx");
   app.setting("volume").number(50.0);
   assert_eq!(keyboard.press(Key::Arrow), None);
   assert_eq!(app.fetched().len(), loads, "a loaded sound was asked for again");
});

scenario!(the_last_sound_of_a_kind_is_freed, |app| {
   let keyboard = Keyboard::start(app);
   let heard = (0..200)
      .map(|_| keyboard.press(Key::Letter))
      .collect::<Vec<_>>();
   assert!(heard.iter().all(|sound| is_click(sound.as_deref())));
   assert!(heard.iter().any(|sound| sound.as_deref() != Some("operagx-click3.wav")));
   assert!(heard[150..].iter().all(|sound| sound.as_deref() == Some("operagx-click3.wav")));
   app.setting("volume").number(80.0);
   let fresh = (0..60).map(|_| keyboard.press(Key::Letter)).collect::<Vec<_>>();
   assert!(fresh.iter().any(|sound| sound.as_deref() != Some("operagx-click3.wav")));
});

scenario!(silent_until_loaded_and_when_off, |app| {
   assert_eq!(app.fetched(), urls("operagx", &OPERA_GX));
   assert!((0..2_000).all(|id| press_id(app, id).is_none()));
   let keyboard = Keyboard::start(app);
   app.turn(false);
   assert_eq!(keyboard.press(Key::Backspace), None);
});

scenario!(keys_sound_over_each_other, |app| {
   let keyboard = Keyboard::start(app);
   app.setting("volume").number(40.0);
   let letter = keyboard.first + Key::Letter as u64;
   let heard = (0..3)
      .map(|_| press_over(app, letter).expect("a click"))
      .collect::<Vec<_>>();
   assert_eq!(app.playing(), heard);
   assert!(heard.iter().all(|sound| (sound.volume - 40.0).abs() < 1e-9));
   app.turn(false);
   assert!(app.playing().is_empty(), "still clicking while off");
});

scenario!(keys_sound_one_at_a_time_on_an_older_host, |app| {
   app.turn(false);
   serve(app);
   app.turn(true);
   let last = urls("operagx", &OPERA_GX).pop();
   app.wait_until("the sounds load", |app| app.fetched().last() == last.as_ref());
   let kept = (0..2_000).find_map(|id| {
      phoenix_runtime::wasm_button_pressed(OWNED | id);
      app.elapse(Duration::ZERO);
      taken().pop()
   });
   assert_eq!(kept.as_deref(), Some("operagx-backspace.wav"));
   assert!(app.playing().is_empty());
});
