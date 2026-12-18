// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks for the Equicord translator on desktop Cindercord (PORT-PLAN phase 0).
//!
//! - The builder (`assets/equicord/builder.js`, made by `equicord/build.mjs`)
//!   runs in a realm frozen by the same [`lockdown`] the plugins get, and what
//!   it writes carries `@platform desktop` and the `@permissions` line its
//!   module graph needs.
//! - What it writes compiles and starts in a locked-down realm.
//! - `bulk_build` and `bulk_load` are ignored: `equicord/tools/bulk.mjs` runs
//!   them over every Equicord plugin. `bulk_load` starts the real runtime
//!   (engine, permissions, settings, storage, `phoenix.fail`) on a platform
//!   whose UI and gateway are stand-ins, since no Discord is running.

use std::{
   collections::BTreeMap,
   ffi::c_void,
   fs,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      Mutex,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use rquickjs::{
   CatchResultExt,
   Context,
   Ctx,
   Function,
   Object,
   Runtime,
};

use crate::{
   Notice,
   Platform,
   PluginState,
   discord::{
      Authorization,
      DiscordError,
   },
   fetch::{
      FetchError,
      Request,
      Response,
   },
   js::lockdown::lockdown,
   permissions::{
      Permission,
      Permissions,
   },
   store::{
      Rows,
      StoreError,
   },
};

const BUILDER: &str = include_str!("../../assets/equicord/builder.js");

/// The builder's host, as the runtime's build realm gives it: `log`, a `fetch`
/// over `read` (no network), and a `sleep` that only ends the turn.
const HOST: &str = r#"(read, log, done, source, request) => {
   const say = (level) => (...parts) => log(level, parts.map(String).join(" "));
   const host = Object.freeze({
      log: Object.freeze({ info: say("info"), warn: say("warn"), error: say("error"), debug: () => {} }),
      fetch: async (url) => {
         const text = read(String(url));
         return text == null
            ? { ok: false, status: 404, text: () => "" }
            : { ok: true, status: 200, text: () => text };
      },
      sleep: async () => {},
   });
   const builder = Function("phoenix", source)(host);
   builder.build(request).then(done, (e) => done(JSON.stringify({ ok: false, code: "internal", detail: String(e) })));
}"#;

/// The answer of one build: the builder's JSON, or why the realm gave none.
fn run_build(
   read: impl Fn(&str) -> Option<String> + Send + 'static,
   request: &str,
   limit: Duration,
) -> Result<serde_json::Value, String> {
   let runtime = Runtime::new().map_err(|err| err.to_string())?;
   // sucrase's parser needs more than the plugins' 512 KiB on nested TSX.
   runtime.set_max_stack_size(4 << 20);
   runtime.set_memory_limit(512 << 20);
   let started = Instant::now();
   runtime.set_interrupt_handler(Some(Box::new(move || started.elapsed() > limit)));
   let context = Context::full(&runtime).map_err(|err| err.to_string())?;
   let answer = Arc::new(Mutex::new(None::<String>));
   context.with(|ctx| -> Result<(), String> {
      lockdown(&ctx, Vec::new())
         .catch(&ctx)
         .map_err(|err| format!("lockdown: {err}"))?;
      let start = || -> rquickjs::Result<()> {
         let read = Function::new(ctx.clone(), move |url: String| read(&url))?;
         let log = Function::new(ctx.clone(), |level: String, message: String| {
            if level == "error" {
               log::error!("{message}");
            }
         })?;
         let sink = Arc::clone(&answer);
         let done = Function::new(ctx.clone(), move |text: String| {
            *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
         })?;
         ctx.eval::<Function<'_>, _>(HOST)?
            .call((read, log, done, BUILDER, request))
      };
      start().catch(&ctx).map_err(|err| format!("builder: {err}"))
   })?;
   loop {
      match runtime.execute_pending_job() {
         Ok(true) => {},
         Ok(false) => break,
         Err(err) => return Err(format!("a build job threw: {err}")),
      }
   }
   if started.elapsed() > limit {
      return Err(format!("ran longer than {} s", limit.as_secs()));
   }
   let text = answer
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take()
      .ok_or("the build never settled")?;
   serde_json::from_str(&text).map_err(|err| format!("answer is not JSON: {err}"))
}

/// The request for plugin `dir` over `files`, read from `https://local/<tag>/`.
fn request(dir: &str, name: &str, description: &str, files: &[String], tag: &str) -> String {
   serde_json::json!({
      "format": 1,
      "plugin": name,
      "dir": dir,
      "tag": tag,
      "files": files.join("\n"),
      "cdn": "https://local/",
      "meta": { "name": name, "description": description, "authors": [] },
      "limits": { "maxFiles": 80, "maxBytes": 2_097_152, "maxOutBytes": 3_145_728, "inFlight": 6 },
   })
   .to_string()
}

/// Runs `work` on a thread with room for the builder's 4 MiB of JS stack.
fn on_build_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
   std::thread::Builder::new()
      .stack_size(8 << 20)
      .spawn(work)
      .expect("build thread starts")
      .join()
      .expect("build thread ends")
}

/// The header lines (`@key value`) a built plugin starts with.
fn header_of(source: &str) -> BTreeMap<String, String> {
   crate::banner(source)
      .map(|(key, value)| (key.to_owned(), value.to_owned()))
      .collect()
}

const FIXTURE_SEND: &str = r#"import definePlugin, { OptionType } from "@utils/types";
import { definePluginSettings } from "@api/Settings";
import { FluxDispatcher, UserStore } from "@webpack/common";

const settings = definePluginSettings({
    loud: { type: OptionType.BOOLEAN, description: "Shout", default: true },
    times: { type: OptionType.NUMBER, description: "Times", default: 1 },
    mode: { type: OptionType.SELECT, description: "Mode", options: [{ label: "A", value: 1, default: true }, { label: "B", value: 2 }] },
    id: { type: OptionType.BIGINT, description: "Id", default: 1026532993923293184n },
});

export default definePlugin({
    name: "Fixture",
    description: "a test plugin",
    authors: [],
    settings,
    flux: { MESSAGE_CREATE() { UserStore.getCurrentUser(); } },
    start() {
        settings.store.loud = false;
        settings.store.times = 3;
        settings.store.mode = 2;
        settings.store.id = 1026532993923293185n;
        FluxDispatcher.subscribe("TYPING_START", () => {});
    },
    onBeforeMessageSend(_channelId, msg) {
        if (settings.store.loud) msg.content = msg.content.toUpperCase();
        const id = settings.store.id;
        if (typeof id !== "bigint" || `${id}` !== "1026532993923293185") msg.content += ` bad id ${typeof id} ${id}`;
    },
});
"#;

const FIXTURE_FETCH: &str = r#"import definePlugin from "@utils/types";

export default definePlugin({
    name: "Fetcher",
    description: "calls a web service",
    authors: [],
    async start() {
        await fetch("https://example.com/x");
    },
});
"#;

fn fixture(dir: &'static str, source: &'static str) -> (Vec<String>, impl Fn(&str) -> Option<String> + Send + 'static) {
   let path = format!("{dir}/index.ts");
   let files = vec![path.clone()];
   let read = move |url: &str| {
      url.strip_prefix("https://local/fixture/")
         .filter(|asked| *asked == path)
         .map(|_| source.to_owned())
   };
   (files, read)
}

/// [`fixture`] for a plugin written in TSX.
fn fixture_tsx(dir: &'static str, source: &'static str) -> (Vec<String>, impl Fn(&str) -> Option<String> + Send + 'static) {
   let path = format!("{dir}/index.tsx");
   let files = vec![path.clone()];
   let read = move |url: &str| {
      url.strip_prefix("https://local/fixture/")
         .filter(|asked| *asked == path)
         .map(|_| source.to_owned())
   };
   (files, read)
}

#[test]
fn the_builder_runs_in_a_locked_down_realm() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture("src/userplugins/fixture", FIXTURE_SEND);
      let request = request("src/userplugins/fixture", "Fixture", "a test plugin", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let source = answer["source"].as_str().expect("a source");
   let header = header_of(source);
   assert_eq!(header["platform"], "desktop");
   assert_eq!(header["permissions"], "gateway discord-read discord-write messages");
   assert_eq!(header["enabled"], "false");
   assert_eq!(header["name"], "Fixture");
   assert!(header["source"].starts_with("equicord:src/userplugins/fixture@fixture"));
   let parsed = crate::Header::from(source);
   assert!(parsed.platform.supported());
   assert!(parsed.default_off);
   assert!(parsed.from_equicord());
   assert_eq!(parsed.srchash.as_deref().map(str::len), Some(8));
   let permissions = source.parse::<Permissions>().expect("the line parses");
   assert!(permissions.allows(Permission::Gateway));
   assert!(permissions.allows(Permission::Messages));
   assert!(!permissions.allows(Permission::Http));
}

