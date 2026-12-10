use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Route,
      get,
      observe,
   },
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::Body,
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
   ui::{
      notify,
      toast,
   },
};

const POLL_MS: u64 = 5 * 60_000;
const HEARTBEAT_MS: u64 = 60_000;
const RETRY_MS: u64 = 5 * 60_000;
const NOT_READY_MS: u32 = 15_000;
const MAX_SLEEP_MS: u64 = 60 * 60_000;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "videos",
      title = "Videos",
      description = "Finish video quests for you, in real time.",
      default = true
   )]
   videos:              bool,
   #[setting(
      key = "oneVideoAtATime",
      title = "One video at a time",
      description = "Watch one video quest at a time, like a normal person would.",
      default = true
   )]
   one_video_at_a_time: bool,
   #[setting(
      key = "direct",
      title = "Direct heartbeats",
      description = "Also finish play, activity, Xbox and PlayStation quests by telling Discord \
                     directly. Riskier: Discord can catch it.",
      default = false
   )]
   direct:              bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Quests,
   Poll,
   Video,
   Direct,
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
}

#[derive(Clone)]
struct Quest {
   id:        u64,
   name:      String,
   enrolled:  bool,
   completed: bool,
   live:      bool,
   task:      Option<Task>,
   progress:  f64,
}

struct Run {
   generation: u64,
   kind:       Kind,
}

