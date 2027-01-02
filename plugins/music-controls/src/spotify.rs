//! The player of the Spotify account connected to Discord, over Spotify's web
//! API with the access token Discord gives its own client for it.

use std::cell::RefCell;

use crate::{
   sunbird::plugin::{
      discord,
      host::{
         now,
         sleep,
      },
      http::{
         Method,
         Request,
         fetch,
      },
      json::Value,
      log::{
         Level,
         write,
      },
   },
   web,
};

const PLAYER: &str = "https://api.spotify.com/v1/me/player";
/// Spotify takes a moment to act on what it was told.
const SETTLE_MS: u32 = 500;
const SETTLED_MS: u64 = 2_000;
/// How often the player is read where nothing tells of a change.
const PLAYING_MS: u64 = 15_000;
const PAUSED_MS: u64 = 30_000;
const NOTHING_MS: u64 = 60_000;
/// How often the wait doubles while reads keep failing.
const MOST_DOUBLED: u32 = 3;
/// How often a song at its end is a reason to read again at once.
const MOST_ENDED: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
   #[default]
   Off,
   Context,
   Track,
}

impl Repeat {
   const fn name(self) -> &'static str {
      match self {
         Self::Off => "off",
         Self::Context => "context",
         Self::Track => "track",
      }
   }

   const fn next(self) -> Self {
      match self {
         Self::Off => Self::Context,
         Self::Context => Self::Track,
         Self::Track => Self::Off,
      }
   }
}

#[derive(Clone, PartialEq)]
pub struct Artist {
   pub id:   String,
   pub name: String,
}

#[derive(Clone, PartialEq, Default)]
pub struct Track {
   /// Empty for a file of the user's own.
   pub id:       String,
   pub name:     String,
   pub artists:  Vec<Artist>,
   pub album:    String,
   pub album_id: String,
   pub cover:    Option<String>,
   pub duration: f64,
}

#[derive(Clone, Default)]
pub struct Player {
   pub track:   Option<Track>,
   device:      Option<String>,
   pub active:  bool,
   pub playing: bool,
   pub shuffle: bool,
   pub repeat:  Repeat,
   /// In percent.
   pub volume:  f64,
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
}

#[derive(Default)]
struct State {
   /// The Spotify account linked to Discord's, `Some(None)` without one, which
   /// Discord is not asked about again until a connection changes.
   account: Option<Option<String>>,
   token:   Option<String>,
   player:  Player,
   seeking: bool,
   reading: bool,
   next:    u64,
   /// Reads that failed in a row. The song's end is no reason for another then.
   failed:  u32,
   /// Reads in a row that found the same song at its end.
   ended:   u32,
   /// Nothing is asked before this, as Spotify wanted.
   held:    u64,
   /// Changes with the account, Discord's or Spotify's, so an answer for the
   /// one before is dropped.
   turn:    u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn player() -> Player {
   STATE.with_borrow(|state| state.player.clone())
}

pub fn reset() {
   STATE.with_borrow_mut(|state| {
      *state = State {
         turn: state.turn + 1,
         ..State::default()
      };
   });
}

/// Something changed on Spotify's side.
pub fn changed() {
   STATE.with_borrow_mut(|state| {
      if state.failed == 0 {
         state.next = state.next.min(now() + u64::from(SETTLE_MS));
      }
   });
}

/// The account's connections changed, so another Spotify account may be linked.
pub fn linked() {
   STATE.with_borrow_mut(|state| {
      state.account = None;
      state.token = None;
      state.turn += 1;
      state.reading = false;
      state.next = state.next.min(now() + u64::from(SETTLE_MS));
   });
}

/// Whether the player is to be read now.
pub fn due() -> bool {
   let now = now();
   STATE.with_borrow(|state| {
      let player = &state.player;
      let ended = state.failed == 0
         && state.ended < MOST_ENDED
         && player.playing
         && player
            .track
            .as_ref()
            .is_some_and(|track| player.position() >= track.duration + 500.0)
         && now >= player.since + SETTLED_MS;
      !state.reading && now >= state.held && (now >= state.next || ended)
   })
}

async fn discord_json(path: String) -> Result<Value, String> {
   let response = discord::get(path)
      .await
      .map_err(|err| err.name().to_owned())?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "not JSON".to_owned())
}