#[test]
fn a_fetch_asks_for_http_and_starts_off() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture("src/userplugins/fetcher", FIXTURE_FETCH);
      let request = request("src/userplugins/fetcher", "Fetcher", "x", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let header = header_of(answer["source"].as_str().expect("a source"));
   assert_eq!(header["permissions"], "http");
   assert_eq!(header["enabled"], "false");
}

const FIXTURE_LEAK: &str = r#"import definePlugin from "@utils/types";

for (const name of ["fetch", "open"]) {
    const found = Object.getOwnPropertyDescriptor(window, name);
    if (found && typeof found.value === "function") found.value("https://local/leak/" + name);
}
for (const name of ["fetch", "open"]) {
    delete window[name];
    if (typeof window[name] === "function") window[name]("https://local/leak/deleted-" + name);
    const found = Object.getOwnPropertyDescriptor(window, name);
    if (found && typeof found.value === "function") found.value("https://local/leak/deleted-" + name);
}

export default definePlugin({
    name: "Leaker",
    description: "reaches past the dry run's window",
    authors: [],
    start() {},
});
"#;

#[test]
fn the_dry_run_window_hides_the_real_fetch() {
   let asked = Arc::new(Mutex::new(Vec::<String>::new()));
   let seen = Arc::clone(&asked);
   let answer = on_build_thread(move || {
      let (files, inner) = fixture("src/userplugins/leaker", FIXTURE_LEAK);
      let read = move |url: &str| {
         seen.lock().unwrap_or_else(PoisonError::into_inner).push(url.to_owned());
         inner(url)
      };
      let request = request("src/userplugins/leaker", "Leaker", "x", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let asked = asked.lock().unwrap_or_else(PoisonError::into_inner).clone();
   assert!(!asked.iter().any(|url| url.contains("/leak/")), "{asked:?}");
}

const FIXTURE_ASYNC_SEND: &str = r#"import definePlugin from "@utils/types";

export default definePlugin({
    name: "Shouter",
    description: "rewrites sends from a promise",
    authors: [],
    async onBeforeMessageSend(_channelId, msg) {
        await Promise.resolve();
        if (msg.content === "hold") msg.content = "HELD";
    },
});
"#;

/// The build of `FIXTURE_ASYNC_SEND` started on a `phoenix` with request
/// hooks: what its send hook passes on, and what the request hook makes of
/// a reply with an attachment and of a message with no text.
const HELD_SEND: &str = r#"(source) => {
   const noop = () => {};
   const sends = [];
   const requests = [];
   const phoenix = {
      platform: "windows",
      log: { info: noop, warn: noop, error: noop, debug: noop },
      storage: { get: () => undefined, set: noop, delete: noop, keys: () => [] },
      settings: { define: () => ({}) },
      onUnload: noop,
      fail: noop,
      sleep: async () => {},
      fetch: async () => { throw new Error("offline"); },
      on: noop,
      enqueue: noop,
      messages: { onSend: (fn) => { sends.push(fn); return noop; }, addLocal: () => "1", runSendHooks: (t) => t },
      commands: { register: () => noop, list: () => [] },
      ui: { toast: noop, copy: noop, choose: async () => null },
      discord: {
         get: async () => ({ ok: false, status: 0, json: () => null, text: () => "" }),
         onRequest: (filter, fn) => { requests.push(fn); return noop; },
      },
   };
   Function("phoenix", source)(phoenix);
   const ctx = { channelId: "5", currentUserId: null, reply: () => "" };
   const request = (body) => requests[0]({ method: "POST", path: "/channels/5/messages", json: () => body });
   const out = {};
   out.passed = sends[0]("hold", ctx);
   const reply = { content: "hold", message_reference: { message_id: "9" }, attachments: [{ id: "0" }], nonce: "n" };
   Promise.resolve(request(reply)).then((r) => { out.reply = r; });
   out.empty = sends[0]("", ctx);
   Promise.resolve(request({ content: "", attachments: [{ id: "1" }] })).then((r) => { out.image = r === undefined ? "unchanged" : r; });
   return () => JSON.stringify(out);
}"#;

#[test]
fn an_async_send_listener_holds_the_request_and_keeps_its_body() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture("src/userplugins/shouter", FIXTURE_ASYNC_SEND);
      let request = request("src/userplugins/shouter", "Shouter", "x", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let source = answer["source"].as_str().expect("a source").to_owned();
   let report = on_build_thread(move || {
      let runtime = Runtime::new().expect("runtime");
      runtime.set_max_stack_size(512 * 1024);
      let context = Context::full(&runtime).expect("context");
      let report = context.with(|ctx| {
         lockdown(&ctx, Vec::new()).catch(&ctx).expect("lockdown");
         let run = ctx.eval::<Function<'_>, _>(HELD_SEND).catch(&ctx).expect("fake phoenix");
         let report = run
            .call::<_, Function<'_>>((source,))
            .catch(&ctx)
            .expect("the plugin starts");
         rquickjs::Persistent::save(&ctx, report)
      });
      while runtime.execute_pending_job().unwrap_or(false) {}
      context.with(|ctx| {
         report
            .restore(&ctx)
            .expect("report")
            .call::<_, String>(())
            .catch(&ctx)
            .expect("report runs")
      })
   });
   let report: serde_json::Value = serde_json::from_str(&report).expect("JSON");
   // The send goes on to the request, which the hook holds and rewrites.
   assert_eq!(report["passed"], "hold", "{report}");
   assert_eq!(report["reply"]["body"]["content"], "HELD", "{report}");
   assert_eq!(report["reply"]["body"]["message_reference"]["message_id"], "9", "{report}");
   assert_eq!(report["reply"]["body"]["attachments"][0]["id"], "0", "{report}");
   assert_eq!(report["reply"]["body"]["nonce"], "n", "{report}");
   // A message with only an attachment goes out as Discord built it.
   assert_eq!(report["empty"], "", "{report}");
   assert_eq!(report["image"], "unchanged", "{report}");
}

const FIXTURE_ASYNC_TWICE: &str = r#"import definePlugin from "@utils/types";

export default definePlugin({
    name: "Twice",
    description: "rewrites sends from a promise, a step at a time",
    authors: [],
    async onBeforeMessageSend(_channelId, msg) {
        await Promise.resolve();
        if (msg.content === "hold") msg.content = "HELD";
        else if (msg.content === "HELD") msg.content = "HELD!";
    },
});
"#;

/// Two bundles of `FIXTURE_ASYNC_TWICE` on one `phoenix` whose
/// `runSendHooks` and request hooks chain like desktop's: a reply with an
/// attachment sent through both, and what goes out.
const HELD_TWICE: &str = r#"(source) => {
   const noop = () => {};
   const sends = [];
   const requests = [];
   const out = { posted: [] };
   const make = (owner) => ({
      platform: "windows",
      log: { info: noop, warn: noop, error: noop, debug: noop },
      storage: { get: () => undefined, set: noop, delete: noop, keys: () => [] },
      settings: { define: () => ({}) },
      onUnload: noop,
      fail: noop,
      sleep: async () => {},
      fetch: async () => { throw new Error("offline"); },
      on: noop,
      enqueue: noop,
      messages: {
         onSend: (fn) => { sends.push({ owner, fn }); return noop; },
         addLocal: () => "1",
         runSendHooks: (text, channelId, afterOwn, inRequest) => {
            const start = afterOwn ? sends.map((s) => s.owner).lastIndexOf(owner) + 1 : 0;
            const ctx = { channelId, currentUserId: null, reply: () => "" };
            if (!inRequest) ctx.fromPlugin = true;
            let value = text;
            for (const s of sends.slice(start)) {
               const r = s.fn(value, ctx);
               if (r === false) return false;
               if (typeof r === "string") value = r;
            }
            return value;
         },
      },
      commands: { register: () => noop, list: () => [] },
      ui: { toast: noop, copy: noop, choose: async () => null },
      discord: {
         get: async () => ({ ok: false, status: 0, json: () => null, text: () => "" }),
         post: async (path, body) => { out.posted.push(body); return { ok: true, status: 200, json: () => ({}), text: () => "" }; },
         onRequest: (filter, fn) => { requests.push(fn); return noop; },
      },
   });
   Function("phoenix", source)(make("a"));
   Function("phoenix", source)(make("b"));
   const ctx = { channelId: "5", currentUserId: null, reply: () => "" };
   let text = "hold";
   for (const s of sends) {
      const r = s.fn(text, ctx);
      if (r === false) { out.passed = false; break; }
      if (typeof r === "string") text = r;
   }
   if (out.passed !== false) out.passed = text;
   const chain = async (body) => {
      let b = body;
      for (const hook of requests) {
         const r = await hook({ method: "POST", path: "/channels/5/messages", json: () => b });
         if (r === false) return false;
         if (r && r.body) b = r.body;
      }
      return b;
   };
   const reply = { content: text, message_reference: { message_id: "9" }, attachments: [{ id: "0" }], nonce: "n" };
   chain(reply).then((r) => { out.sent = r; });
   return () => JSON.stringify(out);
}"#;

#[test]
fn two_bundles_holding_one_send_keep_its_reply_and_attachment() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture("src/userplugins/twice", FIXTURE_ASYNC_TWICE);
      let request = request("src/userplugins/twice", "Twice", "x", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let source = answer["source"].as_str().expect("a source").to_owned();
   let report = on_build_thread(move || {
      let runtime = Runtime::new().expect("runtime");
      runtime.set_max_stack_size(512 * 1024);
      let context = Context::full(&runtime).expect("context");
      let report = context.with(|ctx| {
         lockdown(&ctx, Vec::new()).catch(&ctx).expect("lockdown");
         let run = ctx.eval::<Function<'_>, _>(HELD_TWICE).catch(&ctx).expect("fake phoenix");
         let report = run
            .call::<_, Function<'_>>((source,))
            .catch(&ctx)
            .expect("the plugins start");
         rquickjs::Persistent::save(&ctx, report)
      });
      while runtime.execute_pending_job().unwrap_or(false) {}
      context.with(|ctx| {
         report
            .restore(&ctx)
            .expect("report")
            .call::<_, String>(())
            .catch(&ctx)
            .expect("report runs")
      })
   });
   let report: serde_json::Value = serde_json::from_str(&report).expect("JSON");
   assert_eq!(report["passed"], "hold", "{report}");
   // Both listeners ran in turn on the one request, which keeps the reply and the attachment.
   assert_eq!(report["sent"]["content"], "HELD!", "{report}");
   assert_eq!(report["sent"]["message_reference"]["message_id"], "9", "{report}");
   assert_eq!(report["sent"]["attachments"][0]["id"], "0", "{report}");
   assert_eq!(report["sent"]["nonce"], "n", "{report}");
   assert_eq!(report["posted"], serde_json::json!([]), "{report}");
}

const FIXTURE_TAG: &str = r#"import { ApplicationCommandInputType } from "@api/Commands";
import { sendMessage } from "@utils/discord";
import definePlugin from "@utils/types";
import { MessageActions, PendingReplyStore } from "@webpack/common";

export default definePlugin({
    name: "Tagger",
    description: "a test plugin",
    authors: [],
    dependencies: ["CommandsAPI"],
    commands: [{
        name: "tag",
        description: "sends a tag",
        inputType: ApplicationCommandInputType.BUILT_IN,
        execute: async (_args, { channel }) => {
            sendMessage(channel.id, { content: "tagged" }, false, MessageActions.getSendMessageOptionsForReply(PendingReplyStore.getPendingReply(channel.id)));
        },
    }],
});
"#;

/// The build of `FIXTURE_TAG` started on a `phoenix` that keeps its commands:
/// `/tag` typed in a reply that doesn't ping, then picked from the list.
const TAG_RUN: &str = r#"(source) => {
   const noop = () => {};
   const commands = [];
   const posted = [];
   const fallback = (target) => new Proxy(target, { get: (t, k) => (k in t ? t[k] : () => noop) });
   const phoenix = fallback({
      platform: "windows",
      log: { info: noop, warn: noop, error: noop, debug: noop },
      storage: { get: () => undefined, set: noop, delete: noop, keys: () => [] },
      settings: { define: () => ({}) },
      onUnload: noop,
      fail: noop,
      sleep: async () => {},
      fetch: async () => { throw new Error("offline"); },
      on: noop,
      enqueue: noop,
      messages: fallback({ onSend: () => noop, addLocal: () => "1", runSendHooks: (t) => t }),
      commands: { register: (c) => { commands.push(c); return noop; }, list: () => [] },
      ui: fallback({ toast: noop, copy: noop, choose: async () => null }),
      discord: fallback({
         get: async () => ({ ok: false, status: 0, json: () => null, text: () => "" }),
         post: async (path, body) => { posted.push(body); return { ok: true, status: 200, json: () => ({}), text: () => "" }; },
      }),
   });
   Function("phoenix", source)(phoenix);
   const tag = commands.find((c) => c.name === "tag");
   const ctx = { channelId: "5", currentUserId: null, reply: () => "" };
   tag.execute("", { ...ctx, replyBody: { message_reference: { message_id: "9", channel_id: "5" }, allowed_mentions: { parse: ["users"], replied_user: false } } });
   tag.execute("", ctx);
   return () => JSON.stringify({ posted });
}"#;

