use std::{
   cell::RefCell,
   fmt::Write as _,
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   ui_handler,
};
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Response,
      Route,
      get,
      observe,
   },
   discord_write::{
      Write,
      WriteMethod,
      intercept_requests,
      intercept_responses,
      send,
   },
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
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
   settings::{
      self,
      Field,
      FieldKind,
      Kind as SettingKind,
      SwitchSpec,
      Value as Setting,
   },
   types::Place,
   ui::{
      Panel,
      PanelButton,
      PanelProgress,
      UserPanel,
      add_user_panel,
      notify,
      toast,
   },
};

const POLL_MS: u64 = 5 * 60_000;
const HEARTBEAT_MS: u64 = 60_000;
const RETRY_MS: u64 = 5 * 60_000;
const ENROLL_RETRY_MS: u64 = 30 * 60_000;
const BUSY_MS: u64 = 5_000;
const NOT_READY_MS: u32 = 15_000;
const MAX_SLEEP_MS: u64 = 60 * 60_000;
/// Seconds the server's video progress may run past ours before someone else reported it.
const AHEAD_S: f64 = 1.0;
/// Reports from someone else before our run steps back.
const CLASH_AFTER: u32 = 3;
/// How long a quest another app runs stays theirs after its progress last moved.
const YIELD_MS: u64 = 2 * 60_000;
const STATUS_UPDATE: &str = "QUESTS_USER_STATUS_UPDATE";
const ENROLL_BODY: &str = "{\"location\":11,\"is_targeted\":false,\"metadata_raw\":null,\"metadata_sealed\":null}";
const QUEST_KEY: &str = "quest:";

#[expect(clippy::struct_excessive_bools, reason = "one per switch")]
struct Options {
   videos:              bool,
   one_video_at_a_time: bool,
   one_game_at_a_time:  bool,
   direct:              bool,
   auto_enroll:         bool,
   still_previews:      bool,
}

fn switch(key: &str, default: bool) -> bool {
   match settings::get(key) {
      Setting::Switch(on) => on,
      _ => default,
   }
}

fn entry(key: String, title: &str, description: String, kind: FieldKind) -> Field {
   Field {
      key,
      title: title.to_owned(),
      description: (!description.is_empty()).then_some(description),
      kind,
   }
}

/// A titled card, which holds the fields after it up to the next card.
fn card(title: &str, text: &str) -> Field {
   entry(format!("card:{title}"), title, text.to_owned(), FieldKind::Notice(false))
}

const ABOUT: &str = "QuestRunner does your Discord quests for you. Press Accept on a quest and it \
   finishes it on its own. You only come back to claim the reward, and solve the captcha Discord \
   shows when you claim.\n\n\
   Video quests: it reports the video in the background in real time, every few seconds, so it \
   takes as long as the video. By default it watches one video at a time.\n\n\
   Every quest it can do gets a Complete button below, even kinds you turned off. Press Stop to \
   stop that quest.\n\n\
   Play quests: it tells Discord you are playing, with no game running. They can't go faster than \
   their real time, because Discord's servers time them, but several can run at once.";
const BEFORE: &str = "Automating quests breaks Discord's Terms of Service. Discord can suspend \
   quest access, or worse, on accounts it catches. Use it on an account you're fine risking.";
const DIFFERENT: &str = "Questify is mostly a better quest page: sorting, hiding, alerts and \
   more.\n\nQuestRunner only finishes quests. Use both, or either one alone.";
const IDLE: &str = "Nothing running. Accept a quest and it shows up here.";

impl Options {
   fn load() -> Self {
      Self {
         videos:              switch("videos", true),
         one_video_at_a_time: switch("oneVideoAtATime", true),
         one_game_at_a_time:  switch("oneGameAtATime", false),
         direct:              switch("direct", false),
         auto_enroll:         switch("autoEnroll", false),
         still_previews:      switch("stillPreviews", true),
      }
   }

   fn fields() -> [Field; 6] {
      let field = |key: &str, title: &str, description: &str, default| {
         entry(
            key.to_owned(),
            title,
            description.to_owned(),
            FieldKind::Basic(SettingKind::Switch(SwitchSpec {
               default,
               holds: None,
            })),
         )
      };
      [
         field(
            "autoEnroll",
            "Auto Enroll",
            "Accept new quests for you as soon as they appear.",
            false,
         ),
         field("videos", "Videos", "Finish video quests for you, in real time.", true),
         field(
            "oneVideoAtATime",
            "One Video At A Time",
            "Watch one video quest at a time, like a normal person would.",
            true,
         ),
         field(
            "oneGameAtATime",
            "One Game At A Time",
            "Do play quests one at a time instead of all at once. Slower, but looks more like a normal person.",
            false,
         ),
         field(
            "direct",
            "Direct",
            "Also finish play, activity, Xbox and PlayStation quests by telling Discord directly. Riskier: this is the Questify way, which Discord can catch.",
            false,
         ),
         field(
            "stillPreviews",
            "Still Previews",
            "Show quest rewards as still pictures. The looping reward videos make the Quests page lag when you scroll. Applies when Discord next loads its quests.",
            true,
         ),
      ]
   }
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Quests,
   Poll,
   Video,
   Direct,
   Enroll,
   Player,
   Status,
   Stop,
   Still,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
   Video,
   Direct,
}

#[derive(Clone)]
struct Task {
   kind:        Kind,
   name:        String,
   target:      f64,
   application: Option<u64>,
   progress:    f64,
}

#[derive(Clone)]
struct Quest {
   id:        u64,
   name:      String,
   enrolled:  bool,
   completed: bool,
   live:      bool,
   video:     Option<Task>,
   direct:    Option<Task>,
}

impl Task {
   fn plays(&self) -> bool {
      self.kind == Kind::Direct && self.name.starts_with("PLAY_ON_DESKTOP")
   }
}

