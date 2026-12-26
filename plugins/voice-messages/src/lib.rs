mod permissions;

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::ui_handler::Event;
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
   files,
   host::{
      now,
      running_on,
      sleep,
   },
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
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
      Platform,
   },
   ui::{
      Action,
      Align,
      BoxStyle,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Justify,
      Label,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Space,
      Stack,
      UiError,
      add_menu_action,
      open_dialog,
      toast,
   },
};

const VOICE_MESSAGE_FLAG: u64 = 1 << 13;
const SUPPRESS_NOTIFICATIONS_FLAG: u64 = 1 << 12;
const WAVEFORM_MIN_BINS: usize = 32;
const WAVEFORM_MAX_BINS: usize = 256;
const WAVEFORM_BINS_PER_SECOND: f64 = 10.0;
const WAVEFORM_MAX_VALUE: f64 = 255.0;
const DISCORD_EPOCH: u64 = 1_420_070_400_000;
const UPLOAD_NAME: &str = "voice-message.ogg";

/// What Discord is told of audio that could not be read.
const DEFAULT_WAVEFORM: [u8; 9] = [0; 9];
const DEFAULT_DURATION: f64 = 1.0;
const CONVERTER: &str = "https://convertio.co/mp3-opus/";
/// The most often a file is asked how long it is, ten times a second.
const MEASURES: u32 = 50;
const TICK_MS: u32 = 100;
/// The extensions the file picker offers and what each one's type is.
const AUDIO: [(&str, &str); 12] = [
   ("ogg", "audio/ogg"),
   ("oga", "audio/ogg"),
   ("opus", "audio/ogg"),
   ("mp3", "audio/mpeg"),
   ("wav", "audio/wav"),
   ("m4a", "audio/x-m4a"),
   ("aac", "audio/aac"),
   ("flac", "audio/flac"),
   ("weba", "audio/webm"),
   ("webm", "audio/webm"),
   ("wma", "audio/x-ms-wma"),
   ("aiff", "audio/aiff"),
];
/// The preview's waveform.
const BARS: usize = 60;
const BAR_LEAST: u32 = 3;
const BAR_MOST: u32 = 24;

/// Node tags in the recorder.
const TAG_ROOT: u32 = 1;
const TAG_RECORD: u32 = 2;
const TAG_PREVIEW: u32 = 3;
const TAG_STATIC: u32 = 4;
const TAG_MENU: u32 = 5;
const TAG_SEND: u32 = 6;
const TAG_UPLOAD: u32 = 8;
/// `deferred`: reads what the account may do in a channel.
const TAG_ROOM: u32 = 7;
/// The row in the chat bar's plus menu.
const TAG_ATTACH: u32 = 9;
const ATTACH_ROW: &str = "vc-send-vmsg";
const ATTACH_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" d="M14.99 11C14.99 12.66 13.66 14 12 14C10.34 14 9 12.66 9 11V5C9 3.34 10.34 2 12 2C13.66 2 15 3.34 15 5L14.99 11ZM12 16.1C14.76 16.1 17.3 14 17.3 11H19C19 14.42 16.28 17.24 13 17.72V22H11V17.72C7.72 17.23 5 14.41 5 11H6.7C6.7 14 9.24 16.1 12 16.1Z"/></svg>"#;
const SEND: &str = "Send Voice Message";
/// Listener tags for the `audio` surface.
const LISTEN_LEVEL: u32 = 1;
const LISTEN_ENDED: u32 = 2;
const LISTEN_FAILED: u32 = 3;

/// Send Messages and Send Voice Messages.
const SENDS_VOICE: u64 = 1 << 11 | 1 << 46;
/// The channel types nothing is sent in: categories, directories, forums and
/// media channels.
const UNSENDABLE: [u64; 4] = [4, 14, 15, 16];

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "noiseSuppression",
      title = "Noise Suppression",
      description = "Noise Suppression",
      default = true
   )]
   noise_suppression: bool,
   #[setting(
      key = "echoCancellation",
      title = "Echo Cancellation",
      description = "Echo Cancellation",
      default = true
   )]
   echo_cancellation: bool,
}

thread_local! {
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static MENU: RefCell<Option<Action>> = const { RefCell::new(None) };
   static ATTACH: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
   /// Set while `record-start` or `record-stop` runs, so a second press waits its turn.
   static BUSY: Cell<bool> = const { Cell::new(false) };
   /// Counts the recordings and files taken, so a slow answer never lands on a later one.
   static TAKES: Cell<u64> = const { Cell::new(0) };
   /// Counts the recorders opened, so a picked file never lands in a later one.
   static OPENED: Cell<u64> = const { Cell::new(0) };
}