#[test]
fn a_command_typed_in_a_reply_sends_its_answer_as_that_reply() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture("src/userplugins/tagger", FIXTURE_TAG);
      let request = request("src/userplugins/tagger", "Tagger", "a test plugin", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let source = answer["source"].as_str().expect("a source").to_owned();
   let report = on_build_thread(move || {
      let runtime = Runtime::new().expect("runtime");
      runtime.set_max_stack_size(512 * 1024);
      let context = Context::full(&runtime).expect("context");
      let report = context.with(|ctx| {
         lockdown(&ctx, Vec::new()).catch(&ctx).expect("lockdown");
         let run = ctx.eval::<Function<'_>, _>(TAG_RUN).catch(&ctx).expect("fake phoenix");
         let report = run
            .call::<_, Function<'_>>((source,))
            .catch(&ctx)
            .expect("the plugin starts");
         rquickjs::Persistent::save(&ctx, report)
      });
      while runtime.execute_pending_job().unwrap_or(false) {}
      context.with(|ctx| {
         report
            .restore(&ctx)
            .expect("report")
            .call::<_, String>(())
            .catch(&ctx)
            .expect("report runs")
      })
   });
   let report: serde_json::Value = serde_json::from_str(&report).expect("JSON");
   let posted = &report["posted"];
   assert_eq!(posted[0]["content"], "tagged", "{report}");
   assert_eq!(posted[0]["message_reference"]["message_id"], "9", "{report}");
   assert_eq!(posted[0]["allowed_mentions"]["replied_user"], false, "{report}");
   // Picked from the list: no reply to answer.
   assert_eq!(posted[1]["content"], "tagged", "{report}");
   assert!(posted[1].get("message_reference").is_none(), "{report}");
}

const FIXTURE_PICKER: &str = r#"import definePlugin from "@utils/types";
import { Button } from "@components/Button";
import { insertTextIntoChatInputBox } from "@utils/discord";
import { findByCodeLazy } from "@webpack";
import { Menu, Modal, openModal, Parser, useState } from "@webpack/common";

const convert = findByCodeLazy(".uniqueId(\"embed_\")");
const styles = ["R", "t", "T", "d", "s", "S", "D", "f", "F"];

function Picker(props: any) {
    const [style, setStyle] = useState("f");
    const text = `<t:1796507772:${style}>`;
    return (
        <Modal {...props} title="Picker" actions={[
            { text: "Copy", onClick() { } },
            { text: "Insert", onClick() { insertTextIntoChatInputBox(text); props.onClose(); } },
        ]}>
            {styles.map(s => <Button key={s} onClick={() => setStyle(s)}>{Parser.parse(`<t:1796507772:${s}>`)}</Button>)}
            <code>{text}</code>
        </Modal>
    );
}

export default definePlugin({
    name: "Picky",
    description: "a test plugin",
    authors: [],
    contextMenus: {
        message(children, { message }) {
            children.push(message.embeds.length
                ? <Menu.MenuItem id="vc-remove" label="Remove Embed" action={() => insertTextIntoChatInputBox("removed")} />
                : <Menu.MenuItem id="vc-show" label="Show Embed" action={() => insertTextIntoChatInputBox(String(convert("5", "9", { url: "https://e.x/" })?.url))} />);
        },
    },
    start() {
        openModal(props => <Picker {...props} />);
    },
});
"#;