impl Quest {
   /// The task a run would do, where `forced` runs kinds whose setting is off.
   const fn task(&self, options: &Options, forced: bool) -> Option<&Task> {
      if (options.videos || forced)
         && let Some(video) = &self.video
      {
         return Some(video);
      }
      if options.direct || forced {
         return self.direct.as_ref();
      }
      None
   }
}

struct Run {
   generation: u64,
   kind:       Kind,
   /// Where the run is, in seconds.
   done:       f64,
   /// The last progress we reported.
   sent:       f64,
   /// Times the server was ahead of what we sent.
   foreign:    u32,
   target:     f64,
}

#[derive(Default)]
struct State {
   hooks:            Vec<Interceptor>,
   status:           Option<Subscription>,
   panel:            Option<UserPanel>,
   /// The quest the panel shows.
   shown:            Option<u64>,
   page:             String,
   user:             Option<u64>,
   quests:           HashMap<u64, Quest>,
   runs:             HashMap<u64, Run>,
   failed_at:        HashMap<u64, u64>,
   enroll_failed_at: HashMap<u64, u64>,
   /// Quests another app is running, by when their progress last moved.
   yielded:          HashMap<u64, u64>,
   paused:           HashSet<u64>,
   forced:           HashSet<u64>,
   /// Quests we ran, whose completion gets a toast once.
   ours:             HashSet<u64>,
   cheered:          HashSet<u64>,
   toasted:          HashSet<String>,
   enroll_body:      Option<String>,
   enrolling:        bool,
   generation:       u64,
   /// Bumped on an account switch, so work for the last account stops.
   epoch:            u64,
   seed:             u64,
   polling:          bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn field(value: &Value, path: &[&str]) -> Option<Value> {
   let (first, rest) = path.split_first()?;
   let next = value.get(first)?;
   if rest.is_empty() { Some(next) } else { field(&next, rest) }
}

fn text(value: &Value, path: &[&str]) -> Option<String> {
   field(value, path)?.text().filter(|text| !text.is_empty())
}

fn id(value: &Value, path: &[&str]) -> Option<u64> {
   field(value, path)?.unsigned()
}

/// The quest id in a `/quests/{id}/...` path.
fn quest_of(path: &str) -> Option<u64> {
   path.strip_prefix("/quests/")?.split(['/', '?']).next()?.parse().ok()
}

/// A random delay in `low..high` milliseconds, so reports don't land on a fixed beat.
fn jitter(low: u64, high: u64) -> u64 {
   STATE.with_borrow_mut(|state| {
      if state.seed == 0 {
         state.seed = now() | 1;
      }
      state.seed ^= state.seed << 13;
      state.seed ^= state.seed >> 7;
      state.seed ^= state.seed << 17;
      low + state.seed % (high - low).max(1)
   })
}

async fn wait(mut ms: u64) {
   while ms > 0 {
      let slice = ms.min(MAX_SLEEP_MS);
      sleep(u32::try_from(slice).unwrap_or(u32::MAX)).await;
      ms -= slice;
   }
}

/// Milliseconds since the epoch for Discord's ISO 8601 timestamps, like
/// `2025-01-15T00:00:00+00:00` or `2025-01-15T00:00:00.000Z`.
fn parse_time(text: &str) -> Option<u64> {
   let num = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
   let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
   let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
   let rest = text.get(19..)?;
   let rest = rest.strip_prefix('.').map_or(rest, |fraction| {
      fraction.trim_start_matches(|c: char| c.is_ascii_digit())
   });
   let offset = match rest.as_bytes().first() {
      None | Some(b'Z') => 0,
      Some(sign @ (b'+' | b'-')) => {
         let hours = rest.get(1..3)?.parse::<i64>().ok()?;
         let minutes = rest.get(4..6)?.parse::<i64>().ok()?;
         let total = (hours * 60 + minutes) * 60;
         if *sign == b'+' { total } else { -total }
      },
      _ => return None,
   };
   let y = if month <= 2 { year - 1 } else { year };
   let era = y.div_euclid(400);
   let yoe = y - era * 400;
   let mp = (month + 9) % 12;
   let doy = (153 * mp + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   let days = era * 146_097 + doe - 719_468;
   let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
   u64::try_from(seconds).ok().map(|seconds| seconds * 1000)
}

/// `M:SS` for `seconds`, or `H:MM:SS` past an hour.
fn clock(seconds: f64) -> String {
   #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped above 0")]
   let seconds = seconds.max(0.0) as u64;
   let minutes = seconds / 60;
   if minutes >= 60 {
      format!("{}:{:02}:{:02}", minutes / 60, minutes % 60, seconds % 60)
   } else {
      format!("{minutes}:{:02}", seconds % 60)
   }
}

/// The server's progress when it ran past both where we are and what we sent, which means
/// another client reported it.
fn ahead_of(done: f64, sent: f64, server: f64) -> Option<f64> {
   (server > done.max(sent) + AHEAD_S).then_some(server)
}

/// The video and direct tasks a quest offers, whatever the settings.
fn read_tasks(quest: &Value) -> Option<(Option<Task>, Option<Task>)> {
   let config = field(quest, &["config", "task_config_v2"])?;
   let tasks = config.get("tasks")?;
   if text(&config, &["join_operator"]).as_deref() == Some("and") && tasks.entries().len() > 1 {
      return None;
   }
   let application = |task: &Value| {
      field(task, &["applications"])
         .and_then(|apps| apps.items().first().and_then(|app| id(app, &["id"])))
         .or_else(|| id(quest, &["config", "application", "id"]))
   };
   let build = |kind, name: &str| {
      let task = tasks.get(name)?;
      Some(Task {
         kind,
         target: task.get("target")?.number()?,
         application: application(&task),
         progress: field(quest, &["user_status", "progress", name, "value"])
            .and_then(|value| value.number())
            .unwrap_or(0.0),
         name: name.to_owned(),
      })
   };
   let video = ["WATCH_VIDEO", "WATCH_VIDEO_ON_MOBILE"]
      .into_iter()
      .find_map(|name| build(Kind::Video, name));
   let direct = ["PLAY_ON_DESKTOP", "PLAY_ON_DESKTOP_V2", "PLAY_ACTIVITY", "PLAY_ON_XBOX", "PLAY_ON_PLAYSTATION"]
      .into_iter()
      .find_map(|name| build(Kind::Direct, name));
   Some((video, direct))
}

fn read_quest(quest: &Value, at: u64) -> Option<Quest> {
   let quest_id = id(quest, &["id"])?;
   let starts = text(quest, &["config", "starts_at"]).and_then(|t| parse_time(&t));
   let expires = text(quest, &["config", "expires_at"]).and_then(|t| parse_time(&t));
   let live = starts.is_none_or(|starts| starts <= at) && expires.is_none_or(|ends| ends > at);
   let (video, direct) = read_tasks(quest).unwrap_or_default();
   Some(Quest {
      id: quest_id,
      name: text(quest, &["config", "messages", "quest_name"]).unwrap_or_else(|| quest_id.to_string()),
      enrolled: text(quest, &["user_status", "enrolled_at"]).is_some(),
      completed: text(quest, &["user_status", "completed_at"]).is_some(),
      live,
      video,
      direct,
   })
}

fn notice(key: String, text: &str) {
   let fresh = STATE.with_borrow_mut(|state| state.toasted.insert(key));
   if fresh {
      notify("QuestRunner", Some(text), false);
   }
   write(Level::Warn, text);
}

fn problem(quest: &str, message: &str) {
   notice(format!("{quest}:{message}"), &format!("{quest}: {message}"));
}

/// Forgets everything about the last account once another is in front.
fn sync_user() {
   let user = current_user();
   let switched = STATE.with_borrow_mut(|state| {
      if state.user == user {
         return false;
      }
      state.user = user;
      state.quests.clear();
      state.runs.clear();
      state.failed_at.clear();
      state.enroll_failed_at.clear();
      state.yielded.clear();
      state.paused.clear();
      state.forced.clear();
      state.ours.clear();
      state.cheered.clear();
      state.enroll_body = None;
      state.enrolling = false;
      state.epoch += 1;
      true
   });
   if switched {
      show();
   }
}

fn wants_enroll(state: &State, quest: &Quest, options: &Options, at: u64) -> bool {
   let forced = state.forced.contains(&quest.id);
   quest.live
      && !quest.completed
      && !quest.enrolled
      && !state.paused.contains(&quest.id)
      && (forced || options.auto_enroll)
      && quest.task(options, forced).is_some()
      && at.saturating_sub(state.enroll_failed_at.get(&quest.id).copied().unwrap_or(0)) >= ENROLL_RETRY_MS
}

/// Stops runs that no longer apply and starts the ones that do.
fn decide() {
   let options = Options::load();
   let at = now();
   let mut start = Vec::new();
   let mut done = Vec::new();
   let enroll = STATE.with_borrow_mut(|state| {
      let mut ids = state.quests.keys().copied().collect::<Vec<_>>();
      ids.sort_unstable();
      let mut videos = state.runs.values().filter(|run| run.kind == Kind::Video).count();
      // Dropped first, so the setting can come on while several run.
      let playing = |state: &State, id: &u64| {
         state.runs.get(id).is_some_and(|run| run.kind == Kind::Direct)
            && state
               .quests
               .get(id)
               .and_then(|quest| quest.direct.as_ref())
               .is_some_and(Task::plays)
      };
      let mut games = ids.iter().filter(|id| playing(state, id)).copied().collect::<Vec<_>>();
      if options.one_game_at_a_time {
         for extra in games.split_off(games.len().min(1)) {
            state.runs.remove(&extra);
         }
      }
      let mut games = games.len();
      let mut enroll = false;
      for id in ids {
         let quest = state.quests[&id].clone();
         if quest.completed || !quest.live {
            let ran = state.runs.remove(&id).is_some();
            if quest.completed && (ran || state.ours.contains(&id)) && state.cheered.insert(id) {
               done.push(quest.name);
            }
            state.forced.remove(&id);
            state.paused.remove(&id);
            state.yielded.remove(&id);
            continue;
         }
         if state.paused.contains(&id) {
            state.runs.remove(&id);
            continue;
         }
         let task = quest.task(&options, state.forced.contains(&id));
         if let Some(run) = state.runs.get(&id) {
            if task.is_none_or(|task| task.kind != run.kind) {
               state.runs.remove(&id);
            }
            continue;
         }
         let Some(task) = task else { continue };
         if !quest.enrolled {
            enroll |= wants_enroll(state, &quest, &options, at);
            continue;
         }
         if state.yielded.get(&id).is_some_and(|since| at.saturating_sub(*since) < YIELD_MS)
            || at.saturating_sub(state.failed_at.get(&id).copied().unwrap_or(0)) < RETRY_MS
         {
            continue;
         }
         if task.kind == Kind::Video && options.one_video_at_a_time && videos > 0 {
            continue;
         }
         if task.plays() && options.one_game_at_a_time && games > 0 {
            continue;
         }
         if task.kind == Kind::Video {
            videos += 1;
         }
         if task.plays() {
            games += 1;
         }
         state.generation += 1;
         state.runs.insert(id, Run {
            generation: state.generation,
            kind:       task.kind,
            done:       task.progress.min(task.target),
            sent:       task.progress,
            foreign:    0,
            target:     task.target,
         });
         state.ours.insert(id);
         start.push((id, task.kind));
      }
      let known = state.quests.keys().copied().collect::<HashSet<_>>();
      state.runs.retain(|quest, _| known.contains(quest));
      let go = enroll && !state.enrolling;
      if go {
         state.enrolling = true;
      }
      go.then_some(state.epoch)
   });
   for name in done {
      toast(&format!("Quest done: {name}"));
   }
   for (quest, kind) in start {
      let hook = match kind {
         Kind::Video => Hook::Video,
         Kind::Direct => Hook::Direct,
      };
      defer(hook.into(), quest);
   }
   if let Some(epoch) = enroll {
      defer(Hook::Enroll.into(), epoch);
   }
   show();
}

fn evaluate(list: &[Value]) {
   sync_user();
   let at = now();
   let quests = list
      .iter()
      .filter_map(|quest| read_quest(quest, at))
      .map(|quest| (quest.id, quest))
      .collect();
   STATE.with_borrow_mut(|state| state.quests = quests);
   decide();
}

/// A run hears the server's progress `server`. A video run jumps to it when another client
/// reported past us, and counts how often that happens.
fn heard(run: &mut Run, server: f64) {
   if run.kind == Kind::Direct {
      run.done = server.min(run.target);
      return;
   }
   if let Some(server) = ahead_of(run.done, run.sent, server) {
      run.done = server.min(run.target);
      run.foreign += 1;
   }
}

/// A quest's user status, from the gateway or an enroll reply, lands in the cache. Whether the
/// quest just became enrolled, or none when it isn't a quest we know.
fn apply_status(quest: u64, status: &Value) -> Option<bool> {
   let at = now();
   STATE.with_borrow_mut(|state| {
      let State {
         quests,
         runs,
         yielded,
         ..
      } = state;
      let cached = quests.get_mut(&quest)?;
      let was = cached.enrolled;
      if status.get("enrolled_at").is_some() {
         cached.enrolled = text(status, &["enrolled_at"]).is_some();
      }
      if status.get("completed_at").is_some() {
         cached.completed = text(status, &["completed_at"]).is_some();
      }
      for task in [&mut cached.video, &mut cached.direct].into_iter().flatten() {
         let Some(server) = field(status, &["progress", &task.name, "value"]).and_then(|value| value.number())
         else {
            continue;
         };
         if let Some(run) = runs.get_mut(&quest).filter(|run| run.kind == task.kind) {
            heard(run, server);
         } else if server > task.progress
            && let Some(since) = yielded.get_mut(&quest)
         {
            *since = at;
         }
         task.progress = server;
      }
      Some(!was && cached.enrolled)
   })
}

/// Tells the user a quest that just became enrolled is being watched, or waits its turn.
fn announce(quest: u64) {
   let options = Options::load();
   let message = STATE.with_borrow(|state| {
      let cached = state.quests.get(&quest)?;
      let task = cached.task(&options, state.forced.contains(&quest))?;
      if task.kind != Kind::Video {
         return None;
      }
      if state.runs.contains_key(&quest) {
         Some(format!("{}: QuestRunner is watching it in the background.", cached.name))
      } else if options.one_video_at_a_time && state.runs.values().any(|run| run.kind == Kind::Video) {
         Some(format!("{}: queued. QuestRunner watches one video at a time, in the background.", cached.name))
      } else {
         None
      }
   });
   if let Some(message) = message {
      toast(&message);
   }
}

/// A user status heard for `fallback` when it names no quest itself.
fn heard_status(fallback: Option<u64>, status: &Value) {
   sync_user();
   if let (Some(user), Some(me)) = (id(status, &["user_id"]), current_user())
      && user != me
   {
      return;
   }
   let Some(quest) = id(status, &["quest_id"]).or(fallback) else {
      return;
   };
   match apply_status(quest, status) {
      Some(enrolled) => {
         decide();
         if enrolled {
            announce(quest);
         }
      },
      None => defer(Hook::Poll.into(), 1),
   }
}

fn draw_panel(state: &mut State) {
   let mut ids = state.runs.keys().copied().collect::<Vec<_>>();
   ids.sort_unstable_by_key(|id| (state.runs[id].kind != Kind::Video, *id));
   state.shown = ids.first().copied();
   let Some(panel) = &state.panel else { return };
   let Some(run) = state.shown.and_then(|id| state.runs.get(&id)) else {
      panel.update(None);
      return;
   };
   let quest = state.shown.unwrap_or_default();
   let name = state
      .quests
      .get(&quest)
      .map_or_else(|| quest.to_string(), |quest| quest.name.clone());
   let mut subtitle = note(run);
   if ids.len() > 1 {
      let _ = write!(subtitle, " (+{} more)", ids.len() - 1);
   }
   #[expect(clippy::cast_possible_truncation, reason = "a fraction")]
   let value = (run.done / run.target.max(1.0)).clamp(0.0, 1.0) as f32;
   panel.update(Some(&Panel {
      image: None,
      title: name,
      subtitle,
      progress: Some(PanelProgress {
         value,
         start: clock(run.done),
         end: clock(run.target),
      }),
      buttons: vec![PanelButton {
         tag:    Hook::Stop.into(),
         label:  "Stop".to_owned(),
         icon:   None,
         active: false,
      }],
   }));
}

/// Leaves the client the picture of each reward that has a looping video too.
fn still(quests: &Value) {
   for quest in quests.items() {
      let Some(rewards) = field(&quest, &["config", "rewards_config", "rewards"]) else {
         continue;
      };
      for reward in rewards.items() {
         if text(&reward, &["asset_video"]).is_some()
            && text(&reward, &["asset"]).is_some_and(|asset| is_picture(&asset))
         {
            reward.set("asset_video", "null");
         }
      }
   }
}

/// Whether a reward's asset is no video itself.
fn is_picture(asset: &str) -> bool {
   let path = asset.split(['?', '#']).next().unwrap_or_default();
   ![".mp4", ".webm", ".mov"]
      .iter()
      .any(|video| path.to_ascii_lowercase().ends_with(video))
}

/// Where a run is, as the panel and the settings page say it.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "seconds")]
fn note(run: &Run) -> String {
   let (done, target) = (run.done.max(0.0) as u64, run.target.max(0.0) as u64);
   match run.kind {
      Kind::Video => format!("Watching {done}/{target}s"),
      Kind::Direct => format!("{}/{} min (direct)", done / 60, target.div_ceil(60)),
   }
}

/// What the settings page says about a quest that isn't running, and whether its button stops it.
fn status_of(state: &State, quest: &Quest, options: &Options, at: u64) -> (&'static str, bool) {
   let forced = state.forced.contains(&quest.id);
   if state.paused.contains(&quest.id) {
      return ("stopped by you. Press Complete to start it again", false);
   }
   if quest.task(options, forced).is_none() {
      return ("this kind of quest is turned off. Press Complete to do it anyway", false);
   }
   if !quest.enrolled {
      return if wants_enroll(state, quest, options, at) {
         ("accepting it soon", true)
      } else {
         ("not accepted yet", false)
      };
   }
   if state.yielded.get(&quest.id).is_some_and(|since| at.saturating_sub(*since) < YIELD_MS) {
      return ("another Discord app is running it", false);
   }
   if at.saturating_sub(state.failed_at.get(&quest.id).copied().unwrap_or(0)) < RETRY_MS {
      return ("trying again soon", true);
   }
   ("waiting for its turn", true)
}

fn stops(state: &State, quest: &Quest, options: &Options) -> bool {
   state.runs.contains_key(&quest.id) || status_of(state, quest, options, now()).1
}

fn page(state: &State, options: &Options) -> Vec<Field> {
   let at = now();
   let mut quests = state
      .quests
      .values()
      .filter(|quest| quest.live && !quest.completed && (quest.video.is_some() || quest.direct.is_some()))
      .collect::<Vec<_>>();
   quests.sort_unstable_by_key(|quest| quest.id);
   let button = |quest: &Quest, label: &str, text: &str| {
      entry(
         format!("{QUEST_KEY}{}", quest.id),
         label,
         format!("{}\n{text}", quest.name),
         FieldKind::Basic(SettingKind::Button(None)),
      )
   };
   let mut fields = vec![
      card("What is this?", ABOUT),
      card("Before you use it", BEFORE),
      card("How is this different from Questify?", DIFFERENT),
      card("Running now", if state.runs.is_empty() { IDLE } else { "" }),
   ];
   let (running, waiting): (Vec<_>, Vec<_>) = quests
      .into_iter()
      .partition(|quest| state.runs.contains_key(&quest.id));
   for quest in running {
      fields.push(button(quest, "Stop", &note(&state.runs[&quest.id])));
   }
   if !waiting.is_empty() {
      fields.push(entry(
         "heading:Waiting".to_owned(),
         "Waiting",
         String::new(),
         FieldKind::Notice(false),
      ));
   }
   for quest in waiting {
      let (status, stops) = status_of(state, quest, options, at);
      let label = if stops {
         "Stop".to_owned()
      } else if quest.enrolled {
         quest.task(options, true).map_or_else(
            || "Complete".to_owned(),
            |task| format!("Complete ({})", clock(task.target - task.progress)),
         )
      } else {
         "Accept and finish".to_owned()
      };
      fields.push(button(quest, &label, status));
   }
   fields.push(card("Settings", ""));
   fields.extend(Options::fields());
   fields
}

/// Redraws the panel, and the settings page when what it says changed.
fn show() {
   let options = Options::load();
   let fields = STATE.with_borrow_mut(|state| {
      draw_panel(state);
      let fields = page(state, &options);
      let drawn = fields
         .iter()
         .map(|field| format!("{}|{}|{:?}", field.key, field.title, field.description))
         .collect::<Vec<_>>()
         .join("\n");
      (drawn != state.page).then(|| {
         state.page = drawn;
         fields
      })
   });
   if let Some(fields) = fields {
      settings::define_page(&fields);
   }
}

fn stop(quest: u64) {
   STATE.with_borrow_mut(|state| {
      state.paused.insert(quest);
      state.forced.remove(&quest);
      state.runs.remove(&quest);
   });
   decide();
}

fn complete(quest: u64) {
   STATE.with_borrow_mut(|state| {
      state.forced.insert(quest);
      state.paused.remove(&quest);
      state.failed_at.remove(&quest);
      state.enroll_failed_at.remove(&quest);
      state.yielded.remove(&quest);
   });
   decide();
}

async fn refresh() -> bool {
   match get("/quests/@me".to_owned()).await {
      Ok(response) if response.status == 200 => {
         let quests = Value::parse(&response.body)
            .and_then(|body| body.get("quests"))
            .map_or_else(Vec::new, |quests| quests.items());
         evaluate(&quests);
         true
      },
      Ok(response) => {
         write(Level::Warn, &format!("quest list: HTTP {}", response.status));
         false
      },
      Err(err) => {
         write(Level::Debug, &format!("quest list: {}", err.name()));
         false
      },
   }
}

/// Accepts the quests `decide` wants accepted, one at a time.
async fn enroll_all(epoch: u64) {
   let mut busy = 0;
   loop {
      let options = Options::load();
      let at = now();
      let next = STATE.with_borrow(|state| {
         if state.epoch != epoch {
            return None;
         }
         let mut quests = state
            .quests
            .values()
            .filter(|quest| wants_enroll(state, quest, &options, at))
            .collect::<Vec<_>>();
         quests.sort_unstable_by_key(|quest| quest.id);
         let quest = quests.first()?;
         let body = state.enroll_body.clone().unwrap_or_else(|| ENROLL_BODY.to_owned());
         Some((quest.id, quest.name.clone(), body))
      });
      let Some((quest, name, body)) = next else { break };
      let reply = send(Write {
         method: WriteMethod::Post,
         path:   format!("/quests/{quest}/enroll"),
         body:   Some(body),
      })
      .await;
      if STATE.with_borrow(|state| state.epoch != epoch) {
         return;
      }
      match reply {
         Ok(response) if (200..300).contains(&response.status) => {
            busy = 0;
            match Value::parse(&response.body) {
               Some(status) => heard_status(Some(quest), &status),
               None => defer(Hook::Poll.into(), 1),
            }
         },
         Ok(response)
            if busy < 5
               && (response.status == 429 || response.body.contains("previous_in_flight_request")) =>
         {
            busy += 1;
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped")]
            let after = Value::parse(&response.body)
               .and_then(|body| body.get("retry_after"))
               .and_then(|after| after.number())
               .map_or(0, |after| (after.clamp(0.0, 3600.0) * 1000.0) as u64);
            wait(after.max(BUSY_MS)).await;
            continue;
         },
         failed => {
            busy = 0;
            let status = failed.map_or_else(|_| "offline".to_owned(), |response| format!("HTTP {}", response.status));
            write(Level::Warn, &format!("enroll {name}: {status}"));
            let forced = STATE.with_borrow_mut(|state| {
               state.enroll_failed_at.insert(quest, now());
               state.forced.remove(&quest)
            });
            if forced {
               toast(&format!("Discord didn't accept {name}. Press the button to try again."));
            }
            show();
         },
      }
      wait(jitter(3000, 7000)).await;
   }
   STATE.with_borrow_mut(|state| {
      if state.epoch == epoch {
         state.enrolling = false;
      }
   });
}

/// Whether the run started as `generation` still owns `quest`.
fn current(quest: u64, generation: u64) -> bool {
   STATE.with_borrow(|state| state.runs.get(&quest).is_some_and(|run| run.generation == generation))
}

fn finish(quest: u64, generation: u64, completed: bool) {
   let name = STATE.with_borrow_mut(|state| {
      if state.runs.get(&quest).is_some_and(|run| run.generation == generation) {
         state.runs.remove(&quest);
      }
      if !completed {
         state.failed_at.insert(quest, now());
      }
      if let Some(cached) = state.quests.get_mut(&quest)
         && completed
      {
         cached.completed = true;
      }
      (completed && state.cheered.insert(quest)).then(|| {
         state
            .quests
            .get(&quest)
            .map_or_else(|| quest.to_string(), |quest| quest.name.clone())
      })
   });
   if let Some(name) = name {
      toast(&format!("Quest done: {name}"));
   }
   show();
   defer(Hook::Poll.into(), 1);
}

enum Report {
   Progress(f64, bool),
   RateLimited,
   Refused(u16),
   Offline,
}

async fn post(path: String, body: String, task: &str) -> Report {
   let Ok(response) = send(Write {
      method: WriteMethod::Post,
      path,
      body: Some(body),
   })
   .await
   else {
      return Report::Offline;
   };
   match response.status {
      200..=299 => {
         let body = Value::parse(&response.body);
         let progress = body
            .as_ref()
            .and_then(|body| field(body, &["progress", task, "value"]))
            .and_then(|value| value.number())
            .unwrap_or(0.0);
         let done = body
            .as_ref()
            .and_then(|body| text(body, &["completed_at"]))
            .is_some();
         Report::Progress(progress, done)
      },
      429 => Report::RateLimited,
      status => Report::Refused(status),
   }
}

fn snapshot(quest: u64) -> Option<(String, Task)> {
   let options = Options::load();
   STATE.with_borrow(|state| {
      let cached = state.quests.get(&quest)?;
      let task = cached.task(&options, state.forced.contains(&quest))?;
      Some((cached.name.clone(), task.clone()))
   })
}

/// Where the run started as `generation` is, and how often someone else reported for it.
fn peek(quest: u64, generation: u64) -> Option<(f64, u32)> {
   STATE.with_borrow(|state| {
      let run = state.runs.get(&quest).filter(|run| run.generation == generation)?;
      Some((run.done, run.foreign))
   })
}

/// Moves the run `step` seconds on and returns the timestamp to report, exact at the end.
fn advance(quest: u64, generation: u64, step: f64) -> Option<f64> {
   STATE.with_borrow_mut(|state| {
      let run = state.runs.get_mut(&quest).filter(|run| run.generation == generation)?;
      run.done = (run.done + step).min(run.target);
      let at = if run.done >= run.target { run.target } else { (run.done * 1e6).round() / 1e6 };
      run.sent = at;
      draw_panel(state);
      Some(at)
   })
}

/// Another app is running the quest too: step back instead of fighting over it.
fn step_back(quest: u64, generation: u64, name: &str) {
   STATE.with_borrow_mut(|state| {
      if state.runs.get(&quest).is_some_and(|run| run.generation == generation) {
         state.runs.remove(&quest);
      }
      state.yielded.insert(quest, now());
   });
   notice(
      format!("{quest}:clash"),
      &format!("Another Discord app is also running {name}. QuestRunner stepped back."),
   );
   show();
}

async fn run_video(quest: u64) {
   let Some(generation) = STATE.with_borrow(|state| state.runs.get(&quest).map(|run| run.generation))
   else {
      return;
   };
   let Some((name, task)) = snapshot(quest) else {
      finish(quest, generation, false);
      return;
   };
   show();
   loop {
      let Some((done, foreign)) = peek(quest, generation) else {
         return;
      };
      if foreign >= CLASH_AFTER {
         step_back(quest, generation, &name);
         return;
      }
      if done >= task.target {
         break;
      }
      #[expect(clippy::cast_precision_loss, reason = "a few seconds")]
      let step = (jitter(6000, 8000) as f64 / 1000.0).min(task.target - done);
      #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "under 8 s")]
      sleep((step * 1000.0) as u32).await;
      let Some(timestamp) = advance(quest, generation, step) else {
         return;
      };
      match post(
         format!("/quests/{quest}/video-progress"),
         format!("{{\"timestamp\":{timestamp}}}"),
         &task.name,
      )
      .await
      {
         Report::Progress(_, true) => {
            finish(quest, generation, true);
            return;
         },
         Report::Progress(server, false) => {
            STATE.with_borrow_mut(|state| {
               if let Some(run) = state.runs.get_mut(&quest).filter(|run| run.generation == generation) {
                  heard(run, server);
               }
               draw_panel(state);
            });
         },
         Report::RateLimited => {
            problem(&name, "Discord is rate limiting quest progress. Trying again in 5 minutes.");
            finish(quest, generation, false);
            return;
         },
         Report::Refused(status) => {
            problem(&name, &format!("Discord refused the video progress (HTTP {status})."));
            finish(quest, generation, false);
            return;
         },
         Report::Offline => {
            finish(quest, generation, false);
            return;
         },
      }
   }
   // Progress can land a moment after the last report; the next poll confirms it.
   finish(quest, generation, false);
   STATE.with_borrow_mut(|state| {
      state.failed_at.insert(quest, now().saturating_sub(RETRY_MS - 30_000));
   });
   show();
}

/// A DM, or failing that a voice channel, for activity quests' `call:{channel}:1` stream key.
async fn activity_channel() -> Option<u64> {
   let response = get("/users/@me/channels".to_owned()).await.ok()?;
   let channels = Value::parse(&response.body)?.items();
   channels.iter().find_map(|channel| id(channel, &["id"]))
}

async fn heartbeat(quest: u64, task: &Task, stream: Option<u64>, terminal: bool) -> Report {
   let mut body = vec![format!("\"terminal\":{terminal}")];
   if let Some(channel) = stream {
      body.push(format!("\"stream_key\":\"call:{channel}:1\""));
   } else if let Some(app) = task.application {
      body.push(format!("\"application_id\":\"{app}\""));
   }
   post(format!("/quests/{quest}/heartbeat"), format!("{{{}}}", body.join(",")), &task.name).await
}

async fn run_direct(quest: u64) {
   let Some((generation, epoch)) =
      STATE.with_borrow(|state| state.runs.get(&quest).map(|run| (run.generation, state.epoch)))
   else {
      return;
   };
   let Some((name, task)) = snapshot(quest) else {
      finish(quest, generation, false);
      return;
   };
   show();
   let stream = if task.name == "PLAY_ACTIVITY" {
      let Some(channel) = activity_channel().await else {
         problem(&name, "Needs at least one DM to work.");
         finish(quest, generation, false);
         return;
      };
      Some(channel)
   } else {
      None
   };
   let mut failures = 0;
   let mut overshoot = 0;
   let mut beats = 0;
   while current(quest, generation) {
      let progress = match heartbeat(quest, &task, stream, false).await {
         Report::Progress(_, true) => {
            finish(quest, generation, true);
            return;
         },
         Report::Progress(progress, false) => {
            failures = 0;
            beats += 1;
            STATE.with_borrow_mut(|state| {
               if let Some(run) = state.runs.get_mut(&quest).filter(|run| run.generation == generation) {
                  heard(run, progress);
               }
               draw_panel(state);
            });
            progress
         },
         Report::RateLimited => {
            problem(&name, "Discord is rate limiting quest progress. Trying again in 5 minutes.");
            finish(quest, generation, false);
            return;
         },
         Report::Refused(_) | Report::Offline => {
            failures += 1;
            if failures >= 3 {
               problem(&name, "Discord keeps refusing the heartbeats. Trying again in 5 minutes.");
               finish(quest, generation, false);
               return;
            }
            0.0
         },
      };
      if progress >= task.target {
         overshoot += 1;
         if overshoot > 3 {
            finish(quest, generation, false);
            return;
         }
      }
      #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped above 0")]
      let left = ((task.target - progress).max(0.0) * 1000.0) as u64;
      let pause = if left == 0 {
         jitter(4000, 7000)
      } else if left < HEARTBEAT_MS {
         left + 1500
      } else {
         HEARTBEAT_MS + jitter(0, 1500)
      };
      wait(pause).await;
   }
   // Stopping early is the one case a real client reports, unless another account is in front.
   if beats > 0 && STATE.with_borrow(|state| state.epoch == epoch) {
      let _ = heartbeat(quest, &task, stream, true).await;
   }
}

fn route(method: Method, suffix: &str) -> Route {
   Route {
      method:   Some(method),
      endpoint: Endpoint::Path(Pattern {
         prefix: "/quests/".to_owned(),
         suffix: Some(suffix.to_owned()),
      }),
   }
}

struct QuestRunner;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   grants: [discord_write, gateway],
   description: "Does your Discord quests for you. Accept a quest and it finishes by itself: videos in real time, and play quests by telling Discord directly if you turn that on. Open settings for the full explanation.",
   version: "1.4.0",
   author: "Cindercord",
   warning: "Automating quests is against Discord's rules and can get quest access suspended",
   enabled: false,
   min_sunbird: "2026.12.20.1823",
)]
impl Plugin for QuestRunner {
   async fn init() -> Result<(), String> {
      let hooks = vec![
         observe(Hook::Quests.into(), &Route {
            method:   Some(Method::Get),
            endpoint: Endpoint::Path(Pattern {
               prefix: "/quests/@me".to_owned(),
               suffix: Some("/@me".to_owned()),
            }),
         }),
         intercept_responses(Hook::Still.into(), &Route {
            method:   Some(Method::Get),
            endpoint: Endpoint::Path(Pattern {
               prefix: "/quests/@me".to_owned(),
               suffix: Some("/@me".to_owned()),
            }),
         }),
         observe(Hook::Enroll.into(), &route(Method::Post, "/enroll")),
         intercept_requests(Hook::Enroll.into(), &route(Method::Post, "/enroll")),
         intercept_requests(Hook::Player.into(), &route(Method::Post, "/video-progress")),
      ];
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let status = subscribe(Hook::Status.into(), STATUS_UPDATE, all)
         .inspect_err(|err| {
            write(
               Level::Info,
               &format!("{STATUS_UPDATE} unavailable ({}), progress comes from the quests list", err.name()),
            );
         })
         .ok();
      // Phones have no user panel.
      let panel = add_user_panel(None).ok();
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.status = status;
         state.panel = panel;
         state.user = current_user();
      });
      show();
      defer(Hook::Poll.into(), 0);
      Ok(())
   }

   async fn account_switched(_user: u64) {
      sync_user();
      defer(Hook::Poll.into(), 1);
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let json = payload.json();
      let status = json.get("user_status").unwrap_or(json);
      heard_status(None, &status);
   }

   fn discord_request(tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      match tag {
         // Discord's own player would report the same quest beside our run.
         Hook::Player
            if quest_of(&request.path)
               .is_some_and(|quest| STATE.with_borrow(|state| state.runs.contains_key(&quest))) =>
         {
            RequestVerdict::Drop
         },
         Hook::Enroll => {
            if let Some(sent) = body.text().filter(|sent| Value::parse(sent).is_some()) {
               STATE.with_borrow_mut(|state| state.enroll_body = Some(sent));
            }
            RequestVerdict::Keep
         },
         _ => RequestVerdict::Keep,
      }
   }

   async fn discord_response(tag: Hook, request: Request, status: u16, body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      match tag {
         Hook::Quests => {
            if let Some(quests) = body.json().and_then(|json| json.get("quests")) {
               evaluate(&quests.items());
            }
         },
         Hook::Enroll => {
            match body.json() {
               Some(json) => heard_status(quest_of(&request.path), &json),
               None => defer(Hook::Poll.into(), 1),
            }
         },
         _ => {},
      }
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if (200..300).contains(&status) && Options::load().still_previews {
         still(&body.json()?.get("quests")?);
      }
      None
   }

   async fn setting_changed(_key: String, _value: Setting) {
      defer(Hook::Poll.into(), 1);
   }

   async fn setting_pressed(key: String) {
      let Some(quest) = key.strip_prefix(QUEST_KEY).and_then(|quest| quest.parse::<u64>().ok()) else {
         return;
      };
      let options = Options::load();
      let stops = STATE.with_borrow(|state| {
         state
            .quests
            .get(&quest)
            .is_some_and(|cached| stops(state, cached, &options))
      });
      if stops { stop(quest) } else { complete(quest) }
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      if tag == Hook::Stop
         && matches!(event, ui_handler::Event::Press)
         && let Some(quest) = STATE.with_borrow(|state| state.shown)
      {
         stop(quest);
      }
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Video => run_video(id).await,
         Hook::Direct => run_direct(id).await,
         Hook::Enroll => enroll_all(id).await,
         // Id 0 is the one long poll; other ids ask for a single refresh.
         Hook::Poll if id != 0 => {
            refresh().await;
         },
         Hook::Poll => {
            if STATE.with_borrow_mut(|state| std::mem::replace(&mut state.polling, true)) {
               return;
            }
            loop {
               if current_user().is_some() && refresh().await {
                  wait(POLL_MS + jitter(0, 30_000)).await;
               } else {
                  sleep(NOT_READY_MS).await;
               }
            }
         },
         Hook::Quests | Hook::Player | Hook::Status | Hook::Stop | Hook::Still => {},
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn times() {
      assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
      assert_eq!(parse_time("2025-01-15T00:00:00+00:00"), Some(1_736_899_200_000));
      assert_eq!(parse_time("2025-01-15T00:00:00.000Z"), Some(1_736_899_200_000));
      assert_eq!(parse_time("2025-01-15T02:30:00+02:30"), Some(1_736_899_200_000));
      assert_eq!(parse_time("2025-01-14T21:00:00-03:00"), Some(1_736_899_200_000));
      assert_eq!(parse_time("2024-02-29T12:00:00.123456+00:00"), Some(1_709_208_000_000));
      assert_eq!(parse_time("not a time"), None);
      assert_eq!(parse_time("2025-01-15T00:00:00Q"), None);
   }

   #[test]
   fn clocks() {
      assert_eq!(clock(0.0), "0:00");
      assert_eq!(clock(-3.0), "0:00");
      assert_eq!(clock(65.9), "1:05");
      assert_eq!(clock(3725.0), "1:02:05");
   }

   #[test]
   fn paths() {
      assert_eq!(quest_of("/quests/123/video-progress"), Some(123));
      assert_eq!(quest_of("/quests/123/enroll?x=1"), Some(123));
      assert_eq!(quest_of("/quests/@me"), None);
      assert_eq!(quest_of("/users/@me"), None);
   }

   #[test]
   fn server_ahead() {
      assert_eq!(ahead_of(30.0, 30.0, 30.0), None);
      assert_eq!(ahead_of(30.0, 30.0, 30.9), None);
      assert_eq!(ahead_of(30.0, 30.0, 12.0), None);
      assert_eq!(ahead_of(30.0, 30.0, 45.0), Some(45.0));
      assert_eq!(ahead_of(20.0, 30.0, 30.5), None);
   }

   fn run(kind: Kind, done: f64) -> Run {
      Run {
         generation: 1,
         kind,
         done,
         sent: done,
         foreign: 0,
         target: 100.0,
      }
   }

   #[test]
   fn resync() {
      let mut video = run(Kind::Video, 10.0);
      heard(&mut video, 10.0);
      assert_eq!((video.done, video.foreign), (10.0, 0));
      heard(&mut video, 40.0);
      assert_eq!((video.done, video.foreign), (40.0, 1));
      heard(&mut video, 500.0);
      assert_eq!((video.done, video.foreign), (100.0, 2));

      let mut direct = run(Kind::Direct, 10.0);
      heard(&mut direct, 70.0);
      assert_eq!((direct.done, direct.foreign), (70.0, 0));
   }
}