/// A finished recording or an uploaded file.
struct Take {
   number: u64,
   mime:   String,
   bytes:  Vec<u8>,
   audio:  Audio,
   /// Why the file's audio could not be read. It can be sent all the same.
   error:  Option<String>,
   /// Set while the file's length is looked up, which sending waits for.
   timing: bool,
}

impl Take {
   fn new(mime: String, bytes: Vec<u8>, audio: Audio) -> Self {
      let number = TAKES.get() + 1;
      TAKES.set(number);
      Self {
         number,
         mime,
         bytes,
         audio,
         error: None,
         timing: false,
      }
   }
}

/// What the preview shows of a take.
struct Player {
   /// The play or pause sign.
   sign:   Node,
   time:   Node,
   bars:   Vec<(Node, u32)>,
   /// How many bars are drawn as played.
   played: usize,
}

/// The recorder for one channel.
struct Recorder {
   number:     u64,
   _mounted:   Mounted,
   _footer:    Node,
   channel:    u64,
   record:     Node,
   send:       Node,
   /// Holds the preview, swapped as it changes.
   preview:    (Node, Option<Node>),
   /// The running recording's time.
   timer:      Option<Node>,
   player:     Option<Player>,
   /// The running recording's audio id and when it started.
   recording:  Option<(u64, u64)>,
   /// The playing preview's audio id.
   playing:    Option<u64>,
   take:       Option<Take>,
   _listeners: Vec<Listener>,
}

impl Recorder {
   /// Whether the take can go out. Not during another recording, which sending
   /// the take before it would throw away.
   fn can_send(&self) -> bool {
      self.recording.is_none() && self.take.as_ref().is_some_and(|take| !take.timing)
   }
}

struct Audio {
   /// In seconds.
   duration: f64,
   waveform: Vec<u8>,
}

impl Default for Audio {
   fn default() -> Self {
      Self {
         duration: DEFAULT_DURATION,
         waveform: DEFAULT_WAVEFORM.to_vec(),
      }
   }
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

fn unbase64(text: &str) -> Option<Vec<u8>> {
   fn value(c: u8) -> Option<u32> {
      Some(u32::from(match c {
         b'A'..=b'Z' => c - b'A',
         b'a'..=b'z' => c - b'a' + 26,
         b'0'..=b'9' => c - b'0' + 52,
         b'+' => 62,
         b'/' => 63,
         _ => return None,
      }))
   }
   let text = text.trim_end_matches('=').as_bytes();
   let mut out = Vec::with_capacity(text.len() * 3 / 4);
   for chunk in text.chunks(4) {
      if chunk.len() < 2 {
         return None;
      }
      let mut n = 0;
      for (at, &c) in chunk.iter().enumerate() {
         n |= value(c)? << (18 - 6 * at);
      }
      let [_, a, b, c] = n.to_be_bytes();
      out.push(a);
      if chunk.len() > 2 {
         out.push(b);
      }
      if chunk.len() > 3 {
         out.push(c);
      }
   }
   Some(out)
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   clippy::cast_precision_loss,
   reason = "bin counts and byte values are small and clamped"
)]
fn waveform(frames: &[Frame], duration: f64) -> Vec<u8> {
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
   values.iter().map(|value| *value as u8).collect()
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

/// Takes the reply open in `channel`, closing it, as the body's
/// `message_reference`.
fn reply_in(channel: u64) -> String {
   let open = || {
      let draft = Value::parse(&call("composer", "get-draft", "{}").ok()?)?;
      let here = draft.get("channel")?;
      let here = here.unsigned().or_else(|| here.text()?.parse().ok())?;
      let message = draft.get("reply")?.get("message")?.text()?;
      (here == channel)
         .then(|| message.parse::<u64>().ok())
         .flatten()
   };
   open().map_or_else(
      || "null".to_owned(),
      |message| {
         // Clients before loader 2026.12.25.1200 leave it open.
         let _ = call("composer", "set-reply", r#"{"open":false}"#);
         format!(r#"{{"channel_id":"{channel}","message_id":"{message}"}}"#)
      },
   )
}

async fn send_voice(
   channel: u64,
   bytes: Vec<u8>,
   audio: &Audio,
   silent: bool,
) -> Result<(), String> {
   // The reply that is open now, not the one open once the file is up.
   let reference = reply_in(channel);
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
      r#"{{"flags":{flags},"channel_id":"{channel}","content":"","nonce":"{nonce}","sticker_ids":[],"type":0,"attachments":[{{"id":"0","filename":"{UPLOAD_NAME}","uploaded_filename":{},"duration_secs":{},"waveform":"{}"}}],"message_reference":{reference}}}"#,
      escape_json(&uploaded),
      audio.duration,
      base64(&audio.waveform),
   );
   discord(WriteMethod::Post, format!("/channels/{channel}/messages"), body).await?;
   Ok(())
}

fn ui<T>(result: Result<T, UiError>) -> Result<T, String> {
   result.map_err(|err| err.name().to_owned())
}

fn plain_box() -> BoxStyle {
   BoxStyle {
      row:          false,
      gap:          0,
      align:        Align::Stretch,
      justify:      Justify::Start,
      wrap:         false,
      fill:         true,
      width:        None,
      min_width:    None,
      max_width:    None,
      height:       None,
      padding:      (0, 0),
      margin:       (0, 0),
      background:   None,
      border:       None,
      border_width: 0,
      radius:       0,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   }
}

fn label(text: &str, size: u32, weight: u32, color: &str, opacity: f32) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity,
      clip: false,
   }
}

