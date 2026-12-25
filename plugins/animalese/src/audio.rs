use sunbird::plugin::{
   sounds::{
      SoundSource,
      delete_file,
      keep_file,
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

/// Plays `wav` at `volume`, 0 to 1, over what else plays. A host from before
/// that worked everywhere has a new one cut off the one before.
pub async fn play(wav: Vec<u8>, volume: f64) -> Result<(), UiError> {
   let percent = (volume * 100.0).clamp(0.0, 100.0);
   let args = format!(
      "{{\"url\":\"data:audio/wav;base64,{}\",\"volume\":{percent}}}",
      base64(&wav)
   );
   match call(Surface::Audio.name(), AudioOp::Play.name(), &args) {
      Err(UiError::NotOnThisPlatform) => {},
      played => return played.map(|_| ()),
   }
   let file = keep_file("animalese.wav".to_owned(), wav).await?;
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to 0..=100"
   )]
   let played = preview(SoundSource::File(file.id.clone()), percent.round() as u8).await;
   let deleted = delete_file(&file.id);
   played.and(deleted)
}