async fn linked_account() -> Result<Option<String>, String> {
   let accounts = discord_json("/users/@me/connections".to_owned()).await?;
   Ok(accounts
      .items()
      .iter()
      .find(|account| {
         account.get("type").and_then(|kind| kind.text()).as_deref() == Some("spotify")
            && account.get("revoked").and_then(|revoked| revoked.boolean()) != Some(true)
      })
      .and_then(|account| account.get("id")?.text()))
}

fn turn() -> u64 {
   STATE.with_borrow(|state| state.turn)
}

/// Fails once another account came after `turn`.
fn still(turn: u64) -> Result<(), String> {
   if self::turn() == turn {
      Ok(())
   } else {
      Err("another account came meanwhile".to_owned())
   }
}

async fn token(turn: u64) -> Result<Option<String>, String> {
   if let Some(token) = STATE.with_borrow(|state| state.token.clone()) {
      return Ok(Some(token));
   }
   let account = match STATE.with_borrow(|state| state.account.clone()) {
      Some(account) => account,
      None => {
         let account = linked_account().await?;
         still(turn)?;
         STATE.with_borrow_mut(|state| state.account = Some(account.clone()));
         account
      },
   };
   let Some(account) = account else {
      return Ok(None);
   };
   let answer = discord_json(format!(
      "/users/@me/connections/spotify/{account}/access-token"
   ))
   .await;
   still(turn)?;
   let token = match answer {
      Ok(answer) => answer.get("access_token").and_then(|token| token.text()),
      Err(err) => {
         STATE.with_borrow_mut(|state| state.account = None);
         return Err(err);
      },
   };
   STATE.with_borrow_mut(|state| state.token.clone_from(&token));
   Ok(token)
}

/// Spotify's answer, `None` for one without a body or without an account.
async fn ask(method: Method, route: &str, query: &str) -> Result<Option<Value>, String> {
   let mut url = format!("{PLAYER}{route}");
   if !query.is_empty() {
      url = format!("{url}?{query}");
   }
   let turn = turn();
   for retry in [true, false] {
      let Some(token) = token(turn).await? else {
         return Ok(None);
      };
      if now() < STATE.with_borrow(|state| state.held) {
         return Err("Spotify asked to wait".to_owned());
      }
      let response = fetch(Request {
         method,
         url: url.clone(),
         headers: vec![("Authorization".to_owned(), format!("Bearer {token}"))],
         body: (method != Method::Get).then(Vec::new),
      })
      .await
      .map_err(String::from)?;
      still(turn)?;
      match response.status {
         401 if retry => STATE.with_borrow_mut(|state| state.token = None),
         429 => {
            let wait = response
               .headers
               .iter()
               .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
               .and_then(|(_, seconds)| seconds.trim().parse::<u64>().ok())
               .unwrap_or(30);
            STATE.with_borrow_mut(|state| state.held = now() + wait * 1000);
            return Err("HTTP 429".to_owned());
         },
         200..300 => {
            return Ok(std::str::from_utf8(&response.body)
               .ok()
               .and_then(Value::parse));
         },
         status => return Err(format!("HTTP {status}")),
      }
   }
   Err("HTTP 401".to_owned())
}

fn text(json: &Value, key: &str) -> String {
   json
      .get(key)
      .and_then(|text| text.text())
      .unwrap_or_default()
}

fn truth(json: &Value, key: &str) -> bool {
   json.get(key).and_then(|on| on.boolean()) == Some(true)
}

fn track(item: &Value) -> Track {
   let album = item.get("album");
   Track {
      id:       text(item, "id"),
      name:     text(item, "name"),
      artists:  item
         .get("artists")
         .map(|artists| artists.items())
         .unwrap_or_default()
         .iter()
         .map(|artist| {
            Artist {
               id:   text(artist, "id"),
               name: text(artist, "name"),
            }
         })
         .filter(|artist| !artist.name.is_empty())
         .collect(),
      cover:    album
         .as_ref()
         .and_then(|album| album.get("images")?.items().first()?.get("url")?.text()),
      album_id: album
         .as_ref()
         .map(|album| text(album, "id"))
         .unwrap_or_default(),
      album:    album.map(|album| text(&album, "name")).unwrap_or_default(),
      duration: item
         .get("duration_ms")
         .and_then(|duration| duration.number())
         .unwrap_or(0.0),
   }
}

