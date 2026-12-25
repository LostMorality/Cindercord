use std::{
   cell::{
      Cell,
      RefCell,
   },
   rc::Rc,
};

use sunbird::plugin::{
   http::{
      Method,
      Request,
      fetch,
   },
   json::Value,
   sounds::{
      SoundSource,
      keep_file,
      kept_files,
      preview,
      stop_preview,
   },
   surfaces::call,
   ui::UiError,
};
use sunbird_sdk::{
   AudioOp,
   Surface,
};

use crate::sunbird;

/// A sound file, loaded once.
struct Clip {
   url:   String,
   /// The name it is kept under, like `osu-key-caps.mp3`.
   name:  String,
   /// The file as a `data:` address.
   data:  String,
   bytes: Vec<u8>,
}

thread_local! {
   static CLIPS: RefCell<Vec<Rc<Clip>>> = const { RefCell::new(Vec::new()) };
   /// Whether sounds have to play one at a time, as previews.
   static SINGLE: Cell<bool> = const { Cell::new(false) };
}

fn base64(bytes: &[u8]) -> String {
   const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let byte = |at: usize| u32::from(chunk.get(at).copied().unwrap_or(0));
      let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
      for at in 0..4 {
         out.push(if at <= chunk.len() {
            char::from(DIGITS[(bits >> (18 - 6 * at) & 63) as usize])
         } else {
            '='
         });
      }
   }
   out
}

fn loaded(url: &str) -> Option<Rc<Clip>> {
   CLIPS.with_borrow(|clips| clips.iter().find(|clip| clip.url == url).cloned())
}

/// Gets the file at `url`, from here on without asking for it again.
pub async fn load(url: &str) -> Result<(), String> {
   if loaded(url).is_some() {
      return Ok(());
   }
   let response = fetch(Request {
      method:  Method::Get,
      url:     url.to_owned(),
      headers: Vec::new(),
      body:    None,
   })
   .await?;
   if !(200..300).contains(&response.status) {
      return Err(format!("{url}: HTTP {}", response.status));
   }
   if loaded(url).is_some() {
      return Ok(());
   }
   let mut parts = url.rsplit('/');
   let file = parts.next().unwrap_or(url);
   let kind = if file.ends_with(".wav") { "wav" } else { "mpeg" };
   let clip = Clip {
      url:   url.to_owned(),
      name:  format!("{}-{file}", parts.next().unwrap_or_default()),
      data:  format!("data:audio/{kind};base64,{}", base64(&response.body)),
      bytes: response.body,
   };
   CLIPS.with_borrow_mut(|clips| clips.push(Rc::new(clip)));
   Ok(())
}

/// Starts the loaded file of `url` over whatever else plays, and returns the
/// host's id of the sound. `None` when it isn't loaded, or when this host
/// only has [`play_alone`].
pub fn play(url: &str, percent: f64) -> Result<Option<u64>, UiError> {
   let Some(clip) = loaded(url).filter(|_| !SINGLE.get()) else {
      return Ok(None);
   };
   let args = format!("{{\"url\":\"{}\",\"volume\":{percent}}}", clip.data);
   match call(Surface::Audio.name(), AudioOp::Play.name(), &args) {
      Ok(answer) => Ok(id_in(&answer)),
      Err(UiError::NotOnThisPlatform) => {
         SINGLE.set(true);
         Ok(None)
      },
      Err(err) => Err(err),
   }
}

/// The `id` of an answer or event of the audio surface.
pub fn id_in(json: &str) -> Option<u64> {
   Value::parse(json)?.get("id")?.unsigned()
}

pub fn stop(id: u64) {
   // Refused for a sound that just ended, which is fine.
   let _ = call(
      Surface::Audio.name(),
      AudioOp::Stop.name(),
      &format!("{{\"id\":{id}}}"),
   );
}

/// Whether the file of `url` is to be played with [`play_alone`].
pub fn alone(url: &str) -> bool {
   SINGLE.get() && loaded(url).is_some()
}

/// Plays the loaded file of `url` in place of the one before, and returns when
/// it ended or was cut off.
pub async fn play_alone(url: &str, percent: f64) -> Result<(), UiError> {
   let Some(clip) = loaded(url) else {
      return Ok(());
   };
   let kept = kept_files()?.into_iter().find(|file| file.name == clip.name);
   let file = match kept {
      Some(file) => file,
      None => keep_file(clip.name.clone(), clip.bytes.clone()).await?,
   };
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to 0..=100"
   )]
   let percent = percent.clamp(0.0, 100.0).round() as u8;
   preview(SoundSource::File(file.id), percent).await
}

pub fn stop_alone() {
   if SINGLE.get() {
      stop_preview();
   }
}
