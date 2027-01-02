//! Port of Equicord's AutoDNDWhilePlaying by thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/autoDndWhilePlaying.desktop
//!
//! Games come from Discord's own detection where the client tells of it, and
//! from the presence updates the client sends. Every signed-in account sends
//! its own presence and none says whose it is, so the status is read from the
//! settings of the account in front.

use std::cell::RefCell;

use exports::sunbird::plugin::gateway_send_handler::Verdict;
use sunbird::plugin::{
   discord_write::set_account_text,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   gateway_send::{
      SendHook,
      intercept,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
};
use sunbird_sdk::{
   Event,
   GamesKind,
   SendOp,
   Surface,
   USER_SETTINGS,
   UserSettings,
};

/// The account's setting that holds the status.
const STATUS: &str = "status.status";
/// What a status never picked shows as.
const UNSET: &str = "online";
/// `settings.type` of the settings that hold the status.
const PRELOADED: u64 = 1;
/// Where [`Saved`] is kept, for a Discord that closes during a game.
const BEFORE: &str = "before";
/// Discord's activity type for a game.
const PLAYING: i64 = 0;
/// What `deferred` is asked for: a game started or closed, or Discord started
/// with a status still to go back to.
const CHANGED: u32 = 0;
const LEFT_OVER: u32 = 1;
/// How long a game gets to be found after Discord starts.
const FIND_GAMES_MS: u32 = 60_000;
/// Discord writes its cache every 2.5 s or so (3.8 s at the 90th
/// percentile), so a read sooner than this after a change can still hold the
/// old status.
const CACHE_LAG_MS: u64 = 5_000;
/// The waits before a status that could not be brought back is tried again.
/// After the last one, the end of the next game tries.
const RETRY_MS: [u32; 3] = [2_000, 10_000, 30_000];

/// The status a game sets.
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Status {
   #[choice(value = "online", label = "Online")]
   Online,
   #[choice(value = "idle", label = "Idle")]
   Idle,
   #[choice(value = "dnd", label = "Do Not Disturb")]
   DoNotDisturb,
   #[choice(value = "invisible", label = "Invisible")]
   Invisible,
}

impl Status {
   const fn name(self) -> &'static str {
      match self {
         Self::Online => "online",
         Self::Idle => "idle",
         Self::DoNotDisturb => "dnd",
         Self::Invisible => "invisible",
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "statusToSet",
      title = "Status To Set",
      description = "Status to set while playing a game",
      default = Status::DoNotDisturb
   )]
   status_to_set:  Status,
   #[setting(
      key = "keep-invisible",
      title = "Stay invisible",
      description = "Leaves your status alone when you are invisible as a game starts",
      default = true
   )]
   keep_invisible: bool,
   #[setting(
      key = "ignored",
      title = "Blacklist",
      description = "Games that don't change your status. One per line, by the name others see. \
                     Add your Custom RPC here if you use one. Case doesn't matter",
      default = "",
      multiline
   )]
   ignored:        String,
}

#[derive(Default)]
struct State {
   hook:       Option<SendHook>,
   _settings:  Option<Subscription>,
   _listener:  Option<Listener>,
   /// The games running, as Discord's detection last told. None where the
   /// client has told nothing.
   games:      Option<u64>,
   /// Whether the last presence update had a game in it that counts.
   shown:      bool,
   /// Whether a game runs, as the status was last brought in line with. None
   /// before the first news, and after a change that failed, so the next one
   /// tries again.
   playing:    Option<bool>,
   /// The status is being brought in line, and has to be `again` after.
   busy:       bool,
   again:      bool,
   written:    Option<Written>,
   /// Let a manual status change just before game exit reach the cache.
   restore_at: u64,
   /// Goes up with every account switch, so reads for the last one are
   /// dropped.
   switches:   u64,
}

impl State {
   /// Whether a game that counts runs. Only a presence names its game, so a
   /// bare count does for an empty blacklist alone.
   fn plays(&self, ignored: &str) -> bool {
      self.shown || (ignored.trim().is_empty() && self.games.is_some_and(|games| games > 0))
   }
}

