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
   host::{
      now,
      running_on,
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
      Button,
      ButtonStyle,
      Choice,
      Component,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Progress,
      Space,
      Stack,
      Text,
      TextStyle,
      Toggle,
      UiError,
      add_menu_action,
      open_page,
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

/// Node tags on the recorder page.
const TAG_ROOT: u32 = 1;
const TAG_RECORD: u32 = 2;
const TAG_PREVIEW: u32 = 3;
const TAG_STATIC: u32 = 4;
const TAG_MENU: u32 = 5;
const TAG_SEND: u32 = 6;
/// `deferred`: reads what the account may do in a channel.
const TAG_ROOM: u32 = 7;
/// Listener tags for the `audio` surface.
const LISTEN_LEVEL: u32 = 1;
const LISTEN_ENDED: u32 = 2;
const LISTEN_FAILED: u32 = 3;

/// Send Messages and Send Voice Messages.
const SENDS_VOICE: u64 = 1 << 11 | 1 << 46;
/// The channel types nothing is sent in: categories, directories, forums and
/// media channels.
const UNSENDABLE: [u64; 4] = [4, 14, 15, 16];

const RECORD_LABEL: &str = "Record";
const PREVIEW_LABEL: &str = "Play preview";
const SEND_LABEL: &str = "Send";

thread_local! {
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static MENU: RefCell<Option<Action>> = const { RefCell::new(None) };
   static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
   /// Set while `record-start` or `record-stop` runs, so a second press waits its turn.
   static BUSY: Cell<bool> = const { Cell::new(false) };
   /// Set while a take uploads, so a second press doesn't send it twice.
   static SENDING: Cell<bool> = const { Cell::new(false) };
}

/// A finished recording: where the host wrote it and what it measured.
struct Take {
   path:        String,
   format:      String,
   duration_ms: u64,
   waveform:    Vec<u8>,
   /// The file's bytes, when it is Ogg Opus and so can be sent.
   bytes:       Option<Vec<u8>>,
}

/// The recorder page for one channel.
struct Recorder {
   _mounted:  Mounted,
   channel:   u64,
   record:    Node,
   preview:   Node,
   send:      Node,
   timer:     Node,
   level:     Node,
   summary:   Node,
   waveform:  Node,
   /// The running recording's audio id and when it started.
   recording: Option<(u64, u64)>,
   /// The playing preview's audio id.
   playing:   Option<u64>,
   take:      Option<Take>,
   _listeners: Vec<Listener>,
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

fn ui<T>(result: Result<T, UiError>) -> Result<T, String> {
   result.map_err(|err| err.name().to_owned())
}

const fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text_node(value: &str, style: TextStyle) -> Result<Node, String> {
   ui(Node::create(
      TAG_STATIC,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   ))
}

fn set_text(node: &Node, value: &str, style: TextStyle) {
   let _ = node.update(&Component::Text(Text {
      value: value.to_owned(),
      style,
      color: None,
   }));
}

fn set_toggle(node: &Node, label: &str, on: bool) {
   let _ = node.update(&Component::Toggle(Toggle {
      label: label.to_owned(),
      on,
   }));
}

fn set_send(node: &Node, enabled: bool) {
   let _ = node.update(&Component::Button(Button {
      label:    SEND_LABEL.to_owned(),
      icon:     None,
      style:    ButtonStyle::Primary,
      active:   false,
      disabled: !enabled,
   }));
}

fn set_level(node: &Node, level: f32) {
   let _ = node.update_progress(&Progress {
      value: level.clamp(0.0, 1.0),
      label: "Microphone level".to_owned(),
   });
}

/// `m:ss`, as the original's timer shows.
fn clock(ms: u64) -> String {
   let seconds = ms / 1000;
   format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The waveform as a row of block characters, 64 wide at most, standing in for the original's
/// drawn waveform.
fn waveform_text(waveform: &[u8]) -> String {
   const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
   if waveform.is_empty() {
      return String::new();
   }
   let width = waveform.len().min(64);
   (0..width)
      .map(|column| {
         let from = column * waveform.len() / width;
         let to = ((column + 1) * waveform.len() / width).max(from + 1);
         let peak = waveform[from..to].iter().copied().max().unwrap_or(0);
         BLOCKS[usize::from(peak) * (BLOCKS.len() - 1) / 255]
      })
      .collect()
}

fn audio_id(answer: &str) -> Option<u64> {
   Value::parse(answer)?.get("id")?.unsigned()
}

fn with_recorder<T>(update: impl FnOnce(&mut Recorder) -> T) -> Option<T> {
   RECORDER.with_borrow_mut(|recorder| recorder.as_mut().map(update))
}

/// Opens the recorder for `channel`: a record toggle with a live timer and level, then a
/// preview of the take with its length and waveform, like the original's Record Voice Message
/// modal.
fn open_recorder(channel: u64) -> Result<(), String> {
   close_recorder();
   let root = ui(Node::create(TAG_ROOT, &Component::Column(stack(Space::Md, Align::Stretch))))?;
   let controls = ui(Node::create(TAG_STATIC, &Component::Row(stack(Space::Sm, Align::Center))))?;
   let record = ui(Node::create(
      TAG_RECORD,
      &Component::Toggle(Toggle {
         label: RECORD_LABEL.to_owned(),
         on:    false,
      }),
   ))?;
   controls.insert(&record, None);
   let timer = text_node("0:00 ----", TextStyle::Code)?;
   controls.insert(&timer, None);
   root.insert(&controls, None);
   let level = ui(Node::create_progress(TAG_STATIC, &Progress {
      value: 0.0,
      label: "Microphone level".to_owned(),
   }))?;
   root.insert(&level, None);
   root.insert(&ui(Node::create(TAG_STATIC, &Component::Divider))?, None);
   root.insert(&text_node("Preview", TextStyle::Heading)?, None);
   let summary = text_node("Nothing recorded yet", TextStyle::Muted)?;
   root.insert(&summary, None);
   let waveform = text_node("", TextStyle::Code)?;
   root.insert(&waveform, None);
   let preview = ui(Node::create(
      TAG_PREVIEW,
      &Component::Toggle(Toggle {
         label: PREVIEW_LABEL.to_owned(),
         on:    false,
      }),
   ))?;
   root.insert(&preview, None);
   let send = ui(Node::create(
      TAG_SEND,
      &Component::Button(Button {
         label:    SEND_LABEL.to_owned(),
         icon:     None,
         style:    ButtonStyle::Primary,
         active:   false,
         disabled: true,
      }),
   ))?;
   root.insert(&send, None);
   root.insert(
      &text_node("To send a file instead, use /voicemessage with an Ogg Opus file.", TextStyle::Muted)?,
      None,
   );

   let mut listeners = Vec::with_capacity(3);
   for (tag, kind) in [
      (LISTEN_LEVEL, "record-level"),
      (LISTEN_ENDED, "playback-ended"),
      (LISTEN_FAILED, "playback-error"),
   ] {
      let listener = listen(tag, "audio", kind, "null").map_err(|err| format!("{kind}: {}", err.name()))?;
      listeners.push(listener);
   }
   let mounted = ui(open_page("Record Voice Message", &root))?;
   RECORDER.set(Some(Recorder {
      _mounted: mounted,
      channel,
      record,
      preview,
      send,
      timer,
      level,
      summary,
      waveform,
      recording: None,
      playing: None,
      take: None,
      _listeners: listeners,
   }));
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
      let _ = call("audio", "stop", &format!("{{\"id\":{id}}}"));
   }
}

fn stop_preview(recorder: &mut Recorder) {
   if let Some(id) = recorder.playing.take() {
      let _ = call("audio", "stop", &format!("{{\"id\":{id}}}"));
   }
   set_toggle(&recorder.preview, PREVIEW_LABEL, false);
}

fn start_recording() {
   if BUSY.replace(true) {
      return;
   }
   with_recorder(|recorder| {
      stop_preview(recorder);
      if recorder.recording.is_some() {
         set_toggle(&recorder.record, RECORD_LABEL, true);
         return;
      }
      match call("audio", "record-start", "{\"format\":\"ogg\"}") {
         Ok(answer) => {
            match audio_id(&answer) {
               Some(id) => {
                  recorder.recording = Some((id, now()));
                  recorder.take = None;
                  set_send(&recorder.send, false);
                  set_toggle(&recorder.record, RECORD_LABEL, true);
                  set_text(&recorder.timer, "0:00 RECORDING", TextStyle::Code);
               },
               None => set_toggle(&recorder.record, RECORD_LABEL, false),
            }
         },
         Err(err) => {
            write(Level::Warn, &format!("starting a recording: {}", err.name()));
            toast("Couldn't start recording. Is a microphone connected?");
            set_toggle(&recorder.record, RECORD_LABEL, false);
         },
      }
   });
   BUSY.set(false);
}

fn stop_recording() {
   if BUSY.replace(true) {
      return;
   }
   with_recorder(|recorder| {
      let Some((id, _)) = recorder.recording.take() else {
         return;
      };
      set_toggle(&recorder.record, RECORD_LABEL, false);
      set_level(&recorder.level, 0.0);
      let take = call("audio", "record-stop", &format!("{{\"id\":{id},\"data\":true}}"))
         .map_err(|err| err.name().to_owned())
         .and_then(|answer| {
            let answer = Value::parse(&answer).ok_or("the recorder answered no JSON")?;
            let format = answer.get("format").and_then(|format| format.text()).unwrap_or_default();
            let bytes = (format == "ogg")
               .then(|| answer.get("data").and_then(|data| data.text()))
               .flatten()
               .and_then(|data| unbase64(&data));
            Ok(Take {
               path:        answer.get("path").and_then(|path| path.text()).ok_or("no file was written")?,
               format,
               duration_ms: answer.get("duration_ms").and_then(|ms| ms.unsigned()).unwrap_or(0),
               waveform:    answer
                  .get("waveform")
                  .map(|bins| {
                     bins
                        .items()
                        .iter()
                        .filter_map(|bin| bin.unsigned().and_then(|bin| u8::try_from(bin).ok()))
                        .collect()
                  })
                  .unwrap_or_default(),
               bytes,
            })
         });
      match take {
         Ok(take) => {
            set_text(&recorder.timer, &format!("{} ----", clock(take.duration_ms)), TextStyle::Code);
            let kind = if take.format == "ogg" { "Ogg Opus" } else { "WAV" };
            set_text(
               &recorder.summary,
               &format!("Recorded {} ({kind})", clock(take.duration_ms)),
               TextStyle::Body,
            );
            set_text(&recorder.waveform, &waveform_text(&take.waveform), TextStyle::Code);
            set_send(&recorder.send, take.bytes.is_some());
            if take.bytes.is_none() {
               toast(if take.format == "ogg" {
                  "This take can't be sent: it's too big"
               } else {
                  "This take can't be sent: it isn't Ogg Opus"
               });
            }
            recorder.take = Some(take);
         },
         Err(err) => {
            write(Level::Warn, &format!("stopping a recording: {err}"));
            toast(&format!("The recording failed: {err}"));
            set_text(&recorder.timer, "0:00 ----", TextStyle::Code);
         },
      }
   });
   BUSY.set(false);
}

fn toggle_preview(on: bool) {
   with_recorder(|recorder| {
      stop_preview(recorder);
      if !on {
         return;
      }
      if recorder.recording.is_some() {
         toast("Stop recording to preview it");
         return;
      }
      let Some(take) = &recorder.take else {
         toast("Record something to preview it");
         return;
      };
      let args = format!("{{\"file\":{},\"volume\":100}}", escape_json(&take.path));
      match call("audio", "play", &args) {
         Ok(answer) => {
            recorder.playing = audio_id(&answer);
            set_toggle(&recorder.preview, PREVIEW_LABEL, recorder.playing.is_some());
         },
         Err(err) => {
            write(Level::Warn, &format!("previewing the recording: {}", err.name()));
            toast("Couldn't play the recording");
         },
      }
   });
}

/// Sends the finished take as a voice message and closes the recorder.
async fn send_take() {
   let Some(Some((channel, bytes))) = with_recorder(|recorder| {
      if recorder.recording.is_some() {
         toast("Stop recording to send it");
         return None;
      }
      let Some(bytes) = recorder.take.as_ref().and_then(|take| take.bytes.clone()) else {
         toast("Record something to send it");
         return None;
      };
      stop_preview(recorder);
      Some((recorder.channel, bytes))
   }) else {
      return;
   };
   if SENDING.replace(true) {
      return;
   }
   with_recorder(|recorder| set_send(&recorder.send, false));
   let sent = match inspect(&bytes) {
      Ok(audio) => send_voice(channel, bytes, &audio, false).await,
      Err(err) => Err(err),
   };
   SENDING.set(false);
   match sent {
      Ok(()) => {
         let same = with_recorder(|recorder| recorder.channel == channel && recorder.recording.is_none());
         if same == Some(true) {
            close_recorder();
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("sending the recording: {err}"));
         toast(&format!("Failed to send the voice message: {err}"));
         with_recorder(|recorder| {
            set_send(&recorder.send, recorder.take.as_ref().is_some_and(|take| take.bytes.is_some()));
         });
      },
   }
}

/// A level event from the running recording: the bar and the timer follow it.
fn recording_level(payload: &str) {
   let Some(payload) = Value::parse(payload) else {
      return;
   };
   let (Some(id), Some(level)) = (
      payload.get("id").and_then(|id| id.unsigned()),
      payload.get("level").and_then(|level| level.number()),
   ) else {
      return;
   };
   with_recorder(|recorder| {
      if let Some((running, started)) = recorder.recording
         && running == id
      {
         #[expect(clippy::cast_possible_truncation, reason = "a level is 0 to 1")]
         set_level(&recorder.level, level as f32);
         set_text(
            &recorder.timer,
            &format!("{} RECORDING", clock(now().saturating_sub(started))),
            TextStyle::Code,
         );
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
         recorder.playing = None;
         set_toggle(&recorder.preview, PREVIEW_LABEL, false);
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

struct VoiceMessages;

#[sunbird_sdk::plugin(
   grants: [discord_write, gateway, http, surfaces],
   description: "Sends an Ogg Opus audio file as a voice message with /voicemessage, and records, previews and sends voice clips from a channel's menu or /voicemessage without a file",
   version: "0.3.2",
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
      match add_menu_action(TAG_MENU, MenuTarget::Channel, &MenuAction {
         row:         Choice {
            label:  "Send Voice Message".to_owned(),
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
      if tag == TAG_MENU
         && let Err(err) = open_recorder(id)
      {
         write(Level::Warn, &format!("opening the recorder: {err}"));
         toast(&format!("Couldn't open the recorder: {err}"));
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => close_recorder(),
         (TAG_RECORD, Event::Toggled(true)) => start_recording(),
         (TAG_RECORD, Event::Toggled(false)) => stop_recording(),
         (TAG_PREVIEW, Event::Toggled(on)) => toggle_preview(on),
         (TAG_SEND, Event::Press) => send_take().await,
         _ => {},
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      match tag {
         LISTEN_LEVEL => recording_level(&payload),
         LISTEN_ENDED | LISTEN_FAILED => preview_over(&payload),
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
