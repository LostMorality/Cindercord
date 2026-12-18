// SPDX-License-Identifier: GPL-3.0-or-later
//! Equicord builds: the embedded builder runs in a `QuickJS` runtime of its
//! own, on a thread of its own, never in the plugins' engine.
//!
//! The sources a build checks run there (the builder's dry run), so a module
//! that escapes the builder's sandbox finds only that realm's frozen globals
//! (no `phoenix`, no `fetch`), and whatever it patches, keeps or leaves
//! queued is gone with the runtime. The plugins' engine lock is never held,
//! so a slow build stalls no gateway event.
//!
//! The builder's host has `log`, a GET-only `fetch` (each download on a
//! worker thread, settled back here) and `sleep`. A step that runs longer
//! than [`Limits::step`] (an endless loop in a plugin's top-level code, say)
//! ends the build as [`BuildError::Hang`], and the whole build gets
//! [`Limits::total`].

use std::{
   sync::{
      Arc,
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU8,
         AtomicU64,
         Ordering,
      },
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use rquickjs::{
   CatchResultExt,
   Context,
   Function,
   Persistent,
   Runtime,
};

use crate::js::lockdown::lockdown;

/// The engine's stack limit while the builder runs: sucrase's parser needs
/// more than plugins' 512 KiB on ordinary nested TSX.
pub const STACK_LIMIT: usize = 4 << 20;
/// The native stack of the build thread, with room for [`STACK_LIMIT`] of JS
/// and the Rust frames around it.
pub const THREAD_STACK: usize = 8 << 20;
/// The build runtime's heap.
pub const HEAP_LIMIT: usize = 512 << 20;
/// The largest file a build downloads: the builder's whole-graph limit.
pub const FILE_LIMIT: usize = 2 << 20;

/// How long a build may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
   /// One synchronous step: a settled download and the jobs it queued. Real
   /// steps take well under a second (the slowest whole build of 350 release
   /// plugins took 853 ms on a PC).
   pub step:  Duration,
   /// The whole build, downloads included.
   pub total: Duration,
}

pub const LIMITS: Limits = Limits {
   step:  Duration::from_secs(5),
   total: Duration::from_secs(90),
};

/// Why a build gave no answer.
#[derive(Debug, PartialEq, Eq, flub::Error)]
pub enum BuildError {
   #[error("a build step ran too long and was stopped")]
   Hang,
   #[error("the build ran longer than its limit")]
   Timeout,
   #[error("the build was cancelled")]
   Cancelled,
   #[error("{0}")]
   Internal(String),
}

impl BuildError {
   /// The installer's failure code.
   #[must_use]
   pub const fn code(&self) -> &'static str {
      match self {
         Self::Hang => "hang",
         Self::Timeout => "timeout",
         Self::Cancelled | Self::Internal(_) => "internal",
      }
   }
}

/// A download: the status and text of a GET, or why there is none. Called
/// on worker threads.
pub type Fetcher = Arc<dyn Fn(&str) -> Result<(i32, String), String> + Send + Sync>;

/// The builder's host and the `build(request)` call. Returns the function
/// that settles a pending download or sleep by id.
const HOST: &str = r#"(start, startSleep, log, done, source, request) => {
   "use strict";
   const pending = new Map();
   const say = (level) => (...parts) => log(level, parts.map(String).join(" "));
   const host = Object.freeze({
      log: Object.freeze({ debug: say("debug"), info: say("info"), warn: say("warn"), error: say("error") }),
      fetch: (url) => new Promise((resolve, reject) => {
         pending.set(start(String(url)), { resolve, reject, fetch: true });
      }),
      sleep: (ms) => new Promise((resolve, reject) => {
         pending.set(startSleep(Number(ms) || 0), { resolve, reject, fetch: false });
      }),
   });
   const builder = Function("phoenix", source)(host);
   if (!builder || builder.format !== 1 || typeof builder.build !== "function" || typeof builder.version !== "string") {
      throw new TypeError("the Equicord builder is not format 1 with a version and build");
   }
   const failed = (e) => JSON.stringify({ ok: false, code: "internal", step: "build", detail: String(e && e.message || e) });
   Promise.resolve(builder.build(request)).then((text) => done(String(text)), (e) => done(failed(e)));
   return (id, ok, status, text) => {
      const waiting = pending.get(id);
      if (!waiting) return;
      pending.delete(id);
      if (!ok) waiting.reject(new Error(text));
      else if (!waiting.fetch) waiting.resolve();
      else waiting.resolve({ ok: status >= 200 && status < 300, status, text: () => text });
   };
}"#;

/// What stopped the runtime, as the interrupt handler saw it.
const RUNNING: u8 = 0;
const HUNG: u8 = 1;
const TIMED_OUT: u8 = 2;
const CANCELLED: u8 = 3;