fn text_node(
   text: &str,
   size: u32,
   weight: u32,
   color: &str,
   opacity: f32,
) -> Result<Node, UiError> {
   Node::create_label(TAG_STATIC, &label(text, size, weight, color, opacity))
}

fn button(label: &str, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style: ButtonStyle::Primary,
      active: false,
      disabled,
   })
}

/// `m:ss`, as the original's timer shows.
fn clock(ms: u64) -> String {
   let seconds = ms / 1000;
   format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn time_label(ms: u64) -> Label {
   label(&clock(ms), 13, 400, "text-default", 0.8)
}

fn audio_id(answer: &str) -> Option<u64> {
   Value::parse(answer)?.get("id")?.unsigned()
}

fn with_recorder<T>(update: impl FnOnce(&mut Recorder) -> T) -> Option<T> {
   RECORDER.with_borrow_mut(|recorder| recorder.as_mut().map(update))
}

/// The rounded bar a preview is drawn in.
fn pill(gap: u32) -> Result<Node, UiError> {
   Node::create_box(TAG_STATIC, &BoxStyle {
      row: true,
      gap,
      align: Align::Center,
      height: Some(48),
      padding: (16, 0),
      background: Some("background-base-lower".to_owned()),
      radius: 24,
      ..plain_box()
   })
}

/// The preview before a take and while one records, and its time.
fn idle(recording: bool) -> Result<(Node, Node), UiError> {
   let bar = pill(8)?;
   let dot = if recording {
      "status-danger"
   } else {
      "control-secondary-background-default"
   };
   bar.insert(
      &Node::create_box(TAG_STATIC, &BoxStyle {
         fill: false,
         width: Some(16),
         min_width: Some(16),
         height: Some(16),
         background: Some(dot.to_owned()),
         radius: 8,
         ..plain_box()
      })?,
      None,
   );
   let time = Node::create_label(TAG_STATIC, &time_label(0))?;
   bar.insert(&time, None);
   let middle = Node::create_box(TAG_STATIC, &BoxStyle {
      row: true,
      justify: Justify::Center,
      ..plain_box()
   })?;
   let words = if recording { "RECORDING" } else { "----" };
   middle.insert(&text_node(words, 16, 600, "text-default", 0.5)?, None);
   bar.insert(&middle, None);
   Ok((bar, time))
}

fn bar_style(height: u32, played: bool) -> BoxStyle {
   BoxStyle {
      fill: false,
      width: Some(3),
      height: Some(height),
      background: Some(if played { "text-default" } else { "text-muted" }.to_owned()),
      radius: 1,
      ..plain_box()
   }
}

fn sign(playing: bool) -> Component {
   Component::Icon(Icon::Mana(
      if playing { "Pause" } else { "Play" }.to_owned(),
   ))
}

/// The heights of the preview's bars for `waveform`.
fn bar_heights(waveform: &[u8]) -> Vec<u32> {
   let width = waveform.len().clamp(1, BARS);
   (0..width)
      .map(|column| {
         let from = column * waveform.len() / width;
         let to = ((column + 1) * waveform.len() / width).max(from + 1);
         let peak = waveform
            .get(from..to)
            .and_then(|bins| bins.iter().max())
            .map_or(0, |bin| u32::from(*bin));
         BAR_LEAST + peak * (BAR_MOST - BAR_LEAST) / 255
      })
      .collect()
}

/// A take's preview: play or pause, the waveform and the length.
fn player(audio: &Audio) -> Result<(Node, Player), UiError> {
   let bar = pill(12)?;
   let press = Node::create_box(TAG_PREVIEW, &BoxStyle {
      row: true,
      align: Align::Center,
      justify: Justify::Center,
      fill: false,
      width: Some(32),
      height: Some(32),
      background: Some("brand-500".to_owned()),
      radius: 16,
      pressable: true,
      ..plain_box()
   })?;
   let icon = Node::create(TAG_STATIC, &sign(false))?;
   icon.set_active_color(Some(0xFF_FFFF))?;
   press.insert(&icon, None);
   bar.insert(&press, None);
   let wave = Node::create_box(TAG_STATIC, &BoxStyle {
      row: true,
      gap: 2,
      align: Align::Center,
      ..plain_box()
   })?;
   let bars = bar_heights(&audio.waveform)
      .into_iter()
      .map(|height| {
         let node = Node::create_box(TAG_STATIC, &bar_style(height, false))?;
         wave.insert(&node, None);
         Ok((node, height))
      })
      .collect::<Result<Vec<_>, UiError>>()?;
   bar.insert(&wave, None);
   let time = Node::create_label(TAG_STATIC, &time_label(millis(audio.duration)))?;
   bar.insert(&time, None);
   Ok((bar, Player {
      sign: icon,
      time,
      bars,
      played: 0,
   }))
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "a length in seconds is positive and small"
)]
fn millis(seconds: f64) -> u64 {
   (seconds * 1000.0) as u64
}

