//! TIDAL's player, as the API plugin for TidaLuna serves it on this computer.

use std::{
   cell::RefCell,
   future::{
      Future as _,
      poll_fn,
   },
   pin::pin,
   rc::Rc,
   task::Poll,
};

use crate::{
   options,
   sunbird::plugin::{
      host::{
         now,
         sleep,
      },
      json::{
         Kind,
         Value,
      },
      local_sockets::WebSocket,
      log::{
         Level,
         write,
      },
   },
};

const DELAY_MS: u32 = 5_000;
/// How often a silent connection checks that it is still wanted.
const CHECK_MS: u32 = 1_000;
const MOST_DELAY_MS: u32 = 300_000;

#[derive(Clone, PartialEq, Default)]
pub struct Track {
   pub id:       String,
   pub name:     String,
   pub artist:   String,
   pub album:    Option<String>,
   pub cover:    Option<String>,
   pub url:      Option<String>,
   /// Seconds.
   pub duration: f64,
}

#[derive(Clone, Default)]
pub struct Player {
   pub track:   Option<Track>,
   pub playing: bool,
   pub shuffle: bool,
   /// 0 for off, 1 for everything and 2 for the song.
   pub repeat:  u64,
   /// In percent, `None` until the player says.
   pub volume:  Option<f64>,
   position:    f64,
   since:       u64,
}

impl Player {
   /// Milliseconds into the song.
   pub fn position(&self) -> f64 {
      let played = if self.playing {
         now().saturating_sub(self.since) as f64
      } else {
         0.0
      };
      self.position + played
   }

   fn play(&mut self, playing: bool) {
      if self.playing != playing {
         self.position = self.position();
         self.since = now();
         self.playing = playing;
      }
   }
}