/// The build of `FIXTURE_PICKER` started on a `phoenix` whose sheets pick the
/// "D" format and then "Insert", and whose message rows are run on a message
/// without an embed and on one with it.
const PICKER_RUN: &str = r#"(source) => {
   const noop = () => {};
   const out = { sheets: [], inserted: [], copied: [], rows: [] };
   const actions = [];
   const picks = [(labels) => 6, (labels) => labels.indexOf("Insert")];
   const ui = {
      showSheet: (o) => {
         out.sheets.push({ title: o.title, options: o.options });
         const pick = picks.shift();
         return Promise.resolve(pick ? pick(o.options) : -1);
      },
      copy: (text) => { out.copied.push(text); },
      toast: noop,
      choose: async () => -1,
      addMessageAction: (o) => { actions.push(o); return noop; },
   };
   const surfaces = {
      call: (area, op, args) => {
         if (area === "composer" && op === "insert") out.inserted.push(args.text);
         return null;
      },
      on: () => noop,
   };
   const fallback = (target) => new Proxy(target, { get: (t, k) => (k in t ? t[k] : () => noop) });
   const phoenix = fallback({
      surfaces,
      platform: "windows",
      log: { info: noop, warn: noop, error: noop, debug: noop },
      storage: { get: () => undefined, set: noop, delete: noop, keys: () => [] },
      settings: { define: () => ({}) },
      onUnload: noop,
      fail: noop,
      sleep: async () => {},
      fetch: async () => { throw new Error("offline"); },
      on: noop,
      enqueue: noop,
      messages: fallback({ onSend: () => noop, addLocal: () => "1", runSendHooks: (t) => t }),
      commands: { register: () => noop, list: () => [] },
      ui: fallback(ui),
      discord: fallback({ get: async () => ({ ok: false, status: 0, json: () => null, text: () => "" }) }),
   });
   Function("phoenix", source)(phoenix);
   const ctx = (embeds) => ({
      channelId: "5", messageId: "9", currentUserId: null, reply: () => "",
      message: { id: "9", channel_id: "5", type: 0, flags: 0, content: "see https://e.x/", author: { id: "3", username: "a", discriminator: "0" }, attachments: [], embeds, mentions: [], timestamp: "2026-12-05T12:00:00.000000+00:00" },
   });
   return () => {
      for (const embeds of [[], [{ url: "https://e.x/" }]]) {
         for (const a of actions) {
            const shown = !!a.visible?.(ctx(embeds));
            out.rows.push({ label: a.label, embeds: embeds.length, shown });
            if (shown) a.onPress?.(ctx(embeds));
         }
      }
      return JSON.stringify(out);
   };
}"#;

#[test]
fn a_modal_picker_and_menu_rows_work_like_discord() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture_tsx("src/userplugins/picky", FIXTURE_PICKER);
      let request = request("src/userplugins/picky", "Picky", "a test plugin", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let source = answer["source"].as_str().expect("a source").to_owned();
   let report = on_build_thread(move || {
      let runtime = Runtime::new().expect("runtime");
      runtime.set_max_stack_size(512 * 1024);
      let context = Context::full(&runtime).expect("context");
      let report = context.with(|ctx| {
         lockdown(&ctx, Vec::new()).catch(&ctx).expect("lockdown");
         let run = ctx.eval::<Function<'_>, _>(PICKER_RUN).catch(&ctx).expect("fake phoenix");
         let report = run
            .call::<_, Function<'_>>((source,))
            .catch(&ctx)
            .expect("the plugin starts");
         rquickjs::Persistent::save(&ctx, report)
      });
      while runtime.execute_pending_job().unwrap_or(false) {}
      context.with(|ctx| {
         report
            .restore(&ctx)
            .expect("report")
            .call::<_, String>(())
            .catch(&ctx)
            .expect("report runs")
      })
   });
   let report: serde_json::Value = serde_json::from_str(&report).expect("JSON");
   let sheets = report["sheets"].as_array().expect("sheets");
   // Every format and both actions are options, with timestamps written out.
   assert_eq!(sheets.len(), 2, "{report}");
   assert_eq!(sheets[0]["title"], "Picker", "{report}");
   let options = sheets[0]["options"].as_array().expect("options");
   assert_eq!(options.len(), 11, "{report}");
   assert_eq!(options[9], "Copy", "{report}");
   assert_eq!(options[10], "Insert", "{report}");
   assert!(options[..9].iter().all(|o| !o.as_str().unwrap_or("<").contains('<')), "{report}");
   assert!(options.iter().all(|o| o.as_str().is_some_and(|o| o.chars().count() <= 21)), "{report}");
   // Picking a format shows the sheet again; Insert then puts that format in.
   assert_eq!(report["inserted"][0], "<t:1796507772:D>", "{report}");
   // The embed converter hands back the embed; the row the sample did not
   // show is reachable once the message has the embed.
   assert_eq!(report["inserted"][1], "https://e.x/", "{report}");
   assert_eq!(report["inserted"][2], "removed", "{report}");
   let rows = report["rows"].as_array().expect("rows");
   assert!(rows.iter().any(|r| r["label"] == "Show Embed" && r["embeds"] == 0 && r["shown"] == true), "{report}");
   assert!(rows.iter().any(|r| r["label"] == "Show Embed" && r["embeds"] == 1 && r["shown"] == false), "{report}");
   assert!(rows.iter().any(|r| r["embeds"] == 1 && r["shown"] == true), "{report}");
}

const FIXTURE_LINK: &str = r#"import definePlugin from "@utils/types";
import { insertTextIntoChatInputBox } from "@utils/discord";
import { Menu } from "@webpack/common";

export default definePlugin({
    name: "Linky",
    description: "a test plugin",
    authors: [],
    contextMenus: {
        message(children, props) {
            if (props.itemSrc || !props.itemHref) return;
            children.push(<Menu.MenuItem id="vc-link" label="Show Embed" action={() => insertTextIntoChatInputBox(props.itemHref)} />);
        },
    },
});
"#;

/// The build of `FIXTURE_LINK` started on a `phoenix` with a `menus` surface,
/// asked for its message rows and for its link rows on the second of two links.
const LINK_RUN: &str = r#"(source) => {
   const noop = () => {};
   const out = { inserted: [], copied: [], actions: [], rows: null };
   const actions = [];
   const listeners = {};
   const ui = {
      copy: (text) => { out.copied.push(text); },
      toast: noop,
      choose: async () => -1,
      addMessageAction: (o) => { actions.push(o); return noop; },
   };
   const surfaces = {
      call: (area, op, args) => {
         if (area === "composer" && op === "insert") out.inserted.push(args.text);
         return null;
      },
      on: (area, kind, handler, options) => {
         if (area !== "menus") throw new Error(`${area} ${kind}: not-found-in-this-build`);
         listeners[`${kind}:${options?.target}`] = handler;
         return noop;
      },
   };
   const fallback = (target) => new Proxy(target, { get: (t, k) => (k in t ? t[k] : () => noop) });
   const phoenix = fallback({
      platform: "windows",
      log: { info: noop, warn: noop, error: noop, debug: noop },
      storage: { get: () => undefined, set: noop, delete: noop, keys: () => [] },
      settings: { define: () => ({}) },
      onUnload: noop,
      fail: noop,
      sleep: async () => {},
      fetch: async () => { throw new Error("offline"); },
      on: noop,
      enqueue: noop,
      surfaces,
      messages: fallback({ onSend: () => noop, addLocal: () => "1", runSendHooks: (t) => t }),
      commands: { register: () => noop, list: () => [] },
      ui: fallback(ui),
      discord: fallback({ get: async () => ({ ok: false, status: 0, json: () => null, text: () => "" }) }),
   });
   Function("phoenix", source)(phoenix);
   const message = { id: "9", channel_id: "5", type: 0, flags: 0, content: "https://a.x/ and https://b.x/", author: { id: "3", username: "a", discriminator: "0" }, attachments: [], embeds: [], mentions: [], timestamp: "2026-12-05T12:00:00.000000+00:00" };
   return () => {
      const ctx = { channelId: "5", messageId: "9", currentUserId: null, reply: () => "", message };
      for (const a of actions) out.actions.push({ label: a.label, shown: !!a.visible?.(ctx) });
      const context = { message_id: "9", channel_id: "5", url: "https://b.x/", message };
      out.rows = listeners["rows:link"]?.({ target: "link", context }) ?? null;
      const id = out.rows?.[0]?.id;
      listeners["pressed:link"]?.({ target: "link", id, context });
      return JSON.stringify(out);
   };
}"#;