/// What the original warns with for a file that isn't Ogg.
fn warning(mime: &str) -> Result<Node, UiError> {
   let card = Node::create_box(TAG_STATIC, &BoxStyle {
      gap: 8,
      margin: (16, 0),
      padding: (16, 16),
      background: Some("background-feedback-mod-warning".to_owned()),
      border: Some("background-feedback-warning".to_owned()),
      border_width: 1,
      radius: 8,
      ..plain_box()
   })?;
   let color = "text-feedback-warning";
   let lines = [
      (
         format!(
            "Voice Messages have to be OggOpus to be playable on iOS. This file is `{mime}` so it \
             will not be playable on iOS."
         ),
         format!(
            "Voice Messages have to be OggOpus to be playable on iOS. This file is {mime} so it \
             will not be playable on iOS."
         ),
      ),
      (
         format!(
            "To fix it, first convert it to OggOpus, for example using the [convertio web \
             converter]({CONVERTER})"
         ),
         format!(
            "To fix it, first convert it to OggOpus, for example using the convertio web \
             converter ({CONVERTER})"
         ),
      ),
   ];
   for (markup, plain) in lines {
      let line = Node::create_message_text(TAG_STATIC, &markup, Some(color), None)
         .or_else(|_| text_node(&plain, 14, 400, color, 1.0))?;
      card.insert(&line, None);
   }
   Ok(card)
}

/// Draws the preview for what the recorder holds now.
fn show_preview(recorder: &mut Recorder) -> Result<(), UiError> {
   let body = Node::create_box(TAG_STATIC, &plain_box())?;
   recorder.timer = None;
   recorder.player = None;
   match &recorder.take {
      Some(Take {
         error: Some(error), ..
      }) => {
         let why = format!("Failed to parse selected audio file: {error}");
         body.insert(
            &text_node(&why, 14, 400, "text-feedback-critical", 1.0)?,
            None,
         );
      },
      Some(take) if recorder.recording.is_none() => {
         let (bar, shown) = player(&take.audio)?;
         body.insert(&bar, None);
         recorder.player = Some(shown);
      },
      _ => {
         let (bar, time) = idle(recorder.recording.is_some())?;
         body.insert(&bar, None);
         recorder.timer = Some(time);
      },
   }
   if let Some(take) = recorder
      .take
      .as_ref()
      .filter(|take| take.mime != "audio/ogg")
   {
      body.insert(&warning(&take.mime)?, None);
   }
   if let Some(old) = recorder.preview.1.take() {
      recorder.preview.0.remove(&old);
   }
   recorder.preview.0.insert(&body, None);
   recorder.preview.1 = Some(body);
   Ok(())
}

