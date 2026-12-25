use std::{
   cell::RefCell,
   rc::Rc,
};

use sunbird::plugin::{
   http::{
      Method,
      Request,
      fetch,
   },
   sounds::{
      SoundSource,
      keep_file,
      kept_files,
      preview,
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
   url:   &'static str,
   /// The file as a `data:` address.
   data:  String,
   bytes: Vec<u8>,
}

thread_local! {
   static CLIPS: RefCell<Vec<Rc<Clip>>> = const { RefCell::new(Vec::new()) };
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
pub async fn load(url: &'static str) -> Result<(), String> {
   if loaded(url).is_some() {
      return Ok(());
   }
   let response = fetch(Request {
      method: Method::Get,
      url: url.to_owned(),
      headers: Vec::new(),
      body: None,
   })
   .await?;
   if !(200..300).contains(&response.status) {
      return Err(format!("{url}: HTTP {}", response.status));
   }
   if loaded(url).is_none() {
      let kind = if url.ends_with(".wav") { "wav" } else { "mpeg" };
      let data = format!("data:audio/{kind};base64,{}", base64(&response.body));
      CLIPS.with_borrow_mut(|clips| {
         clips.push(Rc::new(Clip {
            url,
            data,
            bytes: response.body,
         }));
      });
   }
   Ok(())
}

/// Plays the loaded file of `url` at `volume`, 0 to 1. Only Windows plays
/// sounds over each other; elsewhere a new one cuts off the one before.
pub async fn play(url: &str, volume: f64) -> Result<(), UiError> {
   let Some(clip) = loaded(url) else {
      return Ok(());
   };
   let percent = (volume * 100.0).clamp(0.0, 100.0);
   let args = format!("{{\"url\":\"{}\",\"volume\":{percent}}}", clip.data);
   match call(Surface::Audio.name(), AudioOp::Play.name(), &args) {
      Err(UiError::NotOnThisPlatform) => {},
      played => return played.map(|_| ()),
   }
   let name = url.rsplit('/').next().unwrap_or(url);
   let kept = kept_files()?.into_iter().find(|file| file.name == name);
   let file = match kept {
      Some(file) => file,
      None => keep_file(name.to_owned(), clip.bytes.clone()).await?,
   };
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to 0..=100"
   )]
   let percent = percent.round() as u8;
   preview(SoundSource::File(file.id), percent).await
}