#[derive(Default)]
struct State {
   hook:       Option<Interceptor>,
   quests:     HashMap<u64, Quest>,
   runs:       HashMap<u64, Run>,
   failed_at:  HashMap<u64, u64>,
   toasted:    HashSet<String>,
   generation: u64,
   seed:       u64,
   polling:    bool,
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

fn pick_task(quest: &Value, options: &Options) -> Option<Task> {
   let config = field(quest, &["config", "task_config_v2"])?;
   let tasks = config.get("tasks")?;
   let entries = tasks.entries();
   if text(&config, &["join_operator"]).as_deref() == Some("and") && entries.len() > 1 {
      return None;
   }
   let task = |name: &str| tasks.get(name).map(|task| (name.to_owned(), task));
   let application = |task: &Value| {
      field(task, &["applications"])
         .and_then(|apps| apps.items().first().and_then(|app| id(app, &["id"])))
         .or_else(|| id(quest, &["config", "application", "id"]))
   };
   let build = |kind, (name, task): (String, Value)| {
      Some(Task {
         kind,
         target: task.get("target")?.number()?,
         application: application(&task),
         name,
      })
   };
   if options.videos
      && let Some(video) = task("WATCH_VIDEO").or_else(|| task("WATCH_VIDEO_ON_MOBILE"))
   {
      return build(Kind::Video, video);
   }
   if options.direct {
      let direct = ["PLAY_ON_DESKTOP", "PLAY_ACTIVITY", "PLAY_ON_XBOX", "PLAY_ON_PLAYSTATION"]
         .into_iter()
         .find_map(task)?;
      return build(Kind::Direct, direct);
   }
   None
}

fn read_quest(quest: &Value, options: &Options, at: u64) -> Option<Quest> {
   let quest_id = id(quest, &["id"])?;
   let starts = text(quest, &["config", "starts_at"]).and_then(|t| parse_time(&t));
   let expires = text(quest, &["config", "expires_at"]).and_then(|t| parse_time(&t));
   let live = starts.is_none_or(|starts| starts <= at) && expires.is_none_or(|ends| ends > at);
   let task = pick_task(quest, options);
   let progress = task
      .as_ref()
      .and_then(|task| field(quest, &["user_status", "progress", &task.name, "value"]))
      .and_then(|value| value.number())
      .unwrap_or(0.0);
   Some(Quest {
      id: quest_id,
      name: text(quest, &["config", "messages", "quest_name"]).unwrap_or_else(|| quest_id.to_string()),
      enrolled: text(quest, &["user_status", "enrolled_at"]).is_some(),
      completed: text(quest, &["user_status", "completed_at"]).is_some(),
      live,
      task,
      progress,
   })
}

fn problem(quest: &str, message: &str) {
   let key = format!("{quest}:{message}");
   let fresh = STATE.with_borrow_mut(|state| state.toasted.insert(key));
   if fresh {
      notify("QuestRunner", Some(&format!("{quest}: {message}")), false);
   }
   write(Level::Warn, &format!("{quest}: {message}"));
}

/// Stops runs that no longer apply and starts the ones that do.
fn evaluate(list: &[Value]) {
   let options = Options::load();
   let at = now();
   let quests = list
      .iter()
      .filter_map(|quest| read_quest(quest, &options, at))
      .collect::<Vec<_>>();
   let mut start = Vec::new();
   STATE.with_borrow_mut(|state| {
      state.quests = quests.iter().map(|quest| (quest.id, quest.clone())).collect();
      let mut videos = state.runs.values().filter(|run| run.kind == Kind::Video).count();
      for quest in &quests {
         let wanted = quest.task.as_ref().filter(|_| quest.live && !quest.completed);
         if let Some(run) = state.runs.get(&quest.id) {
            if wanted.is_none_or(|task| task.kind != run.kind) {
               state.runs.remove(&quest.id);
            }
            continue;
         }
         let Some(task) = wanted else { continue };
         if !quest.enrolled
            || at.saturating_sub(state.failed_at.get(&quest.id).copied().unwrap_or(0)) < RETRY_MS
         {
            continue;
         }
         if task.kind == Kind::Video && options.one_video_at_a_time && videos > 0 {
            continue;
         }
         if task.kind == Kind::Video {
            videos += 1;
         }
         state.generation += 1;
         state.runs.insert(quest.id, Run {
            generation: state.generation,
            kind:       task.kind,
         });
         start.push((quest.id, task.kind));
      }
      let known = state.quests.keys().copied().collect::<HashSet<_>>();
      state.runs.retain(|quest, _| known.contains(quest));
   });
   for (quest, kind) in start {
      let hook = match kind {
         Kind::Video => Hook::Video,
         Kind::Direct => Hook::Direct,
      };
      defer(hook.into(), quest);
   }
}

async fn refresh() -> bool {
   match get("/quests/@me".to_owned()).await {
      Ok(response) if response.status == 200 => {
         let quests = Value::parse(&response.body)
            .and_then(|body| body.get("quests"))
            .map(|quests| quests.items())
            .unwrap_or_default();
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
      state.quests.get(&quest).map(|quest| quest.name.clone())
   });
   if completed {
      let name = name.unwrap_or_else(|| quest.to_string());
      toast(&format!("Quest done: {name}"));
   }
   defer(Hook::Poll.into(), 1);
}

enum Report {
   Progress(f64, bool),
   RateLimited,
   Refused(u16),
   Offline,
}

async fn post(path: String, body: String, task: &str) -> Report {
   let response = match send(Write {
      method: WriteMethod::Post,
      path,
      body: Some(body),
   })
   .await
   {
      Ok(response) => response,
      Err(_) => return Report::Offline,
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

fn snapshot(quest: u64) -> Option<(String, Task, f64)> {
   STATE.with_borrow(|state| {
      let quest = state.quests.get(&quest)?;
      Some((quest.name.clone(), quest.task.clone()?, quest.progress))
   })
}

async fn run_video(quest: u64) {
   let Some(generation) = STATE.with_borrow(|state| state.runs.get(&quest).map(|run| run.generation))
   else {
      return;
   };
   let Some((name, task, mut done)) = snapshot(quest) else {
      finish(quest, generation, false);
      return;
   };
   while done < task.target {
      #[expect(clippy::cast_precision_loss, reason = "a few seconds")]
      let step = (jitter(6000, 8000) as f64 / 1000.0).min(task.target - done);
      #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "under 8 s")]
      sleep((step * 1000.0) as u32).await;
      if !current(quest, generation) {
         return;
      }
      done = (done + step).min(task.target);
      let timestamp = if done >= task.target { task.target } else { (done * 1e6).round() / 1e6 };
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
         Report::Progress(..) => {},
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
   let Some(generation) = STATE.with_borrow(|state| state.runs.get(&quest).map(|run| run.generation))
   else {
      return;
   };
   let Some((name, task, _)) = snapshot(quest) else {
      finish(quest, generation, false);
      return;
   };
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
   // Stopping early is the one case a real client reports.
   if beats > 0 {
      let _ = heartbeat(quest, &task, stream, true).await;
   }
}

struct QuestRunner;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write],
   description: "Finishes quests you accept: videos in real time, and play quests by direct heartbeats if you turn that on",
   version: "1.0.0",
   author: "Cindercord",
   warning: "Automating quests is against Discord's rules and can get quest access suspended",
   enabled: false,
)]
impl Plugin for QuestRunner {
   async fn init() -> Result<(), String> {
      let hook = observe(Hook::Quests.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/quests/@me".to_owned(),
            suffix: Some("/@me".to_owned()),
         }),
      });
      STATE.with_borrow_mut(|state| state.hook = Some(hook));
      defer(Hook::Poll.into(), 0);
      Ok(())
   }

   async fn discord_response(_tag: Hook, _request: Request, status: u16, body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      if let Some(quests) = body.json().and_then(|json| json.get("quests")) {
         evaluate(&quests.items());
      }
   }

   async fn setting_changed(_key: OptionsKey, _settings: Options) {
      defer(Hook::Poll.into(), 1);
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Video => run_video(id).await,
         Hook::Direct => run_direct(id).await,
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
         Hook::Quests => {},
      }
   }
}