#[derive(Default)]
struct State {
   player: Player,
   socket: Option<Rc<WebSocket>>,
   turn:   u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn player() -> Player {
   STATE.with_borrow(|state| state.player.clone())
}

/// Leaves the connection there is. The turn a new one runs in.
pub fn turn() -> u64 {
   STATE.with_borrow_mut(|state| {
      state.socket = None;
      state.player = Player::default();
      state.turn += 1;
      state.turn
   })
}

/// The port and path of `url`, which has to be on this computer.
fn address(url: &str) -> Option<(u16, String)> {
   let rest = url.trim().strip_prefix("ws://")?;
   let (host, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
   let (host, port) = match host.rsplit_once(':') {
      Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
      _ => (host, 80),
   };
   ["localhost", "127.0.0.1", "[::1]"]
      .contains(&host)
      .then(|| (port, path.to_owned()))
}

/// The next message, `None` once the other side is gone or the connection is no
/// longer wanted, which no message need tell.
async fn heard(socket: &WebSocket, current: impl Fn() -> bool) -> Option<String> {
   let mut message = pin!(socket.receive());
   loop {
      let mut check = pin!(sleep(CHECK_MS));
      let heard = poll_fn(|cx| {
         if let Poll::Ready(heard) = message.as_mut().poll(cx) {
            return Poll::Ready(Some(heard.ok()));
         }
         check.as_mut().poll(cx).map(|()| None)
      })
      .await;
      if !current() {
         return None;
      }
      if let Some(heard) = heard {
         return heard;
      }
   }
}

/// Follows the player until another turn begins. `changed` runs when another
/// song plays.
pub async fn follow(turn: u64, changed: impl Fn()) {
   let current = || STATE.with_borrow(|state| state.turn == turn);
   let Some((port, path)) = address(&options::socket()) else {
      write(
         Level::Warn,
         "the websocket address is not one on this computer",
      );
      return;
   };
   let mut delay = DELAY_MS;
   while current() {
      if let Ok(socket) = WebSocket::connect(port, path.clone()).await {
         delay = DELAY_MS;
         let socket = Rc::new(socket);
         if !current() {
            return;
         }
         STATE.with_borrow_mut(|state| state.socket = Some(Rc::clone(&socket)));
         let subscribe = r#"{"action":"subscribe","all":true,"fields":["currentTime"]}"#;
         if socket.send(subscribe.to_owned()).await.is_ok() {
            while let Some(message) = heard(&socket, current).await {
               if take(&message) {
                  changed();
               }
            }
         }
         if !current() {
            return;
         }
         STATE.with_borrow_mut(|state| {
            state.socket = None;
            state.player.play(false);
            state.player.shuffle = false;
            state.player.repeat = 0;
         });
      }
      sleep(delay).await;
      delay = (delay * 2).min(MOST_DELAY_MS);
   }
}

fn text(json: &Value, key: &str) -> Option<String> {
   json
      .get(key)
      .and_then(|text| text.text())
      .filter(|text| !text.is_empty())
}

fn number(json: &Value, key: &str) -> f64 {
   json
      .get(key)
      .and_then(|number| number.number())
      .unwrap_or(0.0)
}

fn track(fields: &Value, track: &Value) -> Track {
   let artist = track
      .get("artist")
      .and_then(|artist| text(&artist, "name"))
      .or_else(|| text(track.get("artists")?.items().first()?, "name"))
      .unwrap_or_else(|| "Unknown Artist".to_owned());
   let duration = number(fields, "duration");
   Track {
      id: track
         .get("id")
         .and_then(|id| id.text().or_else(|| id.unsigned().map(|id| id.to_string())))
         .unwrap_or_else(|| "0".to_owned()),
      name: text(track, "title").unwrap_or_else(|| "Unknown Title".to_owned()),
      artist,
      album: track.get("album").and_then(|album| text(&album, "title")),
      cover: text(fields, "coverUrl"),
      url: text(track, "url"),
      duration: if duration > 0.0 {
         duration
      } else {
         number(track, "duration")
      },
   }
}

/// Takes in what the player sent. Whether another song plays than before.
fn take(message: &str) -> bool {
   let Some(message) = Value::parse(message) else {
      write(Level::Warn, "TIDAL sent invalid JSON");
      return false;
   };
   match text(&message, "type").as_deref() {
      Some("update") => {},
      Some("error") => {
         write(Level::Warn, "TIDAL answered with an error");
         return false;
      },
      _ => return false,
   }
   let fields = message
      .get("fields")
      .filter(|_| message.get("all").and_then(|all| all.boolean()) == Some(true));
   let Some(fields) = fields else {
      return false;
   };
   STATE.with_borrow_mut(|state| {
      let player = &mut state.player;
      let mut other = false;
      if let Some(playing) = fields
         .get("track")
         .filter(|track| track.kind() == Kind::Object)
      {
         let new = track(&fields, &playing);
         other = player.track.as_ref().is_none_or(|old| old.id != new.id);
         player.track = Some(new);
         player.position = number(&fields, "currentTime") * 1000.0;
         player.since = now();
      }
      if let Some(playing) = fields.get("playing").and_then(|on| on.boolean()) {
         player.play(playing);
      }
      if let Some(shuffle) = fields.get("shuffle").and_then(|on| on.boolean()) {
         player.shuffle = shuffle;
      }
      if let Some(volume) = fields.get("volume").and_then(|volume| volume.number()) {
         player.volume = Some(volume);
      }
      if let Some(repeat) = fields.get("repeatMode").and_then(|mode| mode.unsigned()) {
         player.repeat = repeat;
      }
      other
   })
}

/// Whether TIDAL was there to be told, and still is the one followed.
async fn tell(message: String) -> bool {
   let Some(socket) = STATE.with_borrow(|state| state.socket.clone()) else {
      return false;
   };
   socket.send(message).await.is_ok()
      && STATE.with_borrow(|state| {
         state
            .socket
            .as_ref()
            .is_some_and(|now| Rc::ptr_eq(now, &socket))
      })
}

pub async fn toggle() {
   let playing = !player().playing;
   let action = if playing { "resume" } else { "pause" };
   if tell(format!(r#"{{"action":"{action}"}}"#)).await {
      STATE.with_borrow_mut(|state| state.player.play(playing));
   }
}

pub async fn next() {
   tell(r#"{"action":"next"}"#.to_owned()).await;
}

pub async fn previous(restarts: bool) {
   let message = if restarts && player().position() > 3_000.0 {
      r#"{"action":"seek","time":0}"#
   } else {
      r#"{"action":"previous"}"#
   };
   tell(message.to_owned()).await;
}

/// Shows the song `ms` in, ahead of the player.
pub fn show_at(ms: u64) {
   STATE.with_borrow_mut(|state| {
      state.player.position = ms as f64;
      state.player.since = now();
   });
}

pub async fn seek(ms: u64) {
   let seconds = ms.saturating_add(500) / 1000;
   tell(format!(r#"{{"action":"seek","time":{seconds}}}"#)).await;
}

pub async fn set_volume(percent: u32) {
   let volume = percent.clamp(1, 100);
   if tell(format!(r#"{{"action":"volume","volume":{volume}}}"#)).await {
      STATE.with_borrow_mut(|state| state.player.volume = Some(f64::from(volume)));
   }
}

pub async fn repeat() {
   let mode = match player().repeat {
      0 => 1,
      1 => 2,
      _ => 0,
   };
   if tell(format!(r#"{{"action":"setRepeatMode","mode":{mode}}}"#)).await {
      STATE.with_borrow_mut(|state| state.player.repeat = mode);
   }
}

pub async fn shuffle() {
   let shuffle = !player().shuffle;
   if tell(format!(
      r#"{{"action":"setShuffleMode","shuffle":{shuffle}}}"#
   ))
   .await
   {
      STATE.with_borrow_mut(|state| state.player.shuffle = shuffle);
   }
}