/// The last change of the status, which the cache may not hold yet.
struct Written {
   /// What the cache holds until then. None for one Discord told of.
   from: Option<String>,
   to:   String,
   at:   u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// Whether presence update `d` shows a game that counts.
fn shows_game(d: &str, ignored: &str) -> Option<bool> {
   let activities = Value::parse(d)?.get("activities")?.items();
   Some(activities.iter().any(|activity| {
      let name = activity
         .get("name")
         .and_then(|name| name.text())
         .unwrap_or_default()
         .trim()
         .to_lowercase();
      activity.get("type").and_then(|kind| kind.integer()) == Some(PLAYING)
         && !ignored
            .lines()
            .any(|line| line.trim().to_lowercase() == name)
   }))
}

/// The status a `USER_SETTINGS_PROTO_UPDATE` holds, `None` when it is about
/// other settings.
fn updated(update: &Value) -> Option<String> {
   let settings = update.get("settings")?;
   if settings.get("type")?.unsigned() != Some(PRELOADED) {
      return None;
   }
   let proto = UserSettings::decode(&settings.get("proto")?.text()?)?;
   let partial = update.get("partial").and_then(|partial| partial.boolean()) == Some(true);
   match UserSettings::new(&proto).status() {
      Some(status) => Some(status.to_owned()),
      None if partial => None,
      None => Some(UNSET.to_owned()),
   }
}

/// What a game that started leaves for when it closes.
#[derive(sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Saved {
   account: u64,
   before:  String,
   /// The status the game set.
   set:     String,
}

impl Saved {
   fn load() -> Option<Self> {
      Self::parse(&storage::get(BEFORE)?)
   }
}

/// The status of `account`, `None` once another one is in front.
async fn status(account: u64) -> Result<Option<String>, String> {
   let switches = STATE.with_borrow(|state| state.switches);
   let rows = sql(USER_SETTINGS.to_owned(), Vec::new()).await?;
   if current_user() != Some(account) || STATE.with_borrow(|state| state.switches) != switches {
      return Ok(None);
   }
   let Some(Cell::Blob(proto)) = rows.rows.first().and_then(|row| row.first()) else {
      return Err("Discord's settings aren't in its cache".to_owned());
   };
   let cached = UserSettings::new(proto).status().unwrap_or(UNSET);
   Ok(Some(STATE.with_borrow(|state| {
      state
         .written
         .as_ref()
         .filter(|last| {
            last.from.as_deref().is_none_or(|from| from == cached)
               && now().saturating_sub(last.at) < CACHE_LAG_MS
         })
         .map_or(cached, |last| &last.to)
         .to_owned()
   })))
}

/// Changes the status of the account in front.
async fn change(from: String, to: String) -> Result<(), String> {
   set_account_text(STATUS.to_owned(), to.clone()).await?;
   STATE.with_borrow_mut(|state| {
      state.written = Some(Written {
         from: Some(from),
         to,
         at: now(),
      })
   });
   Ok(())
}

/// Sets the game's status and keeps the one before it.
async fn start(options: &Options) -> Result<(), String> {
   let account = current_user().ok_or("no account is signed in")?;
   let Some(before) = status(account).await? else {
      return Ok(());
   };
   let set = options.status_to_set.name().to_owned();
   if before == set || (before == "invisible" && options.keep_invisible) {
      return Ok(());
   }
   let saved = Saved {
      account,
      before,
      set,
   };
   // Kept first, so a status that did change can always go back.
   let changed = match storage::set(BEFORE, &saved.to_json()) {
      Ok(()) => change(saved.before, saved.set).await,
      Err(err) => Err(format!("it can't be saved for later: {}", err.name())),
   };
   if changed.is_err() {
      storage::delete(BEFORE);
   }
   changed
}

/// Goes back to the status before the game.
async fn go_back(saved: Saved) -> Result<(), String> {
   // Waits until the account the game changed is in front again.
   if current_user() != Some(saved.account) {
      return Ok(());
   }
   // Whoever changed it during the game keeps what they picked.
   let Some(current) = status(saved.account).await? else {
      return Ok(());
   };
   if current == saved.set {
      change(saved.set, saved.before).await?;
   }
   storage::delete(BEFORE);
   Ok(())
}

/// Brings the status in line with whether a game runs.
async fn sync() -> Result<(), String> {
   let (playing, restore_at) =
      STATE.with_borrow(|state| (state.playing == Some(true), state.restore_at));
   match (playing, Saved::load()) {
      (true, None) => start(&Options::load()).await,
      (false, Some(saved)) if now() >= restore_at => go_back(saved).await,
      _ => Ok(()),
   }
}