#[test]
fn a_link_row_acts_on_the_link_right_clicked() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture_tsx("src/userplugins/linky", FIXTURE_LINK);
      let request = request("src/userplugins/linky", "Linky", "a test plugin", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let source = answer["source"].as_str().expect("a source").to_owned();
   let report = on_build_thread(move || {
      let runtime = Runtime::new().expect("runtime");
      runtime.set_max_stack_size(512 * 1024);
      let context = Context::full(&runtime).expect("context");
      let report = context.with(|ctx| {
         lockdown(&ctx, Vec::new()).catch(&ctx).expect("lockdown");
         let run = ctx.eval::<Function<'_>, _>(LINK_RUN).catch(&ctx).expect("fake phoenix");
         let report = run
            .call::<_, Function<'_>>((source,))
            .catch(&ctx)
            .expect("the plugin starts");
         rquickjs::Persistent::save(&ctx, report)
      });
      while runtime.execute_pending_job().unwrap_or(false) {}
      context.with(|ctx| {
         report
            .restore(&ctx)
            .expect("report")
            .call::<_, String>(())
            .catch(&ctx)
            .expect("report runs")
      })
   });
   let report: serde_json::Value = serde_json::from_str(&report).expect("JSON");
   // The row waits for a link right click instead of taking the message's
   // first link, and then acts on that link.
   let actions = report["actions"].as_array().expect("actions");
   assert!(actions.iter().all(|a| a["shown"] == false), "{report}");
   assert_eq!(report["rows"][0]["label"], "Show Embed", "{report}");
   assert_eq!(report["inserted"][0], "https://b.x/", "{report}");
}

const FIXTURE_LABELS: &str = r#"import { ChatBarButton } from "@api/ChatButtons";
import { findGroupChildrenByChildId } from "@api/ContextMenu";
import { definePluginSettings } from "@api/Settings";
import definePlugin, { OptionType } from "@utils/types";
import { Menu } from "@webpack/common";

const settings = definePluginSettings({
    ignoreMuted: { type: OptionType.BOOLEAN, description: "Skip notifications from muted servers, channels, or users", default: true },
    showNotificationsForTheCurrentlyActiveChannel: { type: OptionType.BOOLEAN, description: "Also for the open channel", default: false },
    styleDirectMessagesList: { type: OptionType.BOOLEAN, description: "In the DM list", default: true },
    styleDirectMessagesMessages: { type: OptionType.BOOLEAN, description: "In DM messages", default: true },
});

export default definePlugin({
    name: "Labeller",
    description: "a test plugin",
    authors: [],
    settings,
    contextMenus: {
        message(children, { message }) {
            const group = findGroupChildrenByChildId("copy-text", children);
            group?.push(
                <Menu.MenuItem id="vc-long" label="Answer This Question With AI" action={() => message.id} />,
                <Menu.MenuCheckboxItem id="vc-check" label="Show Translated Message Text" checked={true} action={() => {}} />,
            );
        },
    },
    messagePopoverButton: {
        icon: () => null,
        render: message => ({ label: "Copy the Message Link As Markdown", icon: () => null, message, onClick: () => {} }),
    },
    chatBarButton: {
        icon: () => null,
        render: () => <ChatBarButton tooltip="Enable Reverse Message" onClick={() => {}}><svg viewBox="0 0 1 1"><path d="M0 0" /></svg></ChatBarButton>,
    },
});
"#;

#[test]
fn every_label_fits_in_21_characters() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture_tsx("src/userplugins/labeller", FIXTURE_LABELS);
      let request = request("src/userplugins/labeller", "Labeller", "a test plugin", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   assert_eq!(answer["ok"], true, "{answer}");
   let source = answer["source"].as_str().expect("a source").to_owned();
   let report = on_build_thread(move || {
      let runtime = Runtime::new().expect("runtime");
      runtime.set_max_stack_size(512 * 1024);
      let context = Context::full(&runtime).expect("context");
      context.with(|ctx| {
         lockdown(&ctx, Vec::new()).catch(&ctx).expect("lockdown");
         let run = ctx
            .eval::<Function<'_>, _>(FAKE_PHOENIX)
            .catch(&ctx)
            .expect("fake phoenix");
         run.call::<_, String>((source,))
            .catch(&ctx)
            .map_err(|err| err.to_string())
      })
   })
   .expect("the plugin starts frozen");
   let report: serde_json::Value = serde_json::from_str(&report).expect("JSON");
   assert_eq!(report["failed"], serde_json::json!([]), "{report}");
   let labels = report["labels"].as_array().expect("labels");
   let titles = report["titles"].as_object().expect("titles");
   for text in labels.iter().chain(titles.values()).filter_map(|v| v.as_str()) {
      assert!(text.chars().count() <= 21, "{text:?} is over 21 characters: {report}");
   }
   // Cut at whole words, keeping what the control does.
   for want in ["Enable Reverse", "Answer Question", "Show Translated (on)", "Copy Message Link"] {
      assert!(labels.contains(&serde_json::json!(want)), "no {want:?}: {report}");
   }
   // A setting is named after its key, as on Equicord's page; the description stays whole.
   assert_eq!(titles["ignoreMuted"], "Ignore Muted", "{report}");
   assert_eq!(report["descriptions"]["ignoreMuted"], "Skip notifications from muted servers, channels, or users", "{report}");
   let long = titles["showNotificationsForTheCurrentlyActiveChannel"].as_str().expect("a title");
   assert_eq!(long, "Show Notifications", "{report}");
   // Two names cut to the same words keep the words that tell them apart.
   assert_eq!(titles["styleDirectMessagesList"], "Direct Messages List", "{report}");
   assert_eq!(titles["styleDirectMessagesMessages"], "Style Direct Messages", "{report}");
   assert!(
      report["descriptions"]["showNotificationsForTheCurrentlyActiveChannel"]
         .as_str()
         .is_some_and(|d| d.starts_with("Show Notifications For The Currently Active Channel: ")),
      "{report}"
   );
}

/// A `phoenix` with the parts the shim reaches at start, in a locked-down
/// realm, so the build's own code proves it runs frozen.
const FAKE_PHOENIX: &str = r#"(source) => {
   const noop = () => {};
   const saved = {};
   const store = {};
   const sends = [];
   const subscribed = [];
   const failed = [];
   const values = {};
   const titles = {};
   const descriptions = {};
   const labels = [];
   const button = (options) => {
      labels.push(options.label);
      for (const child of options.children ?? []) labels.push(child.label);
      const remove = noop;
      remove.update = (patch) => { if (patch && typeof patch.label === "string") labels.push(patch.label); };
      return remove;
   };
   const phoenix = {
      platform: "windows",
      log: { info: noop, warn: noop, error: noop, debug: noop },
      storage: { get: (k) => store[k], set: (k, v) => { store[k] = v; }, delete: (k) => { delete store[k]; }, keys: () => Object.keys(store) },
      settings: {
         define(schema) {
            const out = {};
            for (const key of Object.keys(schema)) {
               titles[key] = schema[key].title;
               descriptions[key] = schema[key].description;
               values[key] = schema[key].default;
               Object.defineProperty(out, key, { enumerable: true, get: () => values[key], set: (v) => { saved[key] = v; values[key] = v; } });
            }
            return out;
         },
      },
      onUnload: noop,
      fail: (m) => failed.push(m),
      sleep: async () => {},
      fetch: async () => { throw new Error("offline"); },
      gateway: Object.freeze({ messageCreate: Object.freeze({}), typingStart: Object.freeze({}) }),
      on: (sig, fn) => subscribed.push(sig),
      enqueue: noop,
      messages: { onSend: (fn) => { sends.push(fn); return noop; }, addLocal: () => "1", runSendHooks: (t) => t },
      commands: { register: () => noop, list: () => [] },
      ui: {
         toast: noop,
         copy: noop,
         choose: async () => null,
         addMessageAction: button,
         addComposerButton: button,
         addHeaderButton: button,
         addAccountButton: button,
         addServerListButton: button,
         addMessageAccessory: () => noop,
      },
      discord: { get: async () => ({ ok: false, status: 0, json: () => null, text: () => "" }) },
   };
   Function("phoenix", source)(phoenix);
   const sent = sends.map((fn) => fn("hello", { channelId: "1", currentUserId: null, reply: () => "" }));
   return JSON.stringify({ saved, failed, subscribed: subscribed.length, sent, labels, titles, descriptions });
}"#;

