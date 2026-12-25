use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   entities::Message,
   host::defer,
   http::{
      Method,
      Request,
      fetch,
   },
   log::{
      Level,
      write,
   },
   sounds::{
      SoundSource,
      keep_file,
      kept_files,
      preview,
      stop_preview,
   },
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      Gesture,
      Mounted,
      add_double_tap,
      add_message_click,
   },
};

use sunbird_sdk::{
   Surface,
   WindowKind,
};

const CROISSANT: &str =
   "https://github.com/Equicord/Equibored/raw/main/sounds/equissant/croissant.mp3";
const FILE: &str = "croissant.mp3";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "amount",
      title = "Amount",
      description = "amount of clicks to trigger crossant",
      default = 10.0
   )]
   amount: f64,
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Task {
   Click,
   Load,
   Play,
}

enum Sound {
   Missing,
   /// `wanted` once a play is waiting for it.
   Loading {
      wanted: bool,
   },
   Ready(String),
}

thread_local! {
   static CLICKS: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// The clicks on messages, where the host tells of no others.
   static ON_MESSAGES: RefCell<Vec<Mounted>> = const { RefCell::new(Vec::new()) };
   static COUNT: Cell<u32> = const { Cell::new(0) };
   static SOUND: RefCell<Sound> = const { RefCell::new(Sound::Missing) };
   static PLAYING: Cell<bool> = const { Cell::new(false) };
}

/// Counts a click, and whether it is the one to play on. An amount of 0 never
/// comes round, as a remainder by it is no number.
fn count(amount: f64) -> bool {
   let clicks = COUNT.get().saturating_add(1);
   let due = f64::from(clicks) % amount == 0.0;
   COUNT.set(if due { 0 } else { clicks });
   due
}

fn clicked() {
   if count(Options::load().amount) {
      defer(Task::Play.into(), 0);
   }
}

async fn find_or_download() -> Result<String, String> {
   if let Ok(files) = kept_files()
      && let Some(file) = files.into_iter().find(|file| file.name == FILE)
   {
      return Ok(file.id);
   }
   let answer = fetch(Request {
      method:  Method::Get,
      url:     CROISSANT.to_owned(),
      headers: vec![],
      body:    None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if answer.status != 200 {
      return Err(format!("HTTP {}", answer.status));
   }
   keep_file(FILE.to_owned(), answer.body)
      .await
      .map(|file| file.id)
      .map_err(|err| err.name().to_owned())
}

/// Gets the sound unless it is here or on its way, and plays it when a click
/// asked for it meanwhile.
async fn load(wanted: bool) {
   let start = SOUND.with_borrow_mut(|sound| {
      match sound {
         Sound::Missing => {
            *sound = Sound::Loading { wanted };
            true
         },
         Sound::Loading { wanted: waiting } => {
            *waiting |= wanted;
            false
         },
         Sound::Ready(_) => false,
      }
   });
   if !start {
      return;
   }
   let (next, failed) = match find_or_download().await {
      Ok(id) => (Sound::Ready(id), false),
      Err(err) => {
         write(Level::Error, &format!("could not load the audio: {err}"));
         (Sound::Missing, true)
      },
   };
   let before = SOUND.replace(next);
   if !failed && matches!(before, Sound::Loading { wanted: true }) {
      defer(Task::Play.into(), 0);
   }
}

async fn play() {
   let id = SOUND.with_borrow(|sound| {
      match sound {
         Sound::Ready(id) => Some(id.clone()),
         _ => None,
      }
   });
   let Some(id) = id else {
      load(true).await;
      return;
   };
   // One that is still playing goes on rather than starting over.
   if PLAYING.replace(true) {
      return;
   }
   if let Err(err) = preview(SoundSource::File(id), 100).await {
      write(Level::Error, &format!("could not play audio: {}", err.name()));
   }
   PLAYING.set(false);
}

/// Counts the clicks on messages alone.
fn count_on_messages() -> Result<(), String> {
   let clicks = add_message_click(Task::Click.into())
      .map_err(|err| format!("no clicks to count: {}", err.name()))?;
   ON_MESSAGES.with_borrow_mut(|held| held.push(clicks));
   match add_double_tap(Task::Click.into()) {
      Ok(clicks) => ON_MESSAGES.with_borrow_mut(|held| held.push(clicks)),
      Err(err) => write(
         Level::Warn,
         &format!("the second click of a double click won't count: {}", err.name()),
      ),
   }
   Ok(())
}

struct Equissant;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [http, surfaces],
   tags: Task,
   description: "Crossant every specified amount of clicks :trolley:",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "SomeAspy, thororen",
)]
impl Plugin for Equissant {
   async fn init() -> Result<(), String> {
      let (area, kind) = (Surface::Window.name(), WindowKind::Click.name());
      match listen(Task::Click.into(), area, kind, "null") {
         Ok(clicks) => CLICKS.set(Some(clicks)),
         Err(err) => {
            write(
               Level::Info,
               &format!("only clicks on messages count: {}", err.name()),
            );
            count_on_messages()?;
         },
      }
      defer(Task::Load.into(), 0);
      Ok(())
   }

   fn stopping() {
      // Another plugin's sound is not ours to stop.
      if PLAYING.get() {
         stop_preview();
      }
   }

   async fn surface_event(_tag: Task, _area: String, _kind: String, _payload: String) {
      clicked();
   }

   fn message_clicked(_tag: Task, _message: &Message) -> bool {
      clicked();
      false
   }

   // The host tells of the first click of a double click as a single one.
   fn double_tapped(_tag: Task, _message: &Message) -> Option<Gesture> {
      clicked();
      None
   }

   async fn deferred(tag: Task, _id: u64) {
      match tag {
         Task::Load => load(false).await,
         Task::Play => play().await,
         Task::Click => {},
      }
   }
}