struct Clock {
   origin:  Instant,
   /// When the current step started, in nanoseconds after `origin`.
   step:    AtomicU64,
   stopped: AtomicU8,
}

impl Clock {
   fn now(&self) -> u64 {
      u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
   }

   fn begin_step(&self) {
      self.step.store(self.now(), Ordering::Relaxed);
   }

   fn verdict(&self, limits: Limits, cancel: &AtomicBool) -> u8 {
      if cancel.load(Ordering::Relaxed) {
         CANCELLED
      } else if self.origin.elapsed() > limits.total {
         TIMED_OUT
      } else if Duration::from_nanos(self.now().saturating_sub(self.step.load(Ordering::Relaxed)))
         > limits.step
      {
         HUNG
      } else {
         RUNNING
      }
   }

   fn error(&self) -> Option<BuildError> {
      match self.stopped.load(Ordering::Relaxed) {
         HUNG => Some(BuildError::Hang),
         TIMED_OUT => Some(BuildError::Timeout),
         CANCELLED => Some(BuildError::Cancelled),
         _ => None,
      }
   }
}

/// A settled download or sleep: its id and status and text, or an error.
type Settled = (u64, Result<(i32, String), String>);

/// Builds `request` with `builder` (the embedded builder's source) on a
/// thread of its own, and returns the builder's answer as JSON text.
///
/// Blocks until the build ends; `cancel` stops it at its next step.
pub fn build(
   builder: &'static str,
   request: String,
   fetch: Fetcher,
   limits: Limits,
   cancel: Arc<AtomicBool>,
) -> Result<String, BuildError> {
   std::thread::Builder::new()
      .name("equicord-build".to_owned())
      .stack_size(THREAD_STACK)
      .spawn(move || run(builder, &request, &fetch, limits, &cancel))
      .map_err(|err| BuildError::Internal(format!("no build thread: {err}")))?
      .join()
      .unwrap_or_else(|_| Err(BuildError::Internal("the build thread panicked".to_owned())))
}