/// Draws the recorder again after something in it changed.
fn refresh(recorder: &mut Recorder) {
   let record = if recorder.recording.is_some() {
      "Stop recording"
   } else {
      "Start recording"
   };
   let drawn = recorder
      .record
      .update(&button(record, false))
      .and_then(|()| {
         recorder
            .send
            .update(&button("Send", !recorder.can_send()))
      })
      .and_then(|()| show_preview(recorder));
   if let Err(err) = drawn {
      write(
         Level::Warn,
         &format!("drawing the recorder: {}", err.name()),
      );
   }
}

/// Opens the recorder for `channel`, like the original's Record Voice Message
/// modal.
fn open_recorder(channel: u64) -> Result<(), String> {
   close_recorder();
   let root = ui(Node::create_box(TAG_ROOT, &plain_box()))?;
   let controls = ui(Node::create_box(TAG_STATIC, &BoxStyle {
      row: true,
      gap: 8,
      margin: (0, 16),
      ..plain_box()
   }))?;
   let record = ui(Node::create(TAG_RECORD, &button("Start recording", false)))?;
   let upload = ui(Node::create(TAG_UPLOAD, &button("Upload File", false)))?;
   for button in [&record, &upload] {
      // A third of the dialog each, the last one left empty.
      let cell = ui(Node::create_box(TAG_STATIC, &BoxStyle {
         width: Some(138),
         fill: false,
         ..plain_box()
      }))?;
      cell.insert(button, None);
      controls.insert(&cell, None);
   }
   root.insert(&controls, None);
   let heading = ui(Node::create_box(TAG_STATIC, &BoxStyle {
      margin: (0, 8),
      ..plain_box()
   }))?;
   heading.insert(
      &ui(text_node("Preview", 16, 500, "text-default", 1.0))?,
      None,
   );
   root.insert(&heading, None);
   let preview = ui(Node::create_box(TAG_STATIC, &plain_box()))?;
   root.insert(&preview, None);

   let footer = ui(Node::create(
      TAG_STATIC,
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   ))?;
   let send = ui(Node::create(TAG_SEND, &button("Send", true)))?;
   footer.insert(&send, None);

   // Only Windows records, and a file can be sent without the levels.
   let listeners = [
      (LISTEN_LEVEL, "record-level"),
      (LISTEN_ENDED, "playback-ended"),
      (LISTEN_FAILED, "playback-error"),
   ]
   .into_iter()
   .filter_map(|(tag, kind)| {
      listen(tag, "audio", kind, "null")
         .inspect_err(|err| write(Level::Info, &format!("no {kind}: {}", err.name())))
         .ok()
   })
   .collect();
   let mounted = ui(open_dialog(
      &Dialog {
         title:    "Record Voice Message".to_owned(),
         subtitle: None,
         size:     DialogSize::Small,
      },
      &root,
      Some(&footer),
   ))?;
   let number = OPENED.get() + 1;
   OPENED.set(number);
   let mut recorder = Recorder {
      number,
      _mounted: mounted,
      _footer: footer,
      channel,
      record,
      send,
      preview: (preview, None),
      timer: None,
      player: None,
      recording: None,
      playing: None,
      take: None,
      _listeners: listeners,
   };
   ui(show_preview(&mut recorder))?;
   RECORDER.set(Some(recorder));
   Ok(())
}

/// Stops whatever the recorder runs and forgets it.
fn close_recorder() {
   let Some(recorder) = RECORDER.take() else {
      return;
   };
   if let Some((id, _)) = recorder.recording {
      let discarded = call("audio", "record-stop", &format!("{{\"id\":{id}}}"));
      if let Err(err) = discarded {
         write(Level::Warn, &format!("stopping the recording: {}", err.name()));
      }
   }
   if let Some(id) = recorder.playing {
      stop_sound(id);
   }
}

fn stop_sound(id: u64) {
   let _ = call("audio", "stop", &format!("{{\"id\":{id}}}"));
}

/// Shows the first `played` bars as played and `time` beside them.
fn show_progress(player: &mut Player, played: usize, time: u64) {
   let (from, to) = (player.played.min(played), player.played.max(played));
   for (node, height) in player.bars.get(from..to).unwrap_or_default() {
      let _ = node.update_box(&bar_style(*height, played > player.played));
   }
   player.played = played;
   let _ = player.time.update_label(&time_label(time));
}