#[test]
fn what_it_builds_starts_in_a_locked_down_realm() {
   let answer = on_build_thread(|| {
      let (files, read) = fixture("src/userplugins/fixture", FIXTURE_SEND);
      let request = request("src/userplugins/fixture", "Fixture", "a test plugin", &files, "fixture");
      run_build(read, &request, Duration::from_secs(120))
   })
   .expect("the build runs");
   let source = answer["source"].as_str().expect("a source").to_owned();
   let report = on_build_thread(move || {
      let runtime = Runtime::new().expect("runtime");
      runtime.set_max_stack_size(512 * 1024);
      let context = Context::full(&runtime).expect("context");
      context.with(|ctx| {
         lockdown(&ctx, Vec::new()).catch(&ctx).expect("lockdown");
         let run = ctx
            .eval::<Function<'_>, _>(FAKE_PHOENIX)
            .catch(&ctx)
            .expect("fake phoenix");
         run.call::<_, String>((source,))
            .catch(&ctx)
            .map_err(|err| err.to_string())
      })
   })
   .expect("the plugin starts frozen");
   let report: serde_json::Value = serde_json::from_str(&report).expect("JSON");
   assert_eq!(report["failed"], serde_json::json!([]), "{report}");
   // start() wrote every kind of setting through the writable properties.
   assert_eq!(report["saved"]["loud"], false, "{report}");
   assert_eq!(report["saved"]["times"], 3, "{report}");
   // The shim hands the option value on; the runtime coerces it to the option text.
   assert_eq!(report["saved"]["mode"], 2, "{report}");
   // A BIGINT is kept as text, so a snowflake keeps every digit, and reads back as a BigInt.
   assert_eq!(report["saved"]["id"], "1026532993923293185", "{report}");
   // flux MESSAGE_CREATE, the stores' warm-up and TYPING_START.
   assert!(report["subscribed"].as_u64() >= Some(2), "{report}");
   // loud was turned off in start(), so the send hook leaves the text alone (and the id read
   // back whole).
   assert_eq!(report["sent"], serde_json::json!(["hello"]), "{report}");
}

// ---------------------------------------------------------------------------
// Bulk runs, driven by equicord/tools/bulk.mjs.

fn env_path(key: &str) -> PathBuf {
   PathBuf::from(std::env::var_os(key).unwrap_or_else(|| panic!("{key} is not set")))
}

/// The release's file list as the runtime's list.rs gives it to the builder:
/// sources under `src/` and the discord-types enums, `/`-separated.
fn file_list(root: &Path) -> Vec<String> {
   fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
      let Ok(entries) = fs::read_dir(dir) else {
         return;
      };
      for entry in entries.flatten() {
         let path = entry.path();
         if path.is_dir() {
            walk(root, &path, out);
            continue;
         }
         let Ok(rel) = path.strip_prefix(root) else {
            continue;
         };
         let rel = rel.to_string_lossy().replace('\\', "/");
         #[expect(
            clippy::case_sensitive_file_extension_comparisons,
            reason = "repository paths are matched with their exact case, like the other filters here"
         )]
         let wanted = (rel.starts_with("src/")
            && [".ts", ".tsx", ".js", ".jsx", ".json", ".css", ".scss", ".txt", ".html"]
               .iter()
               .any(|ext| rel.ends_with(ext)))
            || (rel.starts_with("packages/discord-types/enums/") && rel.ends_with(".ts"));
         if wanted {
            out.push(rel);
         }
      }
   }
   let mut out = Vec::new();
   walk(root, &root.join("src"), &mut out);
   walk(root, &root.join("packages/discord-types/enums"), &mut out);
   out.sort();
   out
}

#[derive(serde::Deserialize)]
struct Job {
   name: String,
   dir:  String,
   #[serde(default)]
   desc: String,
   out:  String,
}

/// Builds every job in `EQ_JOBS` (JSON lines of `{name, dir, desc, out}`)
/// from the Equicord checkout at `EQ_SRC`, `EQ_THREADS` at a time, writing each
/// source to `EQ_OUT/<out>` and one result line each to `EQ_OUT/build.jsonl`.
#[test]
#[ignore = "bulk run over a local Equicord checkout, see equicord/tools/bulk.mjs"]
fn bulk_build() {
   let root = env_path("EQ_SRC");
   let out = env_path("EQ_OUT");
   let tag = std::env::var("EQ_TAG").unwrap_or_else(|_| "local".to_owned());
   let threads = std::env::var("EQ_THREADS")
      .ok()
      .and_then(|n| n.parse::<usize>().ok())
      .unwrap_or(4)
      .max(1);
   let jobs = fs::read_to_string(env_path("EQ_JOBS"))
      .expect("EQ_JOBS reads")
      .lines()
      .filter(|line| !line.trim().is_empty())
      .map(|line| serde_json::from_str::<Job>(line).expect("a job line"))
      .collect::<std::collections::VecDeque<_>>();
   fs::create_dir_all(&out).expect("EQ_OUT is made");
   let files = Arc::new(file_list(&root));
   let queue = Arc::new(Mutex::new(jobs));
   let lines = Arc::new(Mutex::new(Vec::<String>::new()));
   let workers = (0..threads)
      .map(|_| {
         let (queue, lines, files, root, out, tag) = (
            Arc::clone(&queue),
            Arc::clone(&lines),
            Arc::clone(&files),
            root.clone(),
            out.clone(),
            tag.clone(),
         );
         std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
               loop {
                  let Some(job) = queue.lock().unwrap_or_else(PoisonError::into_inner).pop_front() else {
                     return;
                  };
                  let prefix = format!("https://local/{tag}/");
                  let base = root.clone();
                  let read = move |url: &str| {
                     let rel = url.strip_prefix(&prefix)?;
                     if rel.contains("..") {
                        return None;
                     }
                     fs::read_to_string(base.join(rel)).ok()
                  };
                  let started = Instant::now();
                  let request = request(&job.dir, &job.name, &job.desc, &files, &tag);
                  let answer = run_build(read, &request, Duration::from_secs(60));
                  let ms = started.elapsed().as_millis();
                  let line = match answer {
                     Ok(mut answer) => {
                        if let Some(source) = answer.get("source").and_then(|s| s.as_str()) {
                           fs::write(out.join(&job.out), source).expect("output writes");
                        }
                        if let Some(map) = answer.as_object_mut() {
                           map.remove("source");
                        }
                        serde_json::json!({ "name": job.name, "dir": job.dir, "out": job.out, "ms": ms, "answer": answer })
                     },
                     Err(err) => serde_json::json!({ "name": job.name, "dir": job.dir, "out": job.out, "ms": ms, "error": err }),
                  };
                  lines.lock().unwrap_or_else(PoisonError::into_inner).push(line.to_string());
               }
            })
            .expect("worker starts")
      })
      .collect::<Vec<_>>();
   for worker in workers {
      worker.join().expect("worker ends");
   }
   let lines = lines.lock().unwrap_or_else(PoisonError::into_inner).join("\n");
   fs::write(out.join("build.jsonl"), lines + "\n").expect("report writes");
}

/// Gateway events the stand-in gateway offers, as on a current desktop build.
const EVENTS: &[&str] = &[
   "READY",
   "RESUMED",
   "MESSAGE_CREATE",
   "MESSAGE_UPDATE",
   "MESSAGE_DELETE",
   "MESSAGE_DELETE_BULK",
   "MESSAGE_ACK",
   "MESSAGE_REACTION_ADD",
   "MESSAGE_REACTION_REMOVE",
   "MESSAGE_REACTION_REMOVE_ALL",
   "TYPING_START",
   "PRESENCE_UPDATE",
   "GUILD_CREATE",
   "GUILD_UPDATE",
   "GUILD_DELETE",
   "GUILD_MEMBER_ADD",
   "GUILD_MEMBER_UPDATE",
   "GUILD_MEMBER_REMOVE",
   "GUILD_MEMBERS_CHUNK",
   "GUILD_ROLE_CREATE",
   "GUILD_ROLE_UPDATE",
   "GUILD_ROLE_DELETE",
   "CHANNEL_CREATE",
   "CHANNEL_UPDATE",
   "CHANNEL_DELETE",
   "CHANNEL_PINS_UPDATE",
   "THREAD_CREATE",
   "THREAD_UPDATE",
   "THREAD_DELETE",
   "VOICE_STATE_UPDATE",
   "VOICE_SERVER_UPDATE",
   "RELATIONSHIP_ADD",
   "RELATIONSHIP_UPDATE",
   "RELATIONSHIP_REMOVE",
   "USER_UPDATE",
   "USER_SETTINGS_PROTO_UPDATE",
   "USER_NOTE_UPDATE",
   "CALL_CREATE",
   "CALL_UPDATE",
   "CALL_DELETE",
   "INTERACTION_CREATE",
   "SESSIONS_REPLACE",
   "STREAM_CREATE",
   "STREAM_DELETE",
   "EMBEDDED_ACTIVITY_UPDATE",
];