#[expect(clippy::too_many_lines, reason = "one runtime's whole life")]
fn run(
   builder: &'static str,
   request: &str,
   fetch: &Fetcher,
   limits: Limits,
   cancel: &Arc<AtomicBool>,
) -> Result<String, BuildError> {
   let internal = |err: rquickjs::Error| BuildError::Internal(err.to_string());
   let runtime = Runtime::new().map_err(internal)?;
   runtime.set_max_stack_size(STACK_LIMIT);
   runtime.set_memory_limit(HEAP_LIMIT);
   let clock = Arc::new(Clock {
      origin:  Instant::now(),
      step:    AtomicU64::new(0),
      stopped: AtomicU8::new(RUNNING),
   });
   let (watched, stop) = (Arc::clone(&clock), Arc::clone(cancel));
   runtime.set_interrupt_handler(Some(Box::new(move || {
      let verdict = watched.verdict(limits, &stop);
      if verdict == RUNNING {
         return false;
      }
      watched.stopped.store(verdict, Ordering::Relaxed);
      true
   })));
   let context = Context::full(&runtime).map_err(internal)?;

   let (sender, settled) = mpsc::channel::<Settled>();
   let ready = Arc::new(Mutex::new(Vec::<u64>::new()));
   let next = Arc::new(AtomicU64::new(1));
   let answer = Arc::new(Mutex::new(None::<String>));

   clock.begin_step();
   let settle = context.with(|ctx| -> Result<Persistent<Function<'static>>, BuildError> {
      let start = || -> rquickjs::Result<Function<'_>> {
         lockdown(&ctx, Vec::new())?;
         let (ids, tx, fetch) = (Arc::clone(&next), sender.clone(), Arc::clone(fetch));
         let start = Function::new(ctx.clone(), move |url: String| {
            let id = ids.fetch_add(1, Ordering::Relaxed);
            let (worker, fetch) = (tx.clone(), Arc::clone(&fetch));
            let spawned = std::thread::Builder::new()
               .name("equicord-fetch".to_owned())
               .spawn(move || {
                  let _ = worker.send((id, fetch(&url)));
               });
            if let Err(err) = spawned {
               let _ = tx.send((id, Err(format!("no download thread: {err}"))));
            }
            id
         })?;
         let (ids, tx, ready) = (Arc::clone(&next), sender.clone(), Arc::clone(&ready));
         let start_sleep = Function::new(ctx.clone(), move |ms: f64| {
            let id = ids.fetch_add(1, Ordering::Relaxed);
            if ms.is_finite() && ms >= 1.0 {
               let tx = tx.clone();
               // Clamped: the builder only sleeps to end a turn.
               let wait = Duration::from_secs_f64(ms.min(1000.0) / 1000.0);
               let spawned = std::thread::Builder::new()
                  .name("equicord-sleep".to_owned())
                  .spawn(move || {
                     std::thread::sleep(wait);
                     let _ = tx.send((id, Ok((0, String::new()))));
                  });
               if spawned.is_ok() {
                  return id;
               }
            }
            ready.lock().unwrap_or_else(PoisonError::into_inner).push(id);
            id
         })?;
         let log = Function::new(ctx.clone(), |level: String, message: String| {
            match level.as_str() {
               "error" => log::error!("[equicord] {message}"),
               "warn" => log::warn!("[equicord] {message}"),
               "info" => log::info!("[equicord] {message}"),
               _ => log::debug!("[equicord] {message}"),
            }
         })?;
         let sink = Arc::clone(&answer);
         let done = Function::new(ctx.clone(), move |text: String| {
            *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
         })?;
         ctx.eval::<Function<'_>, _>(HOST)?
            .call((start, start_sleep, log, done, builder, request))
      };
      let settle = start().catch(&ctx).map_err(|err| {
         clock
            .error()
            .unwrap_or_else(|| BuildError::Internal(format!("the builder did not start: {err}")))
      })?;
      Ok(Persistent::save(&ctx, settle))
   })?;

   let drain = || -> Result<(), BuildError> {
      context.with(|ctx| {
         loop {
            match ctx.drain_jobs() {
               Ok(()) => return Ok(()),
               Err(err) => {
                  if let Some(stopped) = clock.error() {
                     return Err(stopped);
                  }
                  log::warn!("[equicord] a build job threw: {}", thrown(&ctx, &err));
               },
            }
         }
      })
   };
   let deliver = |id: u64, result: Result<(i32, String), String>| -> Result<(), BuildError> {
      clock.begin_step();
      context.with(|ctx| {
         let call = || -> rquickjs::Result<()> {
            let settle = settle.clone().restore(&ctx)?;
            match result {
               Ok((status, text)) => settle.call((id, true, status, text)),
               Err(error) => settle.call((id, false, 0, error)),
            }
         };
         call().catch(&ctx).map_err(|err| {
            clock
               .error()
               .unwrap_or_else(|| BuildError::Internal(format!("settling a download: {err}")))
         })
      })?;
      drain()
   };

   let outcome = (|| -> Result<String, BuildError> {
      drain()?;
      loop {
         let done = answer.lock().unwrap_or_else(PoisonError::into_inner).take();
         if let Some(text) = done {
            return Ok(text);
         }
         match clock.verdict(
            Limits {
               step:  Duration::MAX,
               ..limits
            },
            cancel,
         ) {
            CANCELLED => return Err(BuildError::Cancelled),
            TIMED_OUT => return Err(BuildError::Timeout),
            _ => {},
         }
         let due = std::mem::take(&mut *ready.lock().unwrap_or_else(PoisonError::into_inner));
         if !due.is_empty() {
            for id in due {
               deliver(id, Ok((0, String::new())))?;
            }
            continue;
         }
         match settled.recv_timeout(Duration::from_millis(50)) {
            Ok((id, result)) => deliver(id, result)?,
            Err(mpsc::RecvTimeoutError::Timeout) => {},
            Err(mpsc::RecvTimeoutError::Disconnected) => {
               return Err(BuildError::Internal("the build's downloads stopped".to_owned()));
            },
         }
      }
   })();
   // The saved function goes before its runtime.
   drop(settle);
   drop(context);
   outcome
}

/// The fetcher a desktop build uses: GETs through the platform's HTTP stack,
/// each file capped at [`FILE_LIMIT`].
#[must_use]
pub fn platform_fetcher() -> Fetcher {
   Arc::new(|url: &str| {
      let response = crate::fetch::send(&crate::fetch::Request {
         url:              url.to_owned(),
         method:           "GET".to_owned(),
         headers:          Vec::new(),
         body:             None,
         follow_redirects: true,
      })
      .map_err(|err| err.to_string())?;
      if response.body.len() > FILE_LIMIT {
         return Err(format!("{url}: larger than {FILE_LIMIT} bytes"));
      }
      let text = String::from_utf8(response.body).map_err(|_| format!("{url}: not UTF-8 text"))?;
      Ok((response.status, text))
   })
}


/// What a failed promise job threw, as text.
pub(super) fn thrown(ctx: &rquickjs::Ctx<'_>, err: &rquickjs::JobError) -> String {
   err.into_value(ctx)
      .ok()
      .and_then(|value| value.get::<rquickjs::convert::Coerced<String>>().ok())
      .map_or_else(|| err.to_string(), |text| text.0)
}

#[cfg(test)]
mod tests {
   use super::*;

   const BUILDER: &str = include_str!("../../assets/equicord/builder.js");