fn stop_preview(recorder: &mut Recorder) {
   if let Some(id) = recorder.playing.take() {
      stop_sound(id);
   }
   if let (Some(player), Some(take)) = (&mut recorder.player, &recorder.take) {
      let _ = player.sign.update(&sign(false));
      show_progress(player, 0, millis(take.audio.duration));
   }
}

fn toggle_recording() {
   if BUSY.replace(true) {
      return;
   }
   with_recorder(|recorder| {
      if let Some((id, _)) = recorder.recording.take() {
         stop_recording(recorder, id);
      } else {
         start_recording(recorder);
      }
      refresh(recorder);
   });
   BUSY.set(false);
}

fn start_recording(recorder: &mut Recorder) {
   stop_preview(recorder);
   let options = Options::load();
   let cleaned = format!(
      r#"{{"format":"ogg","noise_suppression":{},"echo_cancellation":{}}}"#,
      options.noise_suppression, options.echo_cancellation
   );
   let started = call("audio", "record-start", &cleaned)
      // Older hosts take no more than the format.
      .or_else(|_| call("audio", "record-start", r#"{"format":"ogg"}"#))
      .map_err(|err| err.name().to_owned())
      .and_then(|answer| audio_id(&answer).ok_or_else(|| "no id".to_owned()));
   match started {
      Ok(id) => recorder.recording = Some((id, now())),
      Err(err) => {
         write(Level::Warn, &format!("starting a recording: {err}"));
         toast("Failed to start recording");
      },
   }
}

fn stop_recording(recorder: &mut Recorder, id: u64) {
   match call(
      "audio",
      "record-stop",
      &format!("{{\"id\":{id},\"data\":true}}"),
   )
   .map_err(|err| err.name().to_owned())
   .and_then(|answer| recorded(&answer))
   {
      Ok(take) => recorder.take = Some(take),
      Err(err) => {
         write(Level::Warn, &format!("stopping a recording: {err}"));
         toast("Failed to finish recording");
      },
   }
}

/// The take in a `record-stop` answer.
fn recorded(answer: &str) -> Result<Take, String> {
   let answer = Value::parse(answer).ok_or("the recorder answered no JSON")?;
   let bytes = answer
      .get("data")
      .and_then(|data| unbase64(&data.text()?))
      .ok_or("the recording is too big to send")?;
   let ogg = answer
      .get("format")
      .and_then(|format| format.text())
      .as_deref()
      == Some("ogg");
   let waveform = answer
      .get("waveform")
      .map(|bins| {
         bins
            .items()
            .iter()
            .filter_map(|bin| bin.unsigned().and_then(|bin| u8::try_from(bin).ok()))
            .collect::<Vec<_>>()
      })
      .filter(|bins| !bins.is_empty())
      .ok_or("nothing was recorded")?;
   let ms = answer
      .get("duration_ms")
      .and_then(|ms| ms.number())
      .unwrap_or(0.0);
   let mime = if ogg { "audio/ogg" } else { "audio/wav" };
   Ok(Take::new(mime.to_owned(), bytes, Audio {
      duration: ms / 1000.0,
      waveform,
   }))
}

/// The type of the picked file, as a browser tells it from the name.
fn mime_of(name: &str) -> &'static str {
   let extension = name
      .rsplit('.')
      .next()
      .unwrap_or_default()
      .to_ascii_lowercase();
   AUDIO
      .iter()
      .find(|(known, _)| *known == extension)
      .map_or("audio/mpeg", |(_, mime)| *mime)
}

fn data_url(take: &Take) -> String {
   format!("data:{};base64,{}", take.mime, base64(&take.bytes))
}

/// How long the audio at `url` is in seconds, from starting it silently.
async fn measure(url: &str) -> Option<f64> {
   let args = format!("{{\"url\":{},\"volume\":0}}", escape_json(url));
   let id = audio_id(&call("audio", "play", &args).ok()?)?;
   let mut found = None;
   for _ in 0..MEASURES {
      sleep(TICK_MS).await;
      let Some(status) = call("audio", "status", &format!("{{\"id\":{id}}}"))
         .ok()
         .and_then(|status| Value::parse(&status))
      else {
         break;
      };
      found = status
         .get("duration_ms")
         .and_then(|ms| ms.number())
         .filter(|ms| *ms > 0.0)
         .map(|ms| ms / 1000.0);
      if found.is_some() || status.get("ended").and_then(|ended| ended.boolean()) == Some(true) {
         break;
      }
   }
   stop_sound(id);
   found
}

/// Takes a file from the disk in place of a recording.
async fn upload() {
   let Some(opened) = with_recorder(|recorder| recorder.number) else {
      return;
   };
   let extensions = AUDIO
      .iter()
      .map(|(name, _)| (*name).to_owned())
      .collect::<Vec<_>>();
   let file = match files::open("Upload File".to_owned(), extensions).await {
      Ok(Some(file)) => file,
      Ok(None) => return,
      Err(err) => {
         write(Level::Warn, &format!("picking a file: {err}"));
         return;
      },
   };
   let (audio, known) =
      inspect(&file.bytes).map_or_else(|_| (Audio::default(), false), |audio| (audio, true));
   let mut take = Take::new(mime_of(&file.name).to_owned(), file.bytes, audio);
   take.timing = !known;
   let (number, url) = (take.number, (!known).then(|| data_url(&take)));
   let taken = with_recorder(|recorder| {
      if recorder.number != opened {
         return false;
      }
      stop_preview(recorder);
      recorder.take = Some(take);
      refresh(recorder);
      true
   });
   let Some(url) = url.filter(|_| taken == Some(true)) else {
      return;
   };
   let length = measure(&url).await;
   with_recorder(|recorder| {
      let Some(take) = recorder.take.as_mut().filter(|take| take.number == number) else {
         return;
      };
      take.timing = false;
      match length {
         Some(length) => take.audio.duration = length,
         None => take.error = Some("Unable to decode audio data".to_owned()),
      }
      stop_preview(recorder);
      refresh(recorder);
   });
}

/// Plays the take from its start, or stops it, and draws how far it is.
async fn toggle_preview() {
   let started = with_recorder(|recorder| {
      if recorder.playing.is_some() {
         stop_preview(recorder);
         return None;
      }
      let take = recorder.take.as_ref()?;
      let args = format!(
         "{{\"url\":{},\"volume\":100}}",
         escape_json(&data_url(take))
      );
      let id = call("audio", "play", &args)
         .inspect_err(|err| write(Level::Warn, &format!("previewing: {}", err.name())))
         .ok()
         .and_then(|answer| audio_id(&answer))?;
      recorder.playing = Some(id);
      if let Some(player) = &recorder.player {
         let _ = player.sign.update(&sign(true));
      }
      Some(id)
   });
   let Some(id) = started.flatten() else {
      return;
   };
   loop {
      sleep(TICK_MS).await;
      let going = with_recorder(|recorder| {
         if recorder.playing != Some(id) {
            return false;
         }
         let status = call("audio", "status", &format!("{{\"id\":{id}}}"))
            .ok()
            .and_then(|status| Value::parse(&status))
            .filter(|status| status.get("ended").and_then(|ended| ended.boolean()) != Some(true));
         let (Some(status), Some(player), Some(take)) =
            (status, &mut recorder.player, &recorder.take)
         else {
            stop_preview(recorder);
            return false;
         };
         let at = status
            .get("position_ms")
            .and_then(|ms| ms.unsigned())
            .unwrap_or(0);
         let whole = millis(take.audio.duration).max(1);
         let bars = player.bars.len();
         let played = usize::try_from(at.min(whole) * bars as u64 / whole).unwrap_or(bars);
         show_progress(player, played, at);
         true
      });
      if going != Some(true) {
         return;
      }
   }
}

/// Closes the recorder and sends its take as a voice message.
async fn send_take() {
   let ready = with_recorder(|recorder| {
      if !recorder.can_send() {
         return None;
      }
      Some((recorder.channel, recorder.take.take()?))
   });
   let Some((channel, take)) = ready.flatten() else {
      return;
   };
   close_recorder();
   toast("Now sending voice message... Please be patient");
   if let Err(err) = send_voice(channel, take.bytes, &take.audio, false).await {
      write(Level::Warn, &format!("sending the voice message: {err}"));
      toast("Failed to upload voice message");
   }
}

/// A level event from the running recording, which keeps its time.
fn recording_level(payload: &str) {
   let Some(id) = audio_id(payload) else {
      return;
   };
   with_recorder(|recorder| {
      if let (Some((running, started)), Some(timer)) = (recorder.recording, &recorder.timer)
         && running == id
      {
         let _ = timer.update_label(&time_label(now().saturating_sub(started)));
      }
   });
}

/// The preview finished or failed on its own.
fn preview_over(payload: &str) {
   let Some(id) = audio_id(payload) else {
      return;
   };
   with_recorder(|recorder| {
      if recorder.playing == Some(id) {
         stop_preview(recorder);
      }
   });
}

fn shape() -> CommandShape {
   CommandShape::Options(vec![
      CommandOption {
         name: "file".to_owned(),
         description: "An Ogg Opus audio file (.ogg / .opus), or leave it out to record".to_owned(),
         kind: OptionKind::Attachment,
         required: false,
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

/// Whether a voice message can be sent in `channel`. Before the first answer
/// the row stays off on desktop, which asks again while the menu is open.
fn sends_voice(channel: u64) -> bool {
   permissions::room(TAG_ROOM, channel).map_or_else(
      || matches!(running_on(), Platform::Android | Platform::Ios),
      |room| room.kind.is_none_or(|kind| !UNSENDABLE.contains(&kind)) && room.allows(SENDS_VOICE),
   )
}

fn record_in(channel: u64) {
   if let Err(err) = open_recorder(channel) {
      write(Level::Warn, &format!("opening the recorder: {err}"));
      toast(&format!("Couldn't open the recorder: {err}"));
   }
}

/// Listens for the chat bar's plus menu, where the host has it.
fn listen_attach() -> Vec<Listener> {
   ["rows", "pressed"]
      .into_iter()
      .map(|kind| {
         listen(TAG_ATTACH, "menus", kind, r#"{"target":"channel-attach"}"#)
            .inspect_err(|err| write(Level::Info, &format!("no plus menu row: {}", err.name())))
            .ok()
      })
      .collect::<Option<_>>()
      .unwrap_or_default()
}

/// The channel of the plus menu in `payload`.
fn attach_channel(payload: &Value) -> Option<u64> {
   payload.get("context")?.get("channel_id")?.unsigned()
}

struct VoiceMessages;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [discord_write, files, gateway, http, surfaces],
   description: "Allows you to send voice messages like on mobile. To do so, right click the upload button and click Send Voice Message",
   version: "0.5.0",
   author: "Ven, Vap, Nickyux",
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
      let attach = listen_attach();
      if !attach.is_empty() {
         ATTACH.set(attach);
         return Ok(());
      }
      match add_menu_action(TAG_MENU, MenuTarget::Channel, &MenuAction {
         row:         Choice {
            label:  SEND.to_owned(),
            icon:   Some(Icon::Mana("Microphone".to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      }) {
         Ok(action) => MENU.set(Some(action)),
         Err(err) => write(Level::Info, &format!("no channel menu row: {}", err.name())),
      }
      Ok(())
   }

   fn menu_action_visible(tag: u32, _target: MenuTarget, id: u64) -> bool {
      tag == TAG_MENU && sends_voice(id)
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == TAG_ROOM {
         permissions::learn(id).await;
      }
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      if tag == TAG_MENU {
         record_in(id);
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => close_recorder(),
         (TAG_RECORD, Event::Press) => toggle_recording(),
         (TAG_UPLOAD, Event::Press) => upload().await,
         (TAG_PREVIEW, Event::Press) => toggle_preview().await,
         (TAG_SEND, Event::Press) => send_take().await,
         _ => {},
      }
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != TAG_ATTACH {
         return None;
      }
      let payload = Value::parse(&payload)?;
      if !sends_voice(attach_channel(&payload)?) {
         return None;
      }
      // Discord's own recorder has a row there where it can be used.
      let recorder = payload
         .get("context")?
         .get("rows")
         .map(|rows| rows.items())
         .unwrap_or_default()
         .iter()
         .any(|row| row.text().is_some_and(|row| row.replace('_', "-") == "record-voice-message"));
      let label = if recorder {
         "Send Audio File as Voice Message"
      } else {
         SEND
      };
      Some(format!(
         r#"[{{"id":"{ATTACH_ROW}","label":"{label}","icon":{}}}]"#,
         escape_json(ATTACH_ICON)
      ))
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      match tag {
         LISTEN_LEVEL => recording_level(&payload),
         LISTEN_ENDED | LISTEN_FAILED => preview_over(&payload),
         TAG_ATTACH => {
            let Some(pressed) = Value::parse(&payload) else {
               return;
            };
            if pressed.get("id").and_then(|id| id.text()).as_deref() == Some(ATTACH_ROW)
               && let Some(channel) = attach_channel(&pressed)
            {
               record_in(channel);
            }
         },
         _ => {},
      }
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
         return match open_recorder(channel) {
            Ok(()) => Outcome::None,
            Err(err) => Outcome::Reply(format!("Couldn't open the recorder: {err}")),
         };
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