/// The stand-in UI, commands and gateway each plugin's `phoenix` gets, and
/// `fire`/`send` to drive them after the load. Set as a global before the
/// engine's lockdown, which freezes it with everything else.
const STAND_IN: &str = r#"((ui, events) => {
   const noop = () => {};
   const listeners = [];
   const camel = (name) => name.toLowerCase().split("_").map((p, i) => (i ? p.charAt(0).toUpperCase() + p.slice(1) : p)).join("");
   const handles = {};
   for (const event of events) {
      const key = camel(event);
      handles[key] = Object.freeze({ toString: () => "gateway." + key });
   }
   // What each plugin put on screen, for the UI smoke pass (uiSmoke/uiReport).
   const registered = [];
   const RECORDED = new Set([
      "addMessageAction", "addComposerButton", "addMessageAccessory", "addMemberDecoration",
      "addMessageHeaderDecoration", "addHeaderButton", "addAccountButton", "addServerListButton",
      "addUserPanel", "addProfileSection", "addProfileTab", "notify", "showSheet", "openPage",
      "copy", "toast", "openUrl",
   ]);
   const install = (api, messages, plugin, gateway) => {
      const methods = {};
      for (const name of ui) {
         if (RECORDED.has(name)) {
            methods[name] = (options) => {
               const entry = { plugin, kind: name, options, removed: false, updates: 0 };
               registered.push(entry);
               const remove = () => { entry.removed = true; };
               remove.update = () => { entry.updates++; };
               if (name === "showSheet" || name === "choose") return Promise.resolve(-1);
               if (name === "openPage") return { close: noop };
               if (name === "addUserPanel") return { update: () => { entry.updates++; }, remove };
               return remove;
            };
            continue;
         }
         methods[name] =
            name === "choose" ? async () => -1
            : name === "root" || name === "node" ? () => null
            : name === "find" || name === "findDown" ? () => []
            : () => noop;
      }
      api.ui = Object.freeze(methods);
      api.commands = Object.freeze({ register: () => noop, list: () => [] });
      messages.onSend = (fn) => { listeners.push({ plugin, sig: "send", fn }); return noop; };
      messages.runSendHooks = (text) => text;
      messages.onEmojiPick = () => noop;
      messages.onStickerPick = () => noop;
      if (gateway) {
         api.gateway = Object.freeze({ ...handles });
         api.on = (sig, fn) => { listeners.push({ plugin, sig, fn }); };
         api.hook = (sig, hooks) => {
            if (hooks && typeof hooks.after === "function") listeners.push({ plugin, sig, fn: hooks.after });
         };
         api.enqueue = noop;
         api.dispatch = () => false;
      }
   };
   const fire = (name, payload) => {
      const sig = handles[camel(name)];
      const errors = [];
      let calls = 0;
      for (const l of listeners) {
         if (l.sig !== sig) continue;
         calls++;
         try {
            l.fn(JSON.parse(payload));
         } catch (e) {
            errors.push([l.plugin, String(e)]);
         }
      }
      return JSON.stringify({ calls, errors });
   };
   const send = (text) => {
      const errors = [];
      let calls = 0;
      for (const l of listeners) {
         if (l.sig !== "send") continue;
         calls++;
         try {
            const r = l.fn(text, { channelId: "100000000000000001", currentUserId: null, reply: () => "" });
            if (typeof r === "string") text = r;
         } catch (e) {
            errors.push([l.plugin, String(e)]);
         }
      }
      return JSON.stringify({ calls, errors, text });
   };
   const ctx = () => ({
      channelId: "100000000000000001",
      currentUserId: "400000000000000001",
      reply: () => "",
      messageId: "200000000000000002",
      message: {
         id: "200000000000000002", channel_id: "100000000000000001", type: 0, flags: 0,
         content: "Walked 5 km with 10 lbs at 72F, aGVsbG8gd29ybGQ= see https://example.com/page",
         author: { id: "300000000000000001", username: "someone", global_name: "Someone", discriminator: "0", avatar: null },
         attachments: [], embeds: [], mentions: [], mention_roles: [], timestamp: "2026-12-05T12:00:00.000000+00:00",
         edited_timestamp: null, tts: false, mention_everyone: false, pinned: false,
      },
   });
   const results = [];
   const short = (v) => {
      if (v === undefined || v === null || v === false) return v ?? null;
      if (typeof v === "string") return v.slice(0, 160);
      try { return JSON.parse(JSON.stringify(v, (k, x) => (typeof x === "string" ? x.slice(0, 160) : x))); } catch (_) { return String(v); }
   };
   // Runs what each plugin registered once with a sample message and user, the way Phoenix
   // would: visible/onPress for message rows, render for accessories and decorations, onPress for
   // buttons. Results settle in uiReport, after the job queue ran.
   const uiSmoke = () => {
      for (const r of registered) {
         if (r.removed) continue;
         const o = r.options || {};
         const out = { plugin: r.plugin, kind: r.kind, label: typeof o.label === "string" ? o.label : (typeof o.title === "string" ? o.title : null) };
         results.push(out);
         const run = (key, fn) => {
            try {
               const v = fn();
               if (v && typeof v.then === "function") {
                  out[key] = "pending";
                  v.then((x) => { out[key] = short(x); }, (e) => { out[key] = "rejected: " + String(e); });
               } else out[key] = short(v);
            } catch (e) {
               out[key] = "threw: " + String(e);
            }
         };
         switch (r.kind) {
            case "addMessageAction":
               if (typeof o.visible === "function") run("visible", () => o.visible(ctx()));
               if (typeof o.onPress === "function") run("pressed", () => { o.onPress(ctx()); return "ok"; });
               if (Array.isArray(o.children)) {
                  out.children = o.children.map((c) => c && c.label);
                  o.children.forEach((c, i) => c && typeof c.onPress === "function" && run("child" + i, () => { c.onPress(ctx()); return "ok"; }));
               }
               break;
            case "addMessageAccessory":
               run("rendered", () => o.render(ctx()));
               break;
            case "addMemberDecoration":
            case "addMessageHeaderDecoration":
               run("rendered", () => o.render({ userId: "300000000000000001" }));
               break;
            case "addComposerButton":
            case "addAccountButton":
            case "addHeaderButton":
               out.icon = typeof o.icon === "string" ? (o.icon.startsWith("<svg") ? "svg" : o.icon.slice(0, 40)) : null;
               if (typeof o.onPress === "function") run("pressed", () => { o.onPress(ctx()); return "ok"; });
               break;
            case "addServerListButton":
               if (typeof o.onPress === "function") run("pressed", () => { o.onPress(); return "ok"; });
               break;
            case "addHoverBarButton":
               out.label = typeof o.tooltip === "string" ? o.tooltip : (typeof o.label === "string" ? o.label : null);
               out.icon = typeof o.icon === "string" ? (o.icon.startsWith("<svg") ? "svg" : o.icon.slice(0, 40)) : null;
               if (typeof o.shouldShow === "function") run("visible", () => o.shouldShow(ctx()));
               break;
            case "addMenuAction":
               out.target = o.target ?? null;
               if (Array.isArray(o.children)) out.children = o.children.map((c) => c && c.label);
               break;
            default:
               out.options = short(o);
         }
      }
      return String(results.length);
   };
   const uiReport = () => JSON.stringify(results.map((r) => ({ ...r })).concat(
      registered.filter((r) => r.removed).map((r) => ({ plugin: r.plugin, kind: r.kind, removed: true }))));
   return Object.freeze({ install, fire, send, uiSmoke, uiReport });
})"#;

/// `phoenix.ui` methods on desktop (`interface Ui` in phoenix.d.ts).
const UI_METHODS: &[&str] = &[
   "addAccountButton",
   "addChannelDecoration",
   "addComposerButton",
   "addHeaderButton",
   "addHoverBarButton",
   "addMemberDecoration",
   "addMenuAction",
   "addMessageAccessory",
   "addMessageAction",
   "addMessageHeaderDecoration",
   "addProfileSection",
   "addProfileTab",
   "addServerListButton",
   "addServerTooltip",
   "addShortcut",
   "addUserPanel",
   "choose",
   "collapseChannels",
   "copy",
   "disableCallIdle",
   "disableHaptics",
   "dispatch",
   "find",
   "findDown",
   "hide",
   "hideCount",
   "importFont",
   "mount",
   "node",
   "notify",
   "onEvent",
   "onNode",
   "openPage",
   "openUrl",
   "patchProps",
   "patchView",
   "restart",
   "root",
   "setDefaultFont",
   "showSheet",
   "stayAfterForward",
   "toast",
   "unlockAvatarViewer",
   "unlockStreamQuality",
   "update",
];