   const PLUGIN: &str = r#"import definePlugin from "@utils/types";
import { ApplicationCommandInputType } from "@api/Commands";

export default definePlugin({
    name: "Shouter",
    description: "makes text loud",
    authors: [],
    commands: [{ name: "shout", description: "shout", inputType: ApplicationCommandInputType.BUILT_IN, execute: () => ({ content: "HI" }) }],
    onBeforeMessageSend(_c, msg) { msg.content = msg.content.toUpperCase(); },
});
"#;

   const SAYER: &str = r#"import definePlugin from "@utils/types";

function greet(text) { const msg = { tts: false, content: text }; return msg; }

export default definePlugin({
    name: "Sayer",
    description: "says things",
    authors: [],
    commands: [
        { name: "hello", description: "hello", execute: () => "hello everyone" },
        { name: "greet", description: "greet", execute: greet },
    ],
});
"#;

   const ENDLESS: &str =r#"import definePlugin from "@utils/types";
while (true) {}
export default definePlugin({ name: "Endless", description: "never ends", authors: [] });
"#;

   fn local(dir: &'static str, source: &'static str) -> (String, Fetcher) {
      let path = format!("{dir}/index.ts");
      let files = path.clone();
      let fetch: Fetcher = Arc::new(move |url: &str| {
         match url.strip_prefix("https://local/t/") {
            Some(asked) if asked == path => Ok((200, source.to_owned())),
            _ => Ok((404, String::new())),
         }
      });
      (files, fetch)
   }

   fn request(dir: &str, name: &str, files: &str) -> String {
      crate::equicord::list::request_from(
         &crate::equicord::list::plugin_name(dir),
         dir,
         name,
         "test",
         &[],
         "t",
         files,
         "https://local/",
         &crate::equicord::list::LIMITS,
      )
   }

   #[test]
   fn a_plugin_builds_with_a_desktop_header() {
      let (files, fetch) = local("src/userplugins/shouter", PLUGIN);
      let text = build(
         BUILDER,
         request("src/userplugins/shouter", "Shouter", &files),
         fetch,
         LIMITS,
         Arc::new(AtomicBool::new(false)),
      )
      .expect("the build answers");
      let result = crate::equicord::list::BuildResult::parse(&text).expect("a result");
      assert!(result.ok, "{text}");
      assert!(result.default_off, "a send hook starts off");
      assert!(result.permissions.iter().any(|permission| permission == "messages"));
      let header = crate::Header::from(result.source.as_str());
      assert!(header.platform.supported());
      assert!(header.default_off);
      assert_eq!(header.name.as_deref(), Some("Shouter"));
      let installed = crate::equicord::installed(&header).expect("an Equicord build");
      assert_eq!(installed.file_path, "src/userplugins/shouter");
      assert_eq!(installed.tag, "t");
   }

   #[test]
   fn a_command_reply_of_any_shape_starts_off() {
      let (files, fetch) = local("src/userplugins/sayer", SAYER);
      let text = build(
         BUILDER,
         request("src/userplugins/sayer", "Sayer", &files),
         fetch,
         LIMITS,
         Arc::new(AtomicBool::new(false)),
      )
      .expect("the build answers");
      let result = crate::equicord::list::BuildResult::parse(&text).expect("a result");
      assert!(result.ok, "{text}");
      assert!(result.default_off, "a command reply posts as the user");
   }

   #[test]
   fn a_missing_plugin_answers_not_in_release() {
      let (_, fetch) = local("src/userplugins/shouter", PLUGIN);
      let text = build(
         BUILDER,
         request("src/userplugins/gone", "Gone", ""),
         fetch,
         LIMITS,
         Arc::new(AtomicBool::new(false)),
      )
      .expect("the build answers");
      let result = crate::equicord::list::BuildResult::parse(&text).expect("a result");
      assert!(!result.ok);
      assert_eq!(result.code, "not-in-release");
   }

   #[test]
   fn an_endless_plugin_is_stopped() {
      let (files, fetch) = local("src/userplugins/endless", ENDLESS);
      let started = Instant::now();
      let result = build(
         BUILDER,
         request("src/userplugins/endless", "Endless", &files),
         fetch,
         Limits {
            step:  Duration::from_secs(2),
            total: Duration::from_secs(60),
         },
         Arc::new(AtomicBool::new(false)),
      );
      assert_eq!(result, Err(BuildError::Hang));
      assert!(started.elapsed() < Duration::from_secs(30));
   }

   #[test]
   fn a_cancelled_build_stops() {
      let (files, fetch) = local("src/userplugins/shouter", PLUGIN);
      let result = build(
         BUILDER,
         request("src/userplugins/shouter", "Shouter", &files),
         fetch,
         LIMITS,
         Arc::new(AtomicBool::new(true)),
      );
      assert_eq!(result, Err(BuildError::Cancelled));
      assert_eq!(BuildError::Cancelled.code(), "internal");
      assert_eq!(BuildError::Hang.code(), "hang");
   }
}
