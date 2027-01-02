use std::cell::RefCell;

use crate::{
   applies,
   sunbird::plugin::{
      discord,
      host::now,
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
};

const PLAYER: &str = "https://api.spotify.com/v1/me/player";
/// How often the player is read during a call.
const READ_MS: u64 = 10_000;
/// How often right after it was started again.
const WATCH_MS: u64 = 2_500;
/// A pause this soon after is the user's own.
const RESPECT_MS: u64 = 10_000;
/// Spotify takes a moment to act on what it was told.
const SETTLE_MS: u64 = 500;
const SETTLED_MS: u64 = 2_000;
/// How close to its end a song counts as over.
const END_MS: f64 = 2_000.0;
/// How often the wait doubles while reads keep failing.
const MOST_DOUBLED: u32 = 3;

#[derive(Default)]
struct State {
   /// The Spotify account linked to Discord's, `Some(None)` without one.
   account: Option<Option<String>>,
   token:   Option<String>,
   /// The device the last read found playing. A pause takes it, so each one is
   /// answered once and nothing starts until the player is seen playing again.
   playing: Option<String>,
   /// When the player was started again, until it kept playing past
   /// [`RESPECT_MS`].
   resumed: Option<u64>,
   /// When Music Controls was told to pause.
   ours:    Option<u64>,
   next:    u64,
   /// Reads that failed in a row.
   failed:  u32,
   /// Nothing is asked before this, as Spotify wanted.
   held:    u64,
   /// Changes with the call and the account, so an answer for the one before is
   /// dropped.
   turn:    u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

impl State {
   /// Takes in what a read begun at `asked` found. The device to start again,
   /// if someone else just paused it.
   fn take(&mut self, player: Option<&Value>, asked: u64) -> Option<String> {
      let device = player.and_then(|player| player.get("device")?.get("id")?.text());
      if player.is_some_and(|player| truth(player, "is_playing")) {
         self.playing = device;
         self.resumed = self.resumed.filter(|at| asked < at + RESPECT_MS);
         self.ours = self.ours.filter(|at| asked < at + SETTLED_MS);
         return None;
      }
      let before = self.playing.take();
      let respected = self.resumed.take().is_some();
      let ours = self.ours.take().is_some();
      if respected || ours || player.is_none_or(over) {
         return None;
      }
      before.filter(|before| device.as_ref() == Some(before))
   }
}

fn truth(json: &Value, key: &str) -> bool {
   json.get(key).and_then(|on| on.boolean()) == Some(true)
}

fn encoded(text: &str) -> String {
   text
      .bytes()
      .map(|byte| {
         if byte.is_ascii_alphanumeric() {
            char::from(byte).to_string()
         } else {
            format!("%{byte:02X}")
         }
      })
      .collect()
}

/// Whether the music ran out by itself, which leaves the player at the start
/// or the end of a song.
fn over(player: &Value) -> bool {
   let position = player
      .get("progress_ms")
      .and_then(|position| position.number())
      .unwrap_or(0.0);
   let duration = player
      .get("item")
      .and_then(|item| item.get("duration_ms")?.number());
   position <= 0.0 || duration.is_some_and(|duration| position + END_MS >= duration)
}

/// The call is over or the switch is off.
pub fn forget() {
   STATE.with_borrow_mut(|state| {
      state.playing = None;
      state.resumed = None;
      state.ours = None;
      state.next = 0;
      state.turn += 1;
   });
}

/// Another Spotify account may be linked, or another Discord account came to
/// the front.
pub fn linked() {
   forget();
   STATE.with_borrow_mut(|state| {
      state.account = None;
      state.token = None;
   });
}

/// Something changed on Spotify's side.
pub fn changed() {
   STATE.with_borrow_mut(|state| {
      if state.failed == 0 {
         state.next = state.next.min(now() + SETTLE_MS);
      }
   });
}

pub fn paused_here() {
   STATE.with_borrow_mut(|state| state.ours = Some(now()));
}

/// Whether the player is to be read now.
pub fn due() -> bool {
   let now = now();
   STATE.with_borrow(|state| now >= state.held && now >= state.next)
}

/// Fails once another call or account came after `turn`.
fn still(turn: u64) -> Result<(), String> {
   if STATE.with_borrow(|state| state.turn) == turn {
      Ok(())
   } else {
      Err("the call or the account changed meanwhile".to_owned())
   }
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
            && !truth(account, "revoked")
      })
      .and_then(|account| account.get("id")?.text()))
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
async fn ask(turn: u64, method: Method, route: &str) -> Result<Option<Value>, String> {
   for retry in [true, false] {
      let Some(token) = token(turn).await? else {
         return Ok(None);
      };
      // Music never starts once the call is over, however long a token took.
      if !applies() {
         return Err("the call is over".to_owned());
      }
      let response = fetch(Request {
         method,
         url: format!("{PLAYER}{route}"),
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

/// Reads the player, and starts it again if it was just paused.
pub async fn check() {
   let turn = STATE.with_borrow(|state| state.turn);
   let asked = now();
   let read = ask(turn, Method::Get, "").await;
   if still(turn).is_err() {
      return;
   }
   let device = STATE.with_borrow_mut(|state| {
      match read {
         Ok(player) => {
            let device = state.take(player.as_ref(), asked);
            let wait = if state.resumed.is_some() { WATCH_MS } else { READ_MS };
            state.failed = 0;
            state.next = now() + wait;
            device
         },
         Err(err) => {
            write(Level::Info, &format!("reading Spotify's player: {err}"));
            state.next = now() + (READ_MS << state.failed.min(MOST_DOUBLED));
            state.failed += 1;
            None
         },
      }
   });
   let Some(device) = device else {
      return;
   };
   let told = ask(turn, Method::Put, &format!("/play?device_id={}", encoded(&device))).await;
   if let Err(err) = told {
      write(Level::Warn, &format!("starting Spotify again: {err}"));
      return;
   }
   STATE.with_borrow_mut(|state| {
      state.resumed = Some(now());
      state.next = now() + WATCH_MS;
   });
}