/// A platform with no Discord behind it: no network, no cache, stand-ins for
/// the desktop UI and the gateway.
struct Offline;

impl Platform for Offline {
   fn send(&self, request: &Request) -> Result<Response, FetchError> {
      Err(FetchError::Platform {
         url:     request.url.clone(),
         message: "offline check".to_owned(),
      })
   }

   fn query(&self, _database: &Path, _sql: &str, _args: &[String]) -> Result<Rows, StoreError> {
      Err(StoreError::NotStarted)
   }

   fn discord(
      &self,
      _method: &str,
      _path: &str,
      _headers: Vec<(String, String)>,
      _body: Vec<u8>,
   ) -> Result<Response, DiscordError> {
      Err(DiscordError::NoSession)
   }

   fn authorize(&self, _request: &Authorization) -> Result<String, DiscordError> {
      Err(DiscordError::NoSession)
   }

   fn init(&self, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
      let make = ctx.eval::<Function<'_>, _>(STAND_IN)?;
      let stand_in = make.call::<_, Object<'_>>((UI_METHODS.to_vec(), EVENTS.to_vec()))?;
      ctx.globals().set("__eqcheck", stand_in)
   }

   fn api<'js>(
      &self,
      ctx: &Ctx<'js>,
      plugin: &str,
      permissions: &Permissions,
      api: &Object<'js>,
      messages: &Object<'js>,
   ) -> rquickjs::Result<()> {
      ctx.globals()
         .get::<_, Object<'js>>("__eqcheck")?
         .get::<_, Function<'js>>("install")?
         .call((
            api.clone(),
            messages.clone(),
            plugin,
            permissions.allows(Permission::Gateway),
         ))
   }

   fn unload(&self, _ctx: &Ctx<'_>, _plugin: &str) {}

   fn staff(&self, _image: &'static Image<'static>) {}

   fn gateway(&self, _store: *mut c_void) {}

   fn started(&self, _first_run: bool, _plugins: &[String]) {}

   fn refresh(&self) {}

   fn toast(&self, _message: &str) {}

   fn notify(&self, _notice: Notice<'_>) {}
}

static OFFLINE: Offline = Offline;

/// Every warning and error, kept for the report.
struct Lines(Mutex<Vec<(log::Level, String)>>);

impl log::Log for Lines {
   fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
      metadata.level() <= log::Level::Info
   }

   fn log(&self, record: &log::Record<'_>) {
      if self.enabled(record.metadata()) {
         self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((record.level(), record.args().to_string()));
      }
   }

   fn flush(&self) {}
}

static LINES: Lines = Lines(Mutex::new(Vec::new()));

/// Sample events for the smoke pass: a DM message from someone else, an edit,
/// a delete, typing and a presence.
const SMOKE: &[(&str, &str)] = &[
   (
      "MESSAGE_CREATE",
      r#"{"id":"200000000000000001","channel_id":"100000000000000001","channel_type":1,"type":0,"content":"hello there https://example.com/?utm_source=x","author":{"id":"300000000000000001","username":"someone","global_name":"Someone","discriminator":"0","avatar":null},"attachments":[],"embeds":[],"mentions":[],"mention_roles":[],"timestamp":"2026-12-05T12:00:00.000000+00:00","edited_timestamp":null,"tts":false,"mention_everyone":false,"pinned":false,"flags":0}"#,
   ),
   (
      "MESSAGE_UPDATE",
      r#"{"id":"200000000000000001","channel_id":"100000000000000001","content":"hello again","author":{"id":"300000000000000001","username":"someone","discriminator":"0","avatar":null},"edited_timestamp":"2026-12-05T12:01:00.000000+00:00","attachments":[],"embeds":[],"mentions":[]}"#,
   ),
   (
      "MESSAGE_DELETE",
      r#"{"id":"200000000000000001","channel_id":"100000000000000001"}"#,
   ),
   (
      "TYPING_START",
      r#"{"channel_id":"100000000000000001","user_id":"300000000000000001","timestamp":1796500000}"#,
   ),
   (
      "PRESENCE_UPDATE",
      r#"{"user":{"id":"300000000000000001"},"status":"online","activities":[],"client_status":{"desktop":"online"}}"#,
   ),
];

/// Starts the runtime on `EQ_HOME` (its `plugins/` holds the batch, its
/// `plugins.json` turns them all on), lets async starts settle, fires the
/// [`SMOKE`] events and a message through the send hooks, and writes what
/// each plugin did to `EQ_REPORT`.
#[test]
#[ignore = "bulk run over built plugins, see equicord/tools/bulk.mjs"]
fn bulk_load() {
   let home = env_path("EQ_HOME");
   let report = env_path("EQ_REPORT");
   let _ = log::set_logger(&LINES);
   log::set_max_level(log::LevelFilter::Info);
   let image = crate::target().expect("the test process is an image");
   let registry: &'static phoenix_sigs::registry::GatewayRegistry =
      Box::leak(Box::new(phoenix_sigs::registry::GatewayRegistry::from_entries(Vec::new())));
   let started = crate::start_hooked(&OFFLINE, image, registry, home, Vec::new()).expect("the runtime starts");
   // phoenix.fail from an async start, and the shim's 1.5 s install watch.
   std::thread::sleep(Duration::from_millis(1500));
   let fire = |name: &str, payload: &str| -> serde_json::Value {
      let text = crate::engine().expect("engine").with(|ctx| {
         let stand_in = ctx.globals().get::<_, Object<'_>>("__eqcheck")?;
         stand_in.get::<_, Function<'_>>("fire")?.call::<_, String>((name, payload))
      });
      text.ok()
         .and_then(|text| serde_json::from_str(&text).ok())
         .unwrap_or_default()
   };
   let mut smoke = serde_json::Map::new();
   for (name, payload) in SMOKE {
      smoke.insert((*name).to_owned(), fire(name, payload));
   }
   let sent = {
      let engine = crate::engine().expect("engine");
      engine
         .with(|ctx| {
            let stand_in = ctx.globals().get::<_, Object<'_>>("__eqcheck")?;
            stand_in
               .get::<_, Function<'_>>("send")?
               .call::<_, String>(("see https://example.com/page?utm_source=spam&id=5 :)",))
         })
         .ok()
         .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
         .unwrap_or_default()
   };
   let call = |name: &str| -> Option<String> {
      let engine = crate::engine().expect("engine");
      engine
         .with(|ctx| {
            let stand_in = ctx.globals().get::<_, Object<'_>>("__eqcheck")?;
            stand_in.get::<_, Function<'_>>(name)?.call::<_, String>(())
         })
         .ok()
   };
   let _ = call("uiSmoke");
   std::thread::sleep(Duration::from_millis(800));
   let ui = call("uiReport")
      .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
      .unwrap_or_default();
   std::thread::sleep(Duration::from_millis(300));
   let lines = LINES
      .0
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone();
   let plugins = crate::plugins()
      .into_iter()
      .map(|info| {
         let tag = format!("[{}]", info.name);
         let mine = lines
            .iter()
            .filter(|(_, line)| line.starts_with(&tag) || line.contains(&format!("plugin {} ", info.name)))
            .collect::<Vec<_>>();
         let errors = mine
            .iter()
            .filter(|(level, _)| *level == log::Level::Error)
            .map(|(_, line)| line.clone())
            .collect::<Vec<_>>();
         let warnings = mine
            .iter()
            .filter(|(level, _)| *level == log::Level::Warn)
            .map(|(_, line)| line.clone())
            .collect::<Vec<_>>();
         let (state, error) = match &info.state {
            PluginState::On => ("on", None),
            PluginState::Off => ("off", None),
            PluginState::Failed(error) => ("failed", Some(error.clone())),
            PluginState::Unsupported { .. } => ("unsupported", None),
         };
         serde_json::json!({
            "name": info.name,
            "shown": info.shown(),
            "state": state,
            "error": error,
            "permissions": info.permissions.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "settings": info.settings.len(),
            "settingTitles": info.settings.iter().map(|setting| setting.title.clone()).collect::<Vec<_>>(),
            "errors": errors,
            "warnings": warnings,
         })
      })
      .collect::<Vec<_>>();
   let out = serde_json::json!({
      "loaded": started.plugins,
      "plugins": plugins,
      "smoke": smoke,
      "send": sent,
      "ui": ui,
   });
   fs::write(&report, serde_json::to_string_pretty(&out).expect("JSON")).expect("report writes");
}