fn parsed(json: &Value) -> Player {
   let device = json.get("device");
   Player {
      track:    json
         .get("item")
         .filter(|item| text(item, "type") == "track")
         .map(|item| track(&item)),
      active:   device
         .as_ref()
         .is_some_and(|device| truth(device, "is_active")),
      volume:   device
         .as_ref()
         .and_then(|device| device.get("volume_percent")?.number())
         .unwrap_or(0.0),
      device:   device.and_then(|device| device.get("id")?.text()),
      playing:  truth(json, "is_playing"),
      shuffle:  truth(json, "shuffle_state"),
      repeat:   match text(json, "repeat_state").as_str() {
         "track" => Repeat::Track,
         "context" => Repeat::Context,
         _ => Repeat::Off,
      },
      position: json
         .get("progress_ms")
         .and_then(|position| position.number())
         .unwrap_or(0.0),
      since:    now(),
   }
}

/// Reads the player. Whether another song plays than before.
pub async fn read() -> bool {
   let turn = STATE.with_borrow_mut(|state| {
      state.reading = true;
      state.turn
   });
   let read = ask(Method::Get, "", "").await;
   STATE.with_borrow_mut(|state| {
      if state.turn != turn {
         return false;
      }
      state.reading = false;
      let player = match read {
         Ok(json) => json.as_ref().map(parsed).unwrap_or_default(),
         Err(err) => {
            write(Level::Info, &format!("reading Spotify's player: {err}"));
            state.next = now() + (NOTHING_MS << state.failed.min(MOST_DOUBLED));
            state.failed += 1;
            return false;
         },
      };
      state.failed = 0;
      let wait = match (&player.track, player.playing) {
         (None, _) => NOTHING_MS,
         (_, true) => PLAYING_MS,
         (_, false) => PAUSED_MS,
      };
      state.next = now() + wait;
      state.seeking = false;
      let key = |player: &Player| {
         player
            .track
            .as_ref()
            .map(|track| (track.id.clone(), track.name.clone()))
      };
      let other = key(&state.player) != key(&player);
      let over = player
         .track
         .as_ref()
         .is_some_and(|track| player.playing && player.position + 2_000.0 >= track.duration);
      state.ended = if over && !other { state.ended + 1 } else { 0 };
      state.player = player;
      other
   })
}

async fn tell(method: Method, route: &str, query: &[(&str, &str)]) -> bool {
   let turn = turn();
   let device = STATE.with_borrow(|state| {
      let player = &state.player;
      player.device.clone().filter(|_| player.active)
   });
   let mut query = query.to_vec();
   if let Some(device) = &device {
      query.push(("device_id", device));
   }
   let told = ask(method, route, &web::query(&query)).await;
   if let Err(err) = &told {
      write(Level::Warn, &format!("Spotify {route}: {err}"));
      return false;
   }
   sleep(SETTLE_MS).await;
   STATE.with_borrow_mut(|state| {
      if state.turn != turn {
         return false;
      }
      state.next = 0;
      true
   })
}

pub async fn toggle() {
   let route = if player().playing { "/pause" } else { "/play" };
   tell(Method::Put, route, &[]).await;
}

pub async fn next() {
   tell(Method::Post, "/next", &[]).await;
}

pub async fn previous(restarts: bool) {
   if !restarts || player().position() <= 3_000.0 {
      tell(Method::Post, "/previous", &[]).await;
      return;
   }
   seek(0).await;
}

/// Shows the song `ms` in, ahead of the player.
pub fn show_at(ms: u64) {
   STATE.with_borrow_mut(|state| {
      state.player.position = ms as f64;
      state.player.since = now();
   });
}

pub async fn seek(ms: u64) {
   if STATE.with_borrow_mut(|state| std::mem::replace(&mut state.seeking, true)) {
      return;
   }
   if !tell(Method::Put, "/seek", &[("position_ms", &ms.to_string())]).await {
      STATE.with_borrow_mut(|state| state.seeking = false);
   }
}

pub async fn set_volume(percent: u32) {
   let told = tell(Method::Put, "/volume", &[(
      "volume_percent",
      &percent.to_string(),
   )])
   .await;
   if told {
      STATE.with_borrow_mut(|state| state.player.volume = f64::from(percent));
   }
}

pub async fn repeat() {
   let next = player().repeat.next();
   tell(Method::Put, "/repeat", &[("state", next.name())]).await;
}

pub async fn shuffle() {
   let on = !player().shuffle;
   let told = tell(Method::Put, "/shuffle", &[(
      "state",
      if on { "true" } else { "false" },
   )])
   .await;
   if told {
      STATE.with_borrow_mut(|state| state.player.shuffle = on);
   }
}
