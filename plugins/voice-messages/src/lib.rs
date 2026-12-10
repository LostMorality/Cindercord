use std::cell::RefCell;

use sunbird::plugin::{
   commands::{
      Command,
      CommandOption,
      CommandShape,
      Invocation,
      OptionKind,
      OptionValue,
      Outcome,
      declare_command,
   },
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   host::now,
   http::{
      Method as HttpMethod,
      Request as HttpRequest,
      fetch,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   types::Place,
};

const VOICE_MESSAGE_FLAG: u64 = 1 << 13;
const SUPPRESS_NOTIFICATIONS_FLAG: u64 = 1 << 12;
const WAVEFORM_MIN_BINS: usize = 32;
const WAVEFORM_MAX_BINS: usize = 256;
const WAVEFORM_BINS_PER_SECOND: f64 = 10.0;
const WAVEFORM_MAX_VALUE: f64 = 255.0;
const DISCORD_EPOCH: u64 = 1_420_070_400_000;
const UPLOAD_NAME: &str = "voice-message.ogg";

thread_local! {
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
}

struct Audio {
   duration: f64,
   waveform: String,
}

/// One Opus packet: where it starts on the timeline and how many bytes it
/// spent per millisecond, which tracks loudness closely enough for a waveform
/// since quiet and DTX frames come out tiny.
struct Frame {
   start_ms: f64,
   density:  f64,
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
   Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
   Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn read_i64(bytes: &[u8], at: usize) -> Option<i64> {
   Some(i64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// The packets of the first logical stream and its last granule position.
fn ogg_packets(bytes: &[u8]) -> Result<(Vec<Vec<u8>>, i64), String> {
   let mut packets = Vec::new();
   let mut current = Vec::new();
   let mut serial = None;
   let mut granule = -1_i64;
   let mut at = 0;
   while at + 27 <= bytes.len() {
      if &bytes[at..at + 4] != b"OggS" {
         return Err("the file is not an Ogg file".to_owned());
      }
      let page_granule = read_i64(bytes, at + 6).ok_or("a page header is cut off")?;
      let page_serial = read_u32(bytes, at + 14).ok_or("a page header is cut off")?;
      let segments = usize::from(bytes[at + 26]);
      let table = bytes
         .get(at + 27..at + 27 + segments)
         .ok_or("a page header is cut off")?;
      let mut data = at + 27 + segments;
      let ours = *serial.get_or_insert(page_serial) == page_serial;
      for &lace in table {
         let lace = usize::from(lace);
         let chunk = bytes.get(data..data + lace).ok_or("a page is cut off")?;
         if ours {
            current.extend_from_slice(chunk);
            if lace < 255 {
               packets.push(std::mem::take(&mut current));
            }
         }
         data += lace;
      }
      if ours && page_granule >= 0 {
         granule = granule.max(page_granule);
      }
      at = data;
   }
   if packets.is_empty() {
      return Err("the file is not an Ogg file".to_owned());
   }
   Ok((packets, granule))
}

/// Samples at 48 kHz in one Opus packet, from its TOC byte (RFC 6716 3.1).
fn opus_samples(packet: &[u8]) -> Option<u32> {
   let toc = *packet.first()?;
   let config = toc >> 3;
   let frame = match config {
      0..=11 => [480, 960, 1920, 2880][usize::from(config % 4)],
      12..=15 => [480, 960][usize::from(config % 2)],
      _ => [120, 240, 480, 960][usize::from(config % 4)],
   };
   let frames = match toc & 3 {
      0 => 1,
      1 | 2 => 2,
      _ => u32::from(*packet.get(1)? & 0x3F),
   };
   Some(frame * frames)
}

fn base64(bytes: &[u8]) -> String {
   const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let b = [
         chunk[0],
         chunk.get(1).copied().unwrap_or(0),
         chunk.get(2).copied().unwrap_or(0),
      ];
      let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
      out.push(TABLE[(n >> 18) as usize & 63] as char);
      out.push(TABLE[(n >> 12) as usize & 63] as char);
      out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
      out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
   }
   out
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   clippy::cast_precision_loss,
   reason = "bin counts and byte values are small and clamped"
)]
fn waveform(frames: &[Frame], duration: f64) -> String {
   let bins = ((duration * WAVEFORM_BINS_PER_SECOND).floor() as usize)
      .clamp(WAVEFORM_MIN_BINS.min(frames.len().max(1)), WAVEFORM_MAX_BINS);
   let total_ms = (duration * 1000.0).max(1.0);
   let mut sums = vec![0.0_f64; bins];
   let mut counts = vec![0_u32; bins];
   for frame in frames {
      let bin = ((frame.start_ms / total_ms * bins as f64) as usize).min(bins - 1);
      sums[bin] += frame.density;
      counts[bin] += 1;
   }
   let means = sums
      .iter()
      .zip(&counts)
      .map(|(sum, count)| if *count == 0 { 0.0 } else { sum / f64::from(*count) })
      .collect::<Vec<_>>();
   let floor = means
      .iter()
      .copied()
      .filter(|mean| *mean > 0.0)
      .fold(f64::INFINITY, f64::min);
   let peak = means.iter().copied().fold(0.0, f64::max);
   let span = peak - if floor.is_finite() { floor } else { 0.0 };
   let mut values = means
      .iter()
      .map(|mean| {
         if span <= 0.0 || *mean <= 0.0 {
            0.0
         } else {
            ((mean - floor) / span * WAVEFORM_MAX_VALUE).floor()
         }
      })
      .collect::<Vec<_>>();
   let max = values.iter().copied().fold(0.0, f64::max);
   if max > 0.0 {
      let easing = (100.0 * (max / WAVEFORM_MAX_VALUE).powi(3)).min(1.0);
      let ratio = 1.0 + (WAVEFORM_MAX_VALUE / max - 1.0) * easing;
      for value in &mut values {
         *value = (*value * ratio).floor().min(WAVEFORM_MAX_VALUE);
      }
   }
   base64(&values.iter().map(|value| *value as u8).collect::<Vec<_>>())
}

#[expect(clippy::cast_precision_loss, reason = "sample counts fit an f64")]
fn inspect(bytes: &[u8]) -> Result<Audio, String> {
   let (packets, granule) = ogg_packets(bytes)?;
   let head = &packets[0];
   if !head.starts_with(b"OpusHead") {
      return Err("the file is Ogg but not Opus audio".to_owned());
   }
   let pre_skip = read_u16(head, 10).ok_or("the Opus header is cut off")?;
   let mut frames = Vec::new();
   let mut samples = 0_u64;
   for packet in packets.iter().skip(2) {
      let Some(count) = opus_samples(packet) else {
         continue;
      };
      if count == 0 {
         continue;
      }
      let ms = f64::from(count) / 48.0;
      frames.push(Frame {
         start_ms: samples as f64 / 48.0,
         density:  packet.len() as f64 / ms,
      });
      samples += u64::from(count);
   }
   let counted = samples.saturating_sub(u64::from(pre_skip));
   let samples = if granule > 0 {
      u64::try_from(granule)
         .unwrap_or(0)
         .saturating_sub(u64::from(pre_skip))
   } else {
      counted
   };
   if samples == 0 || frames.is_empty() {
      return Err("the file has no audio in it".to_owned());
   }
   let duration = samples as f64 / 48_000.0;
   Ok(Audio {
      duration,
      waveform: waveform(&frames, duration),
   })
}

fn escape_json(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

async fn discord(method: WriteMethod, path: String, body: String) -> Result<String, String> {
   let response = send(Write {
      method,
      path,
      body: Some(body),
   })
   .await
   .map_err(|err| format!("Discord could not be reached ({err:?})"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("Discord answered HTTP {}", response.status));
   }
   Ok(response.body)
}

async fn send_voice(channel: u64, bytes: Vec<u8>, audio: &Audio, silent: bool) -> Result<(), String> {
   let size = bytes.len();
   let slot = discord(
      WriteMethod::Post,
      format!("/channels/{channel}/attachments"),
      format!(
         r#"{{"files":[{{"id":"0","filename":"{UPLOAD_NAME}","file_size":{size},"is_clip":false}}]}}"#
      ),
   )
   .await?;
   let slot = Value::parse(&slot)
      .and_then(|body| body.get("attachments")?.items().into_iter().next())
      .ok_or("Discord gave no upload slot")?;
   let url = slot
      .get("upload_url")
      .and_then(|url| url.text())
      .ok_or("Discord gave no upload URL")?;
   let uploaded = slot
      .get("upload_filename")
      .and_then(|name| name.text())
      .ok_or("Discord gave no upload name")?;

   let put = fetch(HttpRequest {
      method:  HttpMethod::Put,
      url,
      headers: vec![("Content-Type".to_owned(), "audio/ogg".to_owned())],
      body:    Some(bytes),
   })
   .await
   .map_err(|err| format!("the upload failed ({err:?})"))?;
   if !(200..300).contains(&put.status) {
      return Err(format!("the upload answered HTTP {}", put.status));
   }

   let flags = VOICE_MESSAGE_FLAG | if silent { SUPPRESS_NOTIFICATIONS_FLAG } else { 0 };
   let nonce = now().saturating_sub(DISCORD_EPOCH) << 22;
   let body = format!(
      r#"{{"flags":{flags},"channel_id":"{channel}","content":"","nonce":"{nonce}","sticker_ids":[],"type":0,"attachments":[{{"id":"0","filename":"{UPLOAD_NAME}","uploaded_filename":{},"duration_secs":{},"waveform":"{}"}}]}}"#,
      escape_json(&uploaded),
      audio.duration,
      audio.waveform,
   );
   discord(WriteMethod::Post, format!("/channels/{channel}/messages"), body).await?;
   Ok(())
}

fn shape() -> CommandShape {
   CommandShape::Options(vec![
      CommandOption {
         name: "file".to_owned(),
         description: "An Ogg Opus audio file (.ogg / .opus)".to_owned(),
         kind: OptionKind::Attachment,
         required: true,
         ..Default::default()
      },
      CommandOption {
         name: "silent".to_owned(),
         description: "Send without a notification".to_owned(),
         kind: OptionKind::Boolean,
         required: false,
         ..Default::default()
      },
   ])
}

struct VoiceMessages;

#[sunbird_sdk::plugin(
   grants: [discord_write, http],
   description: "Sends an Ogg Opus audio file as a voice message with /voicemessage",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for VoiceMessages {
   async fn init() -> Result<(), String> {
      let command = declare_command(
         0,
         "voicemessage",
         "Send an audio file as a voice message",
         None,
         &shape(),
      )
      .map_err(|err| format!("{err:?}"))?;
      COMMAND.set(Some(command));
      Ok(())
   }

   async fn invoked(_tag: u32, invocation: Invocation, place: Place) -> Outcome {
      let Some(channel) = place.channel else {
         return Outcome::Reply("Run this in a channel.".to_owned());
      };
      let mut file = None;
      let mut silent = false;
      for argument in invocation.arguments {
         match (argument.name.as_str(), argument.value) {
            ("file", OptionValue::Attachment(given)) => file = Some(given),
            ("silent", OptionValue::Boolean(value)) => silent = value,
            _ => {},
         }
      }
      let Some(file) = file else {
         return Outcome::Reply("Pick an audio file to send.".to_owned());
      };
      let audio = match inspect(&file.bytes) {
         Ok(audio) => audio,
         Err(err) => {
            return Outcome::Reply(format!(
               "Can't send {}: {err}. Voice messages need Ogg Opus audio.",
               file.filename
            ));
         },
      };
      match send_voice(channel, file.bytes, &audio, silent).await {
         Ok(()) => Outcome::None,
         Err(err) => {
            write(Level::Warn, &format!("sending a voice message: {err}"));
            Outcome::Reply(format!("Failed to send the voice message: {err}"))
         },
      }
   }
}