/// Syncs until nothing changed meanwhile. `false` when the last one failed.
async fn settle() -> bool {
   let wait = STATE.with_borrow(|state| state.restore_at.saturating_sub(now()));
   if wait > 0 && STATE.with_borrow(|state| state.playing == Some(false)) {
      sleep(u32::try_from(wait).unwrap_or_default()).await;
   }
   if STATE.with_borrow_mut(|state| {
      state.again = state.busy;
      std::mem::replace(&mut state.busy, true)
   }) {
      return true;
   }
   loop {
      let synced = sync().await;
      if let Err(err) = &synced {
         write(Level::Warn, &format!("status: {err}"));
      }
      let again = STATE.with_borrow_mut(|state| {
         state.busy = std::mem::take(&mut state.again);
         if synced.is_err() && !state.busy {
            state.playing = None;
         }
         state.busy
      });
      if !again {
         return synced.is_ok();
      }
   }
}

/// Settles the status, and tries again when it could not be brought back.
async fn follow() {
   if settle().await {
      return;
   }
   for wait in RETRY_MS {
      sleep(wait).await;
      let playing = STATE.with_borrow(|state| state.playing == Some(true));
      if playing || Saved::load().is_none() || settle().await {
         return;
      }
   }
}

/// Takes in `news` of the games. Whether the status has to follow.
fn changed(options: &Options, news: impl FnOnce(&mut State)) -> bool {
   let (before, playing) = STATE.with_borrow_mut(|state| {
      news(state);
      let playing = state.plays(&options.ignored);
      let before = state.playing.replace(playing);
      if before == Some(true) && !playing {
         // Discord's detection is quicker than the presence, whose last one
         // can come along with a status just picked.
         state.restore_at = if state.games.is_some() { 0 } else { now() + CACHE_LAG_MS };
      }
      (before, playing)
   });
   // The account to go back on may not have been in front before.
   before != Some(playing) || (!playing && Saved::load().is_some())
}

struct AutoDndWhilePlaying;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_write, gateway, gateway_send, surfaces],
   description: "Automatically updates your online status (online, idle, dnd) when launching games",
   version: "1.0.1",
   author: "thororen, Lumince",
   enabled: false,
   min_sunbird: "2027.01.02.0130",
)]
impl Plugin for AutoDndWhilePlaying {
   async fn init() -> Result<(), String> {
      let hook = intercept(0, SendOp::PresenceUpdate.op())
         .map_err(|err| format!("presence updates can't be read: {err:?}"))?;
      let settings = subscribe(0, Event::UserSettingsProtoUpdate.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })?;
      let listener = listen(0, Surface::Games.name(), GamesKind::Changed.name(), "null")
         .inspect_err(|err| {
            write(
               Level::Info,
               &format!("only games others see count here: {}", err.name()),
            );
         })
         .ok();
      STATE.with_borrow_mut(|state| {
         state.hook = Some(hook);
         state._settings = Some(settings);
         state._listener = listener;
      });
      if Saved::load().is_some() {
         defer(LEFT_OVER, 0);
      }
      Ok(())
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| {
         // What was written is another account's.
         state.written = None;
         state.switches += 1;
      });
      if Saved::load().is_some() {
         defer(CHANGED, 0);
      }
   }

   async fn stopping() {
      drop(STATE.with_borrow_mut(|state| state.hook.take()));
      while STATE.with_borrow(|state| state.busy) {
         sleep(10).await;
      }
      if let Some(saved) = Saved::load()
         && let Err(err) = go_back(saved).await
      {
         write(Level::Warn, &format!("status: {err}"));
      }
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let Some(status) = updated(&payload.json()) else {
         return;
      };
      STATE.with_borrow_mut(|state| {
         // Discord tells of the plugin's own changes too.
         if state.written.as_ref().is_none_or(|last| last.to != status) {
            state.written = Some(Written {
               from: None,
               to:   status,
               at:   now(),
            });
         }
      });
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let running = Value::parse(&payload).and_then(|event| event.get("running")?.unsigned());
      if let Some(running) = running
         && changed(&Options::load(), |state| state.games = Some(running))
      {
         follow().await;
      }
   }

   fn gateway_send(_tag: u32, _op: u32, d: String) -> Verdict {
      let options = Options::load();
      if let Some(shown) = shows_game(&d, &options.ignored)
         && changed(&options, |state| state.shown = shown)
      {
         defer(CHANGED, 0);
      }
      Verdict::Keep
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == LEFT_OVER {
         // Discord sends no update while nothing changes.
         sleep(FIND_GAMES_MS).await;
      }
      follow().await;
   }
}
