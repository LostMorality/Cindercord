//! The `plugin-store` surface (B11): plugin settings, switches, presets,
//! settings backups, installs, the new-plugins list, the What's-new feed and
//! the themes. Needs `hooks`. See `work/w2-contract.md` for the contract's
//! operations and events; the extra operations below answer the same way.
//!
//! Locking: a JS caller holds the JS engine while it calls, and a wasm
//! caller runs on its own session. Reads take the engine without waiting for
//! a JS caller (answering from the last list seen) and with a short wait for
//! a wasm one. Everything that changes plugins runs in order on one worker
//! thread: a wasm caller waits for its answer (bounded), a JS caller gets
//! `null` at once and the change lands as soon as its script returns. The
//! worker is also where the events fire, never `call` or `listened`.
//!
//! | op | args | answer |
//! |---|---|---|
//! | `list` | `{}` | `[{name, title, enabled, kind, state, description, version, author, restart, has_settings}]` |
//! | `get-settings` | `{plugin}` | `{key: value}` |
//! | `set-settings` | `{plugin, settings}` | `null` (wasm: `{applied, skipped}`) |
//! | `set-enabled` | `{plugin, enabled}` | `null` |
//! | `presets` | `{}` | `[{name, plugins, settings, created}]` |
//! | `save-preset` | `{name, plugins?, settings?}` | `null` |
//! | `apply-preset` | `{name}` | `null` (wasm: the plan it ran) |
//! | `plan-preset` | `{name}` | `{turn_on, turn_off, settings, missing}` |
//! | `rename-preset` | `{name, to}` | `null` |
//! | `delete-preset` | `{name}` | `null` |
//! | `export-settings` | `{}` | `{json}` |
//! | `import-settings` | `{json}` | `null` (wasm: `{plugins, missing}`) |
//! | `install-url` | `{url}` | `{plugin}` or `{repository}` |
//! | `uninstall` | `{plugin}` | `null` |
//! | `repositories` | `{}` | `[{url, label}]` |
//! | `add-repository` | `{url}` | `{repository}` |
//! | `remove-repository` | `{url}` | `null` |
//! | `open-settings` | `{plugin}` | `null` |
//! | `new-plugins` | `{}` | `[name]` |
//! | `new-settings` | `{}` | `{plugin: [key]}` |
//! | `mark-known` | `{}` | `null` |
//! | `whats-new` | `{}` | `{version, loader, plugins, busy, status, failure, changelog}` |
//! | `check-updates` | `{}` | `null` |
//! | `apply-updates` | `{}` | `null` |
//! | `themes` | `{}` | `[{name, title, enabled, description, author, has_settings, online}]` |
//! | `set-theme` | `{name, enabled}` | `null` |
//! | `notice-log` | `{}` | `[{id, at, title, body, icon}]`, the newest first |
//! | `clear-notice-log` | `{id?}` | `null` |
//! | `share` | `{key, value}` | `null` |
//! | `shared` | `{plugin, key}` | `{enabled, value}` |
//! | `set-toolbox` | `{items}` | `null` |
//! | `toolbox` | `{}` | `[{plugin, title, items}]` |
//! | `press-toolbox` | `{plugin, id}` | `null` |
//!
//! Events: `plugin-toggled` `{plugin, enabled}` for each switch that changed
//! and `plugins-changed` `{}` once per change to the list or any switch.
//! `shared-changed` `{plugin, key, value}` and `toolbox-press` `{id}` come
//! from [`crate::plugin_links`].

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      mpsc,
   },
   time::{
      Duration,
      Instant,
      SystemTime,
      UNIX_EPOCH,
   },
};

use phoenix_runtime::{
   Chosen,
   Control,
   PluginInfo,
   PluginState,
   ShortcutSpec,
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};
use serde::{
   Deserialize,
   Serialize,
};
use serde_json::{
   Map,
   Value,
   json,
};

use crate::{
   gpui::plugin_page::open_from_store,
   plugin_links,
   surfaces::{
      any,
      emit,
      of,
      unhooked,
   },
};

/// How long a wasm caller waits for the JS engine before a read fails.
const LOCK_WAIT: Duration = Duration::from_secs(3);
/// How long a wasm caller waits for its change on the worker. An Equicord
/// build's start is watched for a few seconds, and installs download.
const JOB_WAIT: Duration = Duration::from_secs(30);
/// What `export-settings` writes as its `format`.
const FORMAT: &str = "cindercord.settings";
const FORMAT_VERSION: u64 = 1;
/// Presets kept at most, and the longest name.
const MAX_PRESETS: usize = 200;
const MAX_NAME: usize = 80;
/// The largest backup `import-settings` reads.
const MAX_IMPORT: usize = 8 << 20;

const TOGGLED: &str = "plugin-toggled";
const CHANGED: &str = "plugins-changed";

/// The JS plugins as the engine last listed them, for JS callers, which hold
/// the engine while they call.
static JS_SEEN: Mutex<Vec<PluginInfo>> = Mutex::new(Vec::new());
/// Each plugin's switch as the last event round saw it, `None` before one.
static SWITCHES: Mutex<Option<BTreeMap<String, bool>>> = Mutex::new(None);
/// Guards the files in `<home>/plugin-store`.
static FILES: Mutex<()> = Mutex::new(());

type Job = Box<dyn FnOnce() + Send>;
static WORKER: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shows `plugin`'s own settings page, for the settings-pages surface. It
/// needs no `hooks`, unlike opening another plugin's page.
pub fn open_own(plugin: &str) -> Result<(), SurfaceError> {
   let plugin = plugin.to_owned();
   // A call holds the plugin's engine, and the page reads its settings.
   crate::settings_pages::open_later(move || {
      if !open_from_store(&plugin) {
         log::warn!("settings pages: {plugin}'s settings did not open");
      }
   })
}

/// Who called: a wasm plugin can wait, a JS one holds the engine.
struct Caller {
   name: String,
   wasm: bool,
}

impl Caller {
   fn of(name: &str) -> Self {
      Self {
         name: name.to_owned(),
         wasm: phoenix_runtime::runs_wasm(name),
      }
   }
}

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   let args = parse_args(call.args)?;
   let caller = Caller::of(call.plugin);
   let answer = match call.op {
      "list" => list(&caller),
      "get-settings" => get_settings(&caller, &args),
      "set-settings" => set_settings(&caller, &args),
      "set-enabled" => set_enabled(&caller, &args),
      "presets" => presets(),
      "save-preset" => save_preset(&caller, &args),
      "apply-preset" => apply_preset(&caller, &args),
      "plan-preset" => plan_preset(&caller, &args),
      "rename-preset" => rename_preset(&args),
      "delete-preset" => delete_preset(&args),
      "export-settings" => export_settings(&caller),
      "import-settings" => import_settings(&caller, &args),
      "install-url" => install_url(&caller, &args),
      "uninstall" => uninstall(&caller, &args),
      "repositories" => Ok(repositories()),
      "add-repository" => add_repository(&caller, &args),
      "remove-repository" => remove_repository(&args),
      "open-settings" => open_settings(&caller, &args),
      "open-folder" => {
         crate::gpui::plugins::open_folder();
         Ok(Value::Null)
      },
      "new-plugins" => new_plugins(&caller),
      "new-settings" => new_settings(&caller),
      "mark-known" => mark_known(&caller),
      "whats-new" => Ok(whats_new()),
      "check-updates" => {
         let quiet = args.get("quiet").and_then(Value::as_bool) == Some(true);
         submit(Box::new(if quiet {
            phoenix_runtime::update::check_quietly
         } else {
            phoenix_runtime::update::check_now
         }));
         Ok(Value::Null)
      },
      "apply-updates" => {
         submit(Box::new(phoenix_runtime::update::apply));
         Ok(Value::Null)
      },
      "themes" => Ok(themes()),
      "set-theme" => set_theme(&args),
      "options" => options(&caller, &args),
      "press" => press_setting(&caller, &args),
      "quick-css" => Ok(json!({
         "css": crate::mana_theme::quick_css(),
         "enabled": crate::mana_theme::quick_css_on(),
      })),
      "set-quick-css" => set_quick_css(&args),
      "notice-log" => Ok(crate::notice_log::list()),
      "clear-notice-log" => {
         let id = match args.get("id") {
            None => None,
            Some(id) => {
               let id = id.as_str().and_then(|id| id.parse().ok());
               Some(id.ok_or(SurfaceError::Invalid)?)
            },
         };
         crate::notice_log::clear(id);
         Ok(Value::Null)
      },
      "share" => plugin_links::share(&caller.name, &args),
      "shared" => shared(&caller, &args),
      "set-toolbox" => plugin_links::set_toolbox(&caller.name, &args),
      "toolbox" => toolbox(&caller),
      "press-toolbox" => press_toolbox(&caller, &args),
      other => return Err(unhooked(Surface::PluginStore, other)),
   }?;
   Ok(answer.to_string())
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   match listener.kind.as_str() {
      TOGGLED | CHANGED => {
         // The baseline the first change is told against, taken off this
         // thread: a JS caller holds the engine here.
         if lock(&SWITCHES).is_none() {
            submit(Box::new(|| {
               let plugins = all_blocking();
               let mut switches = lock(&SWITCHES);
               if switches.is_none() {
                  *switches = Some(switches_of(&plugins));
               }
            }));
         }
         Ok(())
      },
      plugin_links::SHARED_CHANGED | plugin_links::TOOLBOX_PRESS => Ok(()),
      other => Err(unhooked(Surface::PluginStore, other)),
   }
}

/// Stops what [`listened`] started. Plugins have no unload hook, so the last
/// `toolbox-press` listener of one going away takes its toolbox entries along.
pub fn unlistened(listener: &SurfaceListener) {
   let presses = plugin_links::TOOLBOX_PRESS;
   if listener.kind == presses
      && !of(Surface::PluginStore, presses)
         .iter()
         .any(|held| held.plugin == listener.plugin)
   {
      plugin_links::clear_toolbox(&listener.plugin);
   }
}

/// Lists the plugins anew for [`JS_SEEN`] and tells the listeners what changed
/// since the last round: call it whenever the plugin list or a switch may have
/// changed.
pub fn plugins_changed() {
   submit(Box::new(announce));
}

fn listening() -> bool {
   any(Surface::PluginStore, TOGGLED) || any(Surface::PluginStore, CHANGED)
}

/// Compares the plugins now with the last round and fires the events. Runs
/// on the worker.
fn announce() {
   let plugins = all_blocking();
   if !listening() {
      return;
   }
   let now = switches_of(&plugins);
   let before = lock(&SWITCHES).replace(now.clone());
   let (toggled, changed) = before.map_or_else(
      || (Vec::new(), true),
      |before| switch_changes(&before, &now),
   );
   for (plugin, enabled) in toggled {
      emit(
         Surface::PluginStore,
         TOGGLED,
         &json!({ "plugin": plugin, "enabled": enabled }).to_string(),
      );
   }
   if changed {
      emit(Surface::PluginStore, CHANGED, "{}");
   }
}

fn switches_of(plugins: &[PluginInfo]) -> BTreeMap<String, bool> {
   plugins
      .iter()
      .map(|plugin| (plugin.name.clone(), plugin.state.is_on()))
      .collect()
}

/// The switches that flipped between `before` and `now`, and whether
/// anything (a switch, a plugin added or removed) changed at all.
fn switch_changes(
   before: &BTreeMap<String, bool>,
   now: &BTreeMap<String, bool>,
) -> (Vec<(String, bool)>, bool) {
   let toggled = now
      .iter()
      .filter(|(name, on)| before.get(*name).is_some_and(|was| was != *on))
      .map(|(name, on)| (name.clone(), *on))
      .collect::<Vec<_>>();
   let changed = !toggled.is_empty() || before.keys().ne(now.keys());
   (toggled, changed)
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

/// Queues `job` on the worker, starting it if needed. Jobs run in order.
pub fn submit(job: Job) {
   let mut worker = lock(&WORKER);
   let job = match worker.as_ref() {
      Some(sender) => {
         match sender.send(job) {
            Ok(()) => return,
            Err(mpsc::SendError(job)) => job,
         }
      },
      None => job,
   };
   let (sender, receiver) = mpsc::channel::<Job>();
   let spawned = std::thread::Builder::new()
      .name("plugin-store".to_owned())
      .spawn(move || {
         for job in receiver {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
               log::error!("plugin-store: a job panicked");
            }
         }
      });
   if let Err(err) = spawned {
      log::error!("plugin-store: could not start the worker: {err}");
      return;
   }
   if sender.send(job).is_ok() {
      *worker = Some(sender);
   }
}

/// Runs `job` on the worker. A wasm caller waits for its answer (`wait`
/// false skips that, for a change to the caller itself, whose session the
/// change may stop); a JS caller, which holds the engine the job may need,
/// gets `null` at once.
fn run<F>(caller: &Caller, wait: bool, job: F) -> Result<Value, SurfaceError>
where
   F: FnOnce() -> Result<Value, SurfaceError> + Send + 'static,
{
   if !(caller.wasm && wait) {
      submit(Box::new(move || {
         if let Err(err) = job() {
            log::warn!("plugin-store: a queued change failed: {err:?}");
         }
         announce();
      }));
      return Ok(Value::Null);
   }
   let (sender, receiver) = mpsc::sync_channel(1);
   submit(Box::new(move || {
      let _ = sender.send(job());
      announce();
   }));
   receiver.recv_timeout(JOB_WAIT).unwrap_or_else(|_| {
      log::warn!(
         "plugin-store: a change for {} is still running",
         caller.name
      );
      Ok(Value::Null)
   })
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

/// The engine, waiting up to [`LOCK_WAIT`] for it.
fn engine_within(wait: Duration) -> Option<MutexGuard<'static, phoenix_runtime::js::Engine>> {
   let deadline = Instant::now() + wait;
   loop {
      if let Some(engine) = phoenix_runtime::try_engine() {
         return Some(engine);
      }
      if Instant::now() >= deadline {
         return None;
      }
      std::thread::sleep(Duration::from_millis(2));
   }
}

fn with_wasm(mut js: Vec<PluginInfo>) -> Vec<PluginInfo> {
   if let Some(host) = phoenix_runtime::wasm::host() {
      js.extend(host.plugins());
   }
   js.sort_by(|left, right| left.name.cmp(&right.name));
   js
}

fn remember_js(js: &[PluginInfo]) {
   lock(&JS_SEEN).clone_from(&js.to_vec());
}

/// Every plugin, for `caller`: a JS caller gets the JS plugins as last seen.
fn installed(caller: &Caller) -> Result<Vec<PluginInfo>, SurfaceError> {
   let plugins = if caller.wasm {
      engine_within(LOCK_WAIT)
   } else {
      phoenix_runtime::try_engine()
   }
   .map(|engine| engine.plugins());
   let js = match plugins {
      Some(js) => {
         remember_js(&js);
         js
      },
      None if !caller.wasm => lock(&JS_SEEN).clone(),
      None => {
         log::warn!(
            "plugin-store: the JS runtime stayed busy, {} gets no list",
            caller.name
         );
         return Err(SurfaceError::Failed);
      },
   };
   Ok(with_wasm(js))
}

/// Every plugin, waiting for the engine. Only on the worker.
fn all_blocking() -> Vec<PluginInfo> {
   let js = phoenix_runtime::engine().map_or_else(Vec::new, |engine| engine.plugins());
   remember_js(&js);
   with_wasm(js)
}

fn kind(plugin: &PluginInfo) -> &'static str {
   if phoenix_runtime::runs_wasm(&plugin.name) {
      "wasm"
   } else if plugin.header.from_equicord() {
      "equicord"
   } else {
      "js"
   }
}

const fn state_name(state: &PluginState) -> &'static str {
   match state {
      PluginState::Unsupported { .. } => "unsupported",
      PluginState::Off => "off",
      PluginState::On => "on",
      PluginState::Failed(_) => "failed",
   }
}

fn describe(plugin: &PluginInfo) -> Value {
   json!({
      "name": plugin.name,
      "title": plugin.shown(),
      "enabled": plugin.state.is_on(),
      "kind": kind(plugin),
      "state": state_name(&plugin.state),
      "error": plugin.state.error(),
      "description": plugin.header.description,
      "version": plugin.header.version,
      "author": plugin.header.author,
      "restart": plugin.header.restart,
      "has_settings": plugin.settings.iter().any(|setting| chosen_of(&setting.control).is_some()),
   })
}

fn list(caller: &Caller) -> Result<Value, SurfaceError> {
   Ok(Value::Array(
      installed(caller)?.iter().map(describe).collect(),
   ))
}

/// The plugin `args.plugin` names, matched by name, then by shown name.
fn named<'a>(plugins: &'a [PluginInfo], name: &str) -> Option<&'a PluginInfo> {
   plugins
      .iter()
      .find(|plugin| plugin.name == name)
      .or_else(|| {
         plugins.iter().find(|plugin| {
            plugin.name.eq_ignore_ascii_case(name) || plugin.shown().eq_ignore_ascii_case(name)
         })
      })
}

fn text_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, SurfaceError> {
   args
      .get(key)
      .and_then(Value::as_str)
      .filter(|text| !text.trim().is_empty())
      .ok_or(SurfaceError::Invalid)
}

fn bool_arg(args: &Value, key: &str) -> Result<bool, SurfaceError> {
   args
      .get(key)
      .and_then(Value::as_bool)
      .ok_or(SurfaceError::Invalid)
}

fn parse_args(args: &str) -> Result<Value, SurfaceError> {
   if args.trim().is_empty() {
      return Ok(Value::Null);
   }
   serde_json::from_str(args).map_err(|_| SurfaceError::Invalid)
}

// ---------------------------------------------------------------------------
// Settings values
// ---------------------------------------------------------------------------

/// What `control` holds now as a stored value, `None` for buttons and
/// notices, which hold nothing.
fn chosen_of(control: &Control) -> Option<Chosen> {
   match control {
      Control::Switch(on) => Some(Chosen::Switch(*on)),
      Control::Text(text) | Control::Secret(text) | Control::Color(text) => {
         Some(Chosen::Text(text.clone()))
      },
      Control::Select { chosen, .. } => Some(Chosen::Text(chosen.clone())),
      Control::Multi { chosen, .. } => Some(Chosen::List(chosen.clone())),
      Control::Number(number) | Control::Slider { value: number, .. } => {
         Some(Chosen::Number(*number))
      },
      Control::Shortcut { keys, .. } => Some(Chosen::Text(keys.clone())),
      Control::Button | Control::Notice { .. } => None,
   }
}

fn chosen_json(chosen: &Chosen) -> Value {
   serde_json::to_value(chosen).unwrap_or(Value::Null)
}

/// `value` as `control` takes it, `None` when it is the wrong type or not
/// one of the control's options.
fn coerce(control: &Control, value: &Value) -> Option<Chosen> {
   match control {
      Control::Switch(_) => value.as_bool().map(Chosen::Switch),
      Control::Number(_) => value.as_f64().filter(|n| n.is_finite()).map(Chosen::Number),
      Control::Slider { .. } => control.accept(Chosen::Number(value.as_f64()?)),
      Control::Color(_) => control.accept(Chosen::Text(value.as_str()?.to_owned())),
      Control::Text(_) | Control::Secret(_) => {
         value.as_str().map(|text| Chosen::Text(text.to_owned()))
      },
      Control::Select { options, .. } => {
         let text = value.as_str()?;
         options
            .iter()
            .any(|choice| choice.value == text)
            .then(|| Chosen::Text(text.to_owned()))
      },
      Control::Multi { options, .. } => {
         let picked = value
            .as_array()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
         // Kept in the plugin's own order, like the settings page keeps it.
         let ordered = options
            .iter()
            .filter(|choice| picked.contains(&choice.value))
            .map(|choice| choice.value.clone())
            .collect::<Vec<_>>();
         (ordered.len() == picked.iter().collect::<BTreeSet<_>>().len())
            .then_some(Chosen::List(ordered))
      },
      Control::Shortcut { .. } => {
         ShortcutSpec::parse(value.as_str()?).map(|keys| Chosen::Text(keys.label()))
      },
      Control::Button | Control::Notice { .. } => None,
   }
}

/// `plugin`'s settings as `{key: value}`.
fn settings_json(plugin: &PluginInfo) -> Map<String, Value> {
   plugin
      .settings
      .iter()
      .filter_map(|setting| {
         chosen_of(&setting.control).map(|chosen| (setting.key.clone(), chosen_json(&chosen)))
      })
      .collect()
}

/// The settings of `values` that `plugin` takes and that differ from what
/// it holds now, and the keys it does not take.
fn settings_changes(
   plugin: &PluginInfo,
   values: &Map<String, Value>,
) -> (Vec<(String, Chosen)>, Vec<String>) {
   let mut changes = Vec::new();
   let mut skipped = Vec::new();
   for (key, value) in values {
      let setting = plugin.settings.iter().find(|setting| setting.key == *key);
      match setting.and_then(|setting| Some((setting, coerce(&setting.control, value)?))) {
         Some((setting, chosen)) => {
            if chosen_of(&setting.control).as_ref() != Some(&chosen) {
               changes.push((key.clone(), chosen));
            }
         },
         None => skipped.push(key.clone()),
      }
   }
   (changes, skipped)
}

fn get_settings(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?;
   let plugins = installed(caller)?;
   let plugin = named(&plugins, name).ok_or(SurfaceError::Invalid)?;
   Ok(Value::Object(settings_json(plugin)))
}

fn set_settings(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?.to_owned();
   let values = args
      .get("settings")
      .and_then(Value::as_object)
      .ok_or(SurfaceError::Invalid)?
      .clone();
   run(caller, true, move || {
      let plugins = all_blocking();
      let plugin = named(&plugins, &name).ok_or(SurfaceError::Invalid)?;
      let (changes, skipped) = settings_changes(plugin, &values);
      if !skipped.is_empty() {
         log::info!("plugin-store: {} does not take {skipped:?}", plugin.name);
      }
      let applied = changes
         .iter()
         .map(|(key, _)| key.clone())
         .collect::<Vec<_>>();
      for (key, chosen) in changes {
         phoenix_runtime::set_setting(&plugin.name, &key, chosen);
      }
      phoenix_runtime::refresh_settings();
      Ok(json!({ "applied": applied, "skipped": skipped }))
   })
}

/// Turns `plugin` on or off the way its settings switch does: an Equicord
/// build is watched through its start and turned off again if it fails.
fn switch(plugin: &PluginInfo, on: bool) -> Result<(), SurfaceError> {
   if !plugin.state.supported() {
      return Err(SurfaceError::NotOnThisPlatform);
   }
   if plugin.state.is_on() == on {
      return Ok(());
   }
   if plugin.header.from_equicord() {
      phoenix_runtime::equicord::set_enabled(&plugin.name, on).map_err(|err| {
         log::warn!("plugin-store: {}: {err:?}", plugin.name);
         SurfaceError::Failed
      })
   } else {
      phoenix_runtime::set_enabled(&plugin.name, on);
      Ok(())
   }
}

fn set_enabled(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?.to_owned();
   let on = bool_arg(args, "enabled")?;
   let wait = name != caller.name;
   run(caller, wait, move || {
      let plugins = all_blocking();
      let plugin = named(&plugins, &name).ok_or(SurfaceError::Invalid)?;
      switch(plugin, on)?;
      phoenix_runtime::refresh_settings();
      Ok(Value::Null)
   })
}

fn uninstall(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?.to_owned();
   if name == caller.name {
      return Err(SurfaceError::Refused);
   }
   run(caller, true, move || {
      phoenix_runtime::uninstall(&name).map_err(|err| {
         log::warn!("plugin-store: uninstall {name}: {err}");
         SurfaceError::Failed
      })?;
      phoenix_runtime::refresh_settings();
      Ok(Value::Null)
   })
}

fn open_settings(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?.to_owned();
   run(caller, true, move || {
      let plugins = all_blocking();
      let plugin = named(&plugins, &name).ok_or(SurfaceError::Invalid)?;
      if open_from_store(&plugin.name) {
         Ok(Value::Null)
      } else {
         Err(SurfaceError::Failed)
      }
   })
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

fn store_dir() -> Option<PathBuf> {
   phoenix_runtime::state().map(|state| state.home.join("plugin-store"))
}

pub fn store_file(name: &str) -> Result<PathBuf, SurfaceError> {
   store_dir()
      .map(|dir| dir.join(name))
      .ok_or(SurfaceError::Failed)
}

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
   let bytes = std::fs::read(path).ok()?;
   match serde_json::from_slice(&bytes) {
      Ok(value) => Some(value),
      Err(err) => {
         log::warn!("plugin-store: {}: {err}", path.display());
         None
      },
   }
}

/// Writes `value` to `path` through a temporary file, so a crash never
/// leaves half a file.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), SurfaceError> {
   let write = || -> std::io::Result<()> {
      if let Some(dir) = path.parent() {
         std::fs::create_dir_all(dir)?;
      }
      let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
      let temp = path.with_extension("json.tmp");
      std::fs::write(&temp, bytes)?;
      std::fs::rename(&temp, path)
   };
   write().map_err(|err| {
      log::error!("plugin-store: {}: {err}", path.display());
      SurfaceError::Failed
   })
}

// ---------------------------------------------------------------------------
// Presets
// ---------------------------------------------------------------------------

const PRESETS_FILE: &str = "presets.json";

/// Which plugins are on, with their settings, under a name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Preset {
   name:     String,
   /// The plugins that are on; every other plugin the preset manages is
   /// turned off.
   #[serde(default)]
   plugins:  Vec<String>,
   #[serde(default)]
   settings: BTreeMap<String, BTreeMap<String, Chosen>>,
   /// Seconds since 1970.
   #[serde(default)]
   created:  u64,
}

/// The saved presets, none before the first. An unreadable file is an error,
/// so no save writes over the presets still in it.
fn load_presets() -> Result<Vec<Preset>, SurfaceError> {
   presets_at(&store_file(PRESETS_FILE)?)
}

fn presets_at(path: &Path) -> Result<Vec<Preset>, SurfaceError> {
   match path.try_exists() {
      Ok(false) => Ok(Vec::new()),
      Ok(true) => read_json(path).ok_or(SurfaceError::Failed),
      Err(err) => {
         log::warn!("plugin-store: {}: {err}", path.display());
         Err(SurfaceError::Failed)
      },
   }
}

/// How many presets `file` holds, or `None` when it can't be read as them.
#[cfg(test)]
pub fn presets_in(file: &Value) -> Option<usize> {
   serde_json::from_value::<Vec<Preset>>(file.clone())
      .ok()
      .map(|presets| presets.len())
}

fn store_presets(presets: &[Preset]) -> Result<(), SurfaceError> {
   write_json(&store_file(PRESETS_FILE)?, &presets)
}

/// A preset name: 1 to 80 characters, no control characters, trimmed.
fn preset_name(name: &str) -> Result<String, SurfaceError> {
   let name = name.trim();
   if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
      return Err(SurfaceError::Invalid);
   }
   Ok(name.to_owned())
}

fn now_secs() -> u64 {
   SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |since| since.as_secs())
}

fn preset_json(preset: &Preset) -> Value {
   json!({
      "name": preset.name,
      "plugins": preset.plugins,
      "settings": preset.settings,
      "created": preset.created,
   })
}

fn presets() -> Result<Value, SurfaceError> {
   let _files = lock(&FILES);
   Ok(Value::Array(
      load_presets()?.iter().map(preset_json).collect(),
   ))
}

/// The plugins on now and their settings, as preset `name`.
fn capture(name: String, plugins: &[PluginInfo]) -> Preset {
   Preset {
      name,
      plugins: plugins
         .iter()
         .filter(|plugin| plugin.state.is_on())
         .map(|plugin| plugin.name.clone())
         .collect(),
      settings: plugins
         .iter()
         .map(|plugin| {
            let values = plugin
               .settings
               .iter()
               .filter_map(|setting| Some((setting.key.clone(), chosen_of(&setting.control)?)))
               .collect::<BTreeMap<_, _>>();
            (plugin.name.clone(), values)
         })
         .filter(|(_, values)| !values.is_empty())
         .collect(),
      created: now_secs(),
   }
}

/// A preset from `args.plugins` / `args.settings`, for one shared from
/// elsewhere.
fn given(name: String, args: &Value) -> Result<Option<Preset>, SurfaceError> {
   let Some(plugins) = args.get("plugins") else {
      return Ok(None);
   };
   let plugins =
      serde_json::from_value::<Vec<String>>(plugins.clone()).map_err(|_| SurfaceError::Invalid)?;
   let settings = match args.get("settings") {
      None | Some(Value::Null) => BTreeMap::new(),
      Some(settings) => {
         serde_json::from_value::<BTreeMap<String, BTreeMap<String, Chosen>>>(settings.clone())
            .map_err(|_| SurfaceError::Invalid)?
      },
   };
   Ok(Some(Preset {
      name,
      plugins,
      settings,
      created: now_secs(),
   }))
}

/// Puts `preset` in `presets`, replacing one of the same name.
fn keep_preset(presets: &mut Vec<Preset>, preset: Preset) -> Result<(), SurfaceError> {
   if let Some(old) = presets
      .iter_mut()
      .find(|old| old.name.eq_ignore_ascii_case(&preset.name))
   {
      *old = preset;
      return Ok(());
   }
   if presets.len() >= MAX_PRESETS {
      return Err(SurfaceError::Refused);
   }
   presets.push(preset);
   Ok(())
}

/// Keeps every one of `new` it can, and says why when one couldn't be.
fn keep_presets(presets: &mut Vec<Preset>, new: &[Preset]) -> Result<(), SurfaceError> {
   let mut kept = Ok(());
   for preset in new {
      let one = preset_name(&preset.name).and_then(|_| keep_preset(presets, preset.clone()));
      kept = kept.and(one);
   }
   kept
}

fn save_preset(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = preset_name(text_arg(args, "name")?)?;
   if let Some(preset) = given(name.clone(), args)? {
      let _files = lock(&FILES);
      let mut presets = load_presets()?;
      keep_preset(&mut presets, preset)?;
      store_presets(&presets)?;
      return Ok(Value::Null);
   }
   run(caller, true, move || {
      let preset = capture(name, &all_blocking());
      let _files = lock(&FILES);
      let mut presets = load_presets()?;
      keep_preset(&mut presets, preset)?;
      store_presets(&presets)?;
      Ok(Value::Null)
   })
}

fn find_preset(name: &str) -> Result<Preset, SurfaceError> {
   let _files = lock(&FILES);
   load_presets()?
      .into_iter()
      .find(|preset| preset.name.eq_ignore_ascii_case(name.trim()))
      .ok_or(SurfaceError::Invalid)
}

/// What applying a preset does.
#[derive(Debug, Default, PartialEq)]
struct Plan {
   turn_on:  Vec<String>,
   turn_off: Vec<String>,
   /// Per plugin, the settings that change.
   settings: BTreeMap<String, Vec<(String, Chosen)>>,
   /// Plugins the preset has on that are not installed.
   missing:  Vec<String>,
}

impl Plan {
   fn to_json(&self) -> Value {
      json!({
         "turn_on": self.turn_on,
         "turn_off": self.turn_off,
         "settings": self
            .settings
            .iter()
            .map(|(plugin, changes)| {
               (
                  plugin.clone(),
                  Value::from(changes.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>()),
               )
            })
            .collect::<Map<_, _>>(),
         "missing": self.missing,
      })
   }
}

/// What `preset` changes on `plugins`. `keep` (the plugin asking) is never
/// switched, nor is a plugin this platform cannot run.
fn plan(preset: &Preset, plugins: &[PluginInfo], keep: &str) -> Plan {
   let wanted = preset.plugins.iter().collect::<BTreeSet<_>>();
   let managed = |plugin: &&PluginInfo| plugin.name != keep && plugin.state.supported();
   let mut plan = Plan {
      turn_on: plugins
         .iter()
         .filter(managed)
         .filter(|plugin| wanted.contains(&plugin.name) && !plugin.state.is_on())
         .map(|plugin| plugin.name.clone())
         .collect(),
      turn_off: plugins
         .iter()
         .filter(managed)
         .filter(|plugin| !wanted.contains(&plugin.name) && plugin.state.is_on())
         .map(|plugin| plugin.name.clone())
         .collect(),
      missing: wanted
         .iter()
         .filter(|name| !plugins.iter().any(|plugin| plugin.name == ***name))
         .map(|name| (*name).clone())
         .collect(),
      ..Plan::default()
   };
   for (name, values) in &preset.settings {
      let Some(plugin) = plugins.iter().find(|plugin| plugin.name == *name) else {
         continue;
      };
      let values = values
         .iter()
         .map(|(key, chosen)| (key.clone(), chosen_json(chosen)))
         .collect::<Map<_, _>>();
      let (changes, _) = settings_changes(plugin, &values);
      if !changes.is_empty() {
         plan.settings.insert(name.clone(), changes);
      }
   }
   plan
}

/// Runs `plan`: settings first, so plugins start with them, then the
/// switches. What failed to switch is logged and left as it was.
fn carry_out(plan: &Plan, plugins: &[PluginInfo]) {
   for (plugin, changes) in &plan.settings {
      for (key, chosen) in changes {
         phoenix_runtime::set_setting(plugin, key, chosen.clone());
      }
   }
   for (names, on) in [(&plan.turn_off, false), (&plan.turn_on, true)] {
      for name in names {
         if let Some(plugin) = plugins.iter().find(|plugin| plugin.name == *name)
            && let Err(err) = switch(plugin, on)
         {
            log::warn!("plugin-store: turning {name} {on}: {err:?}");
         }
      }
   }
   phoenix_runtime::refresh_settings();
}

fn plan_preset(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let preset = find_preset(text_arg(args, "name")?)?;
   Ok(plan(&preset, &installed(caller)?, &caller.name).to_json())
}

fn apply_preset(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let preset = find_preset(text_arg(args, "name")?)?;
   let keep = caller.name.clone();
   run(caller, true, move || {
      let plugins = all_blocking();
      let plan = plan(&preset, &plugins, &keep);
      carry_out(&plan, &plugins);
      Ok(plan.to_json())
   })
}

fn rename_preset(args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "name")?;
   let to = preset_name(text_arg(args, "to")?)?;
   let _files = lock(&FILES);
   let mut presets = load_presets()?;
   if presets.iter().any(|preset| {
      preset.name.eq_ignore_ascii_case(&to) && !preset.name.eq_ignore_ascii_case(name.trim())
   }) {
      return Err(SurfaceError::Invalid);
   }
   let preset = presets
      .iter_mut()
      .find(|preset| preset.name.eq_ignore_ascii_case(name.trim()))
      .ok_or(SurfaceError::Invalid)?;
   preset.name = to;
   store_presets(&presets)?;
   Ok(Value::Null)
}

fn delete_preset(args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "name")?;
   let _files = lock(&FILES);
   let mut presets = load_presets()?;
   let before = presets.len();
   presets.retain(|preset| !preset.name.eq_ignore_ascii_case(name.trim()));
   if presets.len() == before {
      return Err(SurfaceError::Invalid);
   }
   store_presets(&presets)?;
   Ok(Value::Null)
}

// ---------------------------------------------------------------------------
// Backups
// ---------------------------------------------------------------------------

/// The backup `export-settings` writes: every plugin's switch and settings,
/// the theme that is on, and the presets.
fn backup(plugins: &[PluginInfo], theme: Option<&str>, presets: &[Preset]) -> Value {
   let entries = plugins
      .iter()
      .map(|plugin| {
         (
            plugin.name.clone(),
            json!({
               "enabled": plugin.state.is_on(),
               "settings": settings_json(plugin),
            }),
         )
      })
      .collect::<Map<_, _>>();
   json!({
      "format": FORMAT,
      "version": FORMAT_VERSION,
      "plugins": entries,
      "theme": theme,
      "presets": presets,
   })
}

fn export_settings(caller: &Caller) -> Result<Value, SurfaceError> {
   let plugins = installed(caller)?;
   let presets = {
      let _files = lock(&FILES);
      load_presets()?
   };
   let backup = backup(&plugins, crate::looks::active_file().as_deref(), &presets);
   let text = serde_json::to_string_pretty(&backup).map_err(|_| SurfaceError::Failed)?;
   Ok(json!({ "json": text }))
}

/// What a backup restores.
#[derive(Debug, Default, PartialEq)]
struct Restore {
   /// Per plugin as the backup names it: its switch, if given, and settings.
   plugins: Vec<(String, Option<bool>, Map<String, Value>)>,
   /// `Some(None)` turns the theme off.
   #[expect(clippy::option_option, reason = "None keeps the theme, Some(None) turns it off")]
   theme:   Option<Option<String>>,
   presets: Vec<Preset>,
}

/// Reads a backup: this surface's own export, or an Equicord / Vencord
/// settings backup (`{settings: {plugins: {Name: {enabled, ...}}}}`, or its
/// bare `{plugins: ...}`), whose plugin names are their shown names.
fn read_backup(text: &str) -> Result<Restore, SurfaceError> {
   if text.len() > MAX_IMPORT {
      return Err(SurfaceError::Invalid);
   }
   let root = serde_json::from_str::<Value>(text).map_err(|_| SurfaceError::Invalid)?;
   let ours = root.get("format").and_then(Value::as_str) == Some(FORMAT);
   let entries = if ours {
      root.get("plugins")
   } else {
      root
         .get("settings")
         .and_then(|settings| settings.get("plugins"))
         .or_else(|| root.get("plugins"))
   }
   .and_then(Value::as_object)
   .ok_or(SurfaceError::Invalid)?;
   let mut restore = Restore::default();
   for (name, entry) in entries {
      let Some(entry) = entry.as_object() else {
         continue;
      };
      let enabled = entry.get("enabled").and_then(Value::as_bool);
      let settings = if ours {
         entry
            .get("settings")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
      } else {
         entry
            .iter()
            .filter(|(key, _)| *key != "enabled")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
      };
      restore.plugins.push((name.clone(), enabled, settings));
   }
   if ours {
      restore.theme = match root.get("theme") {
         Some(Value::String(file)) => Some(Some(file.clone())),
         Some(Value::Null) => Some(None),
         _ => None,
      };
      if let Some(presets) = root.get("presets") {
         restore.presets =
            serde_json::from_value(presets.clone()).map_err(|_| SurfaceError::Invalid)?;
      }
   }
   Ok(restore)
}

/// Restores `restore` on `plugins`, never switching `keep`. Answers the
/// plugins it touched, the names it found no plugin for, and whether the
/// presets couldn't be saved.
fn restore_backup(restore: &Restore, plugins: &[PluginInfo], keep: &str) -> Value {
   let mut touched = Vec::new();
   let mut missing = Vec::new();
   let mut switches = Vec::new();
   for (name, enabled, settings) in &restore.plugins {
      let Some(plugin) = named(plugins, name) else {
         missing.push(name.clone());
         continue;
      };
      let (changes, _) = settings_changes(plugin, settings);
      for (key, chosen) in changes {
         phoenix_runtime::set_setting(&plugin.name, &key, chosen);
      }
      if let Some(on) = enabled
         && plugin.name != keep
         && plugin.state.supported()
         && plugin.state.is_on() != *on
      {
         switches.push((plugin, *on));
      }
      touched.push(plugin.name.clone());
   }
   for (plugin, on) in switches {
      if let Err(err) = switch(plugin, on) {
         log::warn!("plugin-store: restoring {}: {err:?}", plugin.name);
      }
   }
   match &restore.theme {
      Some(Some(file)) => {
         let exists = crate::gpui_theme::list(&crate::looks::themes_dir())
            .iter()
            .any(|theme| theme.file == *file);
         if exists {
            if let Err(err) = crate::looks::apply_file(crate::looks::Owner::Settings, file) {
               log::warn!("plugin-store: restoring theme {file}: {err}");
            }
         } else {
            missing.push(file.clone());
         }
      },
      Some(None) => crate::looks::clear_theme(),
      None => {},
   }
   let mut presets_failed = false;
   if !restore.presets.is_empty() {
      let _files = lock(&FILES);
      let stored = load_presets().and_then(|mut presets| {
         let kept = keep_presets(&mut presets, &restore.presets);
         store_presets(&presets).and(kept)
      });
      if let Err(err) = stored {
         log::warn!("plugin-store: restoring the presets: {err:?}");
         presets_failed = true;
      }
   }
   phoenix_runtime::refresh_settings();
   crate::settings::refresh();
   json!({ "plugins": touched, "missing": missing, "presetsFailed": presets_failed })
}

fn import_settings(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let restore = read_backup(text_arg(args, "json")?)?;
   let keep = caller.name.clone();
   run(caller, true, move || {
      Ok(restore_backup(&restore, &all_blocking(), &keep))
   })
}

// ---------------------------------------------------------------------------
// Installs and repositories
// ---------------------------------------------------------------------------

fn install_url(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let url = text_arg(args, "url")?.trim().to_owned();
   if phoenix_runtime::repos::is_repository_page(&url) {
      return add_repository(caller, &json!({ "url": url }));
   }
   let link = phoenix_runtime::installer::parse(&url).map_err(|err| {
      log::info!("plugin-store: install {url}: {err}");
      SurfaceError::Invalid
   })?;
   let known = match link {
      phoenix_runtime::installer::Link::File { name, .. } => Some(name),
      phoenix_runtime::installer::Link::Gist { .. } => None,
   };
   if known.as_deref() == Some(caller.name.as_str()) {
      return Err(SurfaceError::Refused);
   }
   let answer = run(caller, true, move || {
      match phoenix_runtime::install(&url) {
         Ok(installed) => {
            log::info!("plugin-store: {installed}");
            phoenix_runtime::toast(&installed.to_string());
            phoenix_runtime::refresh_settings();
            Ok(json!({ "plugin": installed.name }))
         },
         Err(err) => {
            log::warn!("plugin-store: install {url}: {err}");
            phoenix_runtime::toast(&format!("Install failed: {err}"));
            Err(SurfaceError::Failed)
         },
      }
   })?;
   Ok(if answer.is_null() {
      json!({ "plugin": known })
   } else {
      answer
   })
}

fn repositories() -> Value {
   Value::Array(
      phoenix_runtime::repos::list()
         .into_iter()
         .map(|repo| {
            json!({
               "label": phoenix_runtime::repos::label(&repo.url),
               "url": repo.url,
            })
         })
         .collect(),
   )
}

fn add_repository(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let input = text_arg(args, "url")?.trim().to_owned();
   let url = phoenix_runtime::repos::index_url(&input).map_err(|_| SurfaceError::Invalid)?;
   let answer = run(caller, true, move || {
      match phoenix_runtime::repos::add(&input) {
         Ok(url) => {
            let label = phoenix_runtime::repos::label(&url);
            phoenix_runtime::toast(&format!("Added repository {label}"));
            Ok(json!({ "repository": url }))
         },
         Err(err) => {
            log::warn!("plugin-store: add repository {input}: {err}");
            phoenix_runtime::toast(&format!("Could not add repository: {err}"));
            Err(SurfaceError::Failed)
         },
      }
   })?;
   Ok(if answer.is_null() {
      json!({ "repository": url })
   } else {
      answer
   })
}

fn remove_repository(args: &Value) -> Result<Value, SurfaceError> {
   let input = text_arg(args, "url")?;
   let url = phoenix_runtime::repos::index_url(input).map_err(|_| SurfaceError::Invalid)?;
   phoenix_runtime::repos::remove(&url).map_err(|err| {
      log::warn!("plugin-store: remove repository {url}: {err}");
      SurfaceError::Failed
   })?;
   Ok(Value::Null)
}

// ---------------------------------------------------------------------------
// New plugins
// ---------------------------------------------------------------------------

const KNOWN_FILE: &str = "known.json";

/// Each plugin seen and the setting keys it had.
type Known = BTreeMap<String, BTreeSet<String>>;

fn known_of(plugins: &[PluginInfo]) -> Known {
   plugins
      .iter()
      .map(|plugin| {
         let keys = plugin
            .settings
            .iter()
            .filter(|setting| chosen_of(&setting.control).is_some())
            .map(|setting| setting.key.clone())
            .collect();
         (plugin.name.clone(), keys)
      })
      .collect()
}

/// What was seen before, seeded with `current` the first time, so a fresh
/// install has nothing new.
fn known_or_seed(current: &Known) -> Result<Known, SurfaceError> {
   let path = store_file(KNOWN_FILE)?;
   if let Some(known) = read_json::<Known>(&path) {
      return Ok(known);
   }
   write_json(&path, current)?;
   Ok(current.clone())
}

/// The plugins in `current` that `known` lacks.
fn unseen_plugins(current: &Known, known: &Known) -> Vec<String> {
   current
      .keys()
      .filter(|name| !known.contains_key(*name))
      .cloned()
      .collect()
}

/// The settings of already known plugins in `current` that `known` lacks.
fn unseen_settings(current: &Known, known: &Known) -> BTreeMap<String, Vec<String>> {
   current
      .iter()
      .filter_map(|(name, keys)| {
         let seen = known.get(name)?;
         let new = keys.difference(seen).cloned().collect::<Vec<_>>();
         (!new.is_empty()).then(|| (name.clone(), new))
      })
      .collect()
}

fn new_plugins(caller: &Caller) -> Result<Value, SurfaceError> {
   let current = known_of(&installed(caller)?);
   let _files = lock(&FILES);
   let known = known_or_seed(&current)?;
   Ok(json!(unseen_plugins(&current, &known)))
}

fn new_settings(caller: &Caller) -> Result<Value, SurfaceError> {
   let current = known_of(&installed(caller)?);
   let _files = lock(&FILES);
   let known = known_or_seed(&current)?;
   Ok(json!(unseen_settings(&current, &known)))
}

/// Marks every plugin and setting there is now as seen, keeping what was
/// seen of plugins since removed.
fn mark_known(caller: &Caller) -> Result<Value, SurfaceError> {
   let current = known_of(&installed(caller)?);
   let _files = lock(&FILES);
   let path = store_file(KNOWN_FILE)?;
   let mut known = read_json::<Known>(&path).unwrap_or_default();
   for (name, keys) in current {
      known.entry(name).or_default().extend(keys);
   }
   write_json(&path, &known)?;
   Ok(Value::Null)
}

// ---------------------------------------------------------------------------
// Updates and themes
// ---------------------------------------------------------------------------

fn whats_new() -> Value {
   let found = phoenix_runtime::update::found();
   json!({
      "version": phoenix_runtime::update::VERSION,
      "loader": found.as_ref().and_then(|update| update.loader.clone()),
      "plugins": found.map_or_default(|update| update.plugins),
      "busy": phoenix_runtime::update::busy(),
      "status": phoenix_runtime::update::status(),
      "failure": phoenix_runtime::update::last_failure(),
      "changelog": phoenix_runtime::update::changelog(),
   })
}

fn themes() -> Value {
   let active = crate::looks::active_file();
   let links = crate::theme_links::files(&crate::looks::themes_dir());
   Value::Array(
      crate::gpui_theme::list(&crate::looks::themes_dir())
         .into_iter()
         .map(|theme| {
            json!({
               "enabled": active.as_deref() == Some(theme.file.as_str()),
               "name": theme.file,
               "title": theme.name,
               "description": theme.description,
               "author": theme.author,
               "has_settings": theme.settings,
               "online": links.contains(&theme.file),
            })
         })
         .collect(),
   )
}

/// Turns theme file `name` on (replacing the one showing) or off, as the
/// Themes tab's switch does. Applying writes `themes.json`, so it runs on
/// the worker.
fn set_theme(args: &Value) -> Result<Value, SurfaceError> {
   let file = text_arg(args, "name")?.to_owned();
   let on = bool_arg(args, "enabled")?;
   if !crate::gpui_theme::list(&crate::looks::themes_dir())
      .iter()
      .any(|theme| theme.file == file)
   {
      return Err(SurfaceError::Invalid);
   }
   if on && !crate::mana_theme::is_supported() {
      return Err(SurfaceError::NotFoundInThisBuild);
   }
   submit(Box::new(move || {
      if on {
         if let Err(err) = crate::looks::apply_file(crate::looks::Owner::Settings, &file) {
            log::warn!("plugin-store: theme {file}: {err}");
            phoenix_runtime::toast(&err);
         }
      } else if crate::looks::active_file().as_deref() == Some(file.as_str()) {
         crate::looks::clear_theme();
      }
      crate::settings::refresh();
   }));
   Ok(Value::Null)
}

/// `plugin`'s settings as a quick menu draws them, in order: each with its
/// key, title, kind (`switch`, `select`, `multi`, `slider`, `button`, or
/// `other` for the ones a menu leaves out), value and, for selects, the
/// options, or for sliders `min`, `max` and `step`. `restart` marks one that
/// only counts from the next start on.
fn options(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?;
   let plugins = installed(caller)?;
   let plugin = named(&plugins, name).ok_or(SurfaceError::Invalid)?;
   let choices = |options: &[phoenix_runtime::Choice]| {
      options
         .iter()
         .map(|choice| json!({ "value": choice.value, "label": choice.label }))
         .collect::<Vec<_>>()
   };
   Ok(Value::Array(
      plugin
         .settings
         .iter()
         .map(|setting| {
            let mut out = json!({
               "key": setting.key,
               "title": setting.title,
               "restart": crate::settings_pages::look(&plugin.name, &setting.key).restart,
            });
            let (kind, value, options) = match &setting.control {
               Control::Switch(on) => ("switch", Value::Bool(*on), None),
               Control::Select { options, chosen } => {
                  ("select", Value::from(chosen.as_str()), Some(choices(options)))
               },
               Control::Multi { options, chosen } => {
                  ("multi", json!(chosen), Some(choices(options)))
               },
               Control::Button => ("button", Value::Null, None),
               Control::Slider {
                  value,
                  min,
                  max,
                  step,
               } => {
                  out["min"] = json!(min);
                  out["max"] = json!(max);
                  out["step"] = json!(step);
                  ("slider", json!(value), None)
               },
               _ => ("other", Value::Null, None),
            };
            out["kind"] = Value::from(kind);
            out["value"] = value;
            if let Some(options) = options {
               out["options"] = Value::Array(options);
            }
            out
         })
         .collect(),
   ))
}

/// Presses button setting `key` of `plugin`, which must be on, as its
/// settings page does, or with `slot` in its place the button it has there.
fn press_setting(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?;
   let plugins = installed(caller)?;
   let plugin = named(&plugins, name).ok_or(SurfaceError::Invalid)?;
   if !plugin.state.is_on() {
      return Err(SurfaceError::Refused);
   }
   if let Some(slot) = args.get("slot") {
      let slot = serde_json::from_value(slot.clone()).map_err(|_| SurfaceError::Invalid)?;
      return phoenix_runtime::wasm_slot_press(&plugin.name, slot)
         .then_some(Value::Null)
         .ok_or(SurfaceError::Invalid);
   }
   let key = text_arg(args, "key")?;
   if !plugin
      .settings
      .iter()
      .any(|setting| setting.key == key && setting.control == Control::Button)
   {
      return Err(SurfaceError::Invalid);
   }
   let (plugin, key) = (plugin.name.clone(), key.to_owned());
   submit(Box::new(move || phoenix_runtime::press(&plugin, &key)));
   Ok(Value::Null)
}

/// What `args.plugin` shares under `args.key`, and whether that plugin is on.
/// One that isn't installed any more is off and keeps what it shared.
fn shared(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?;
   let key = text_arg(args, "key")?;
   // Often asked while Discord draws or answers, so the JS engine is only
   // waited for when a plugin that isn't a wasm one shares something.
   let mut plugins = with_wasm(Vec::new());
   if !plugins.iter().any(|plugin| plugin.name == name) {
      plugins = if plugin_links::shared(name, key)?.is_null() {
         with_wasm(lock(&JS_SEEN).clone())
      } else {
         installed(caller)?
      };
   }
   let plugin = named(&plugins, name);
   Ok(json!({
      "enabled": plugin.is_some_and(|plugin| plugin.state.is_on()),
      "value": plugin_links::shared(plugin.map_or(name, |plugin| plugin.name.as_str()), key)?,
   }))
}

/// The entries the plugins that are on add to the toolbox.
fn toolbox(caller: &Caller) -> Result<Value, SurfaceError> {
   let plugins = installed(caller)?;
   let on = |name: &str| {
      plugins
         .iter()
         .find(|plugin| plugin.name == name && plugin.state.is_on())
   };
   let mut listed = plugin_links::toolbox(|name| on(name).is_some());
   for entry in listed.as_array_mut().into_iter().flatten() {
      let title = entry["plugin"].as_str().and_then(on).map(PluginInfo::shown);
      entry["title"] = json!(title);
   }
   Ok(listed)
}

/// Args `{plugin, id}`: presses entry `id` that `plugin`, which must be on,
/// added to the toolbox.
fn press_toolbox(caller: &Caller, args: &Value) -> Result<Value, SurfaceError> {
   let name = text_arg(args, "plugin")?;
   let id = text_arg(args, "id")?;
   let plugins = installed(caller)?;
   let plugin = named(&plugins, name).ok_or(SurfaceError::Invalid)?;
   if !plugin.state.is_on() {
      return Err(SurfaceError::Refused);
   }
   plugin_links::press_toolbox(&plugin.name, id)
}

/// Args `{css?: string, enabled?: bool}`: saves quick CSS and whether it is
/// applied. Saving writes `themes.json`, so it runs on the worker.
fn set_quick_css(args: &Value) -> Result<Value, SurfaceError> {
   let css = args.get("css").map(|css| css.as_str().map(str::to_owned));
   let enabled = args.get("enabled").map(Value::as_bool);
   if css.as_ref().is_some_and(Option::is_none) || enabled.is_some_and(|on| on.is_none()) {
      return Err(SurfaceError::Invalid);
   }
   let (css, enabled) = (css.flatten(), enabled.flatten());
   if css.is_none() && enabled.is_none() {
      return Err(SurfaceError::Invalid);
   }
   submit(Box::new(move || {
      let saved = css
         .map_or(Ok(()), |css| crate::mana_theme::set_quick_css(&css))
         .and_then(|()| enabled.map_or(Ok(()), crate::mana_theme::set_quick_css_on));
      if let Err(err) = saved {
         log::warn!("plugin-store: quick CSS: {err}");
         phoenix_runtime::toast(&format!("Couldn't save QuickCSS: {err}"));
      }
      crate::settings::refresh();
   }));
   Ok(Value::Null)
}

#[cfg(test)]
mod tests {
   use phoenix_runtime::{
      Choice,
      Header,
      Setting,
   };

   use super::*;

   #[test]
   fn a_plugin_that_stops_takes_its_toolbox_entries_along() {
      let items = json!({ "items": [{ "id": "open", "label": "Open" }] });
      plugin_links::set_toolbox("store-test-toolbox", &items).unwrap();
      let listed = || plugin_links::toolbox(|plugin| plugin == "store-test-toolbox");
      let mut listener = SurfaceListener {
         id:      phoenix_runtime::next_surface_id(),
         plugin:  "store-test-toolbox".to_owned(),
         area:    Surface::PluginStore,
         kind:    plugin_links::SHARED_CHANGED.to_owned(),
         options: "null".to_owned(),
         owner:   phoenix_runtime::SurfaceOwner::Js,
      };
      unlistened(&listener);
      assert_eq!(listed().as_array().unwrap().len(), 1);
      plugin_links::TOOLBOX_PRESS.clone_into(&mut listener.kind);
      unlistened(&listener);
      assert_eq!(listed(), json!([]));
   }

   fn setting(key: &str, control: Control) -> Setting {
      Setting {
         key: key.to_owned(),
         title: key.to_owned(),
         description: None,
         control,
         multiline: false,
      }
   }

   fn plugin(name: &str, state: PluginState, settings: Vec<Setting>) -> PluginInfo {
      PluginInfo {
         name: name.to_owned(),
         state,
         installed: true,
         header: Header::default(),
         settings,
         permissions: Vec::new(),
      }
   }

   fn choices(values: &[&str]) -> Vec<Choice> {
      values
         .iter()
         .map(|value| {
            Choice {
               value: (*value).to_owned(),
               label: (*value).to_owned(),
            }
         })
         .collect()
   }

   #[test]
   fn an_import_tells_when_a_preset_is_left_out() {
      let named = |name: &str| {
         super::Preset {
            name: name.to_owned(),
            ..super::Preset::default()
         }
      };
      let mut presets = Vec::new();
      assert!(super::keep_presets(&mut presets, &[named("Work"), named("Play")]).is_ok());
      assert!(super::keep_presets(&mut presets, &[named(""), named("Rest")]).is_err());
      assert_eq!(presets, [named("Work"), named("Play"), named("Rest")]);
   }

   #[test]
   fn unreadable_presets_are_an_error_not_none() {
      let dir = std::env::temp_dir().join(format!("cindercord-presets-{}", std::process::id()));
      std::fs::create_dir_all(&dir).unwrap();
      let path = dir.join("presets.json");
      assert_eq!(super::presets_at(&path).unwrap(), Vec::new());
      std::fs::write(&path, "[{").unwrap();
      assert!(super::presets_at(&path).is_err());
      std::fs::write(&path, r#"[{"name":"Work"}]"#).unwrap();
      assert_eq!(super::presets_at(&path).unwrap().len(), 1);
      std::fs::remove_file(&path).unwrap();
      std::fs::remove_dir(&dir).unwrap();
   }

   #[test]
   fn values_take_only_what_the_control_takes() {
      assert_eq!(
         coerce(&Control::Switch(false), &json!(true)),
         Some(Chosen::Switch(true))
      );
      assert_eq!(coerce(&Control::Switch(false), &json!("yes")), None);
      assert_eq!(
         coerce(&Control::Number(1.0), &json!(2.5)),
         Some(Chosen::Number(2.5))
      );
      assert_eq!(coerce(&Control::Number(1.0), &json!("2")), None);
      assert_eq!(
         coerce(&Control::Secret(String::new()), &json!("x")),
         Some(Chosen::Text("x".to_owned()))
      );
      let select = Control::Select {
         options: choices(&["a", "b"]),
         chosen:  "a".to_owned(),
      };
      assert_eq!(
         coerce(&select, &json!("b")),
         Some(Chosen::Text("b".to_owned()))
      );
      assert_eq!(coerce(&select, &json!("c")), None);
      let multi = Control::Multi {
         options: choices(&["a", "b", "c"]),
         chosen:  Vec::new(),
      };
      assert_eq!(
         coerce(&multi, &json!(["c", "a"])),
         Some(Chosen::List(vec!["a".to_owned(), "c".to_owned()]))
      );
      assert_eq!(coerce(&multi, &json!(["a", "z"])), None);
      assert_eq!(coerce(&Control::Button, &json!(true)), None);
   }

   #[test]
   fn settings_read_back_as_json() {
      let p = plugin("p", PluginState::On, vec![
         setting("on", Control::Switch(true)),
         setting("n", Control::Number(3.0)),
         setting("go", Control::Button),
      ]);
      let settings = settings_json(&p);
      assert_eq!(settings.get("on"), Some(&json!(true)));
      assert_eq!(settings.get("n"), Some(&json!(3.0)));
      assert!(!settings.contains_key("go"));
   }

   #[test]
   fn changes_skip_unknown_and_unchanged() {
      let p = plugin("p", PluginState::On, vec![
         setting("on", Control::Switch(true)),
         setting("text", Control::Text("a".to_owned())),
      ]);
      let values = json!({ "on": true, "text": "b", "nope": 1 })
         .as_object()
         .cloned()
         .unwrap();
      let (changes, skipped) = settings_changes(&p, &values);
      assert_eq!(changes, vec![(
         "text".to_owned(),
         Chosen::Text("b".to_owned())
      )]);
      assert_eq!(skipped, vec!["nope".to_owned()]);
   }

   #[test]
   fn plans_switch_everything_but_the_caller() {
      let plugins = vec![
         plugin("a", PluginState::Off, vec![setting(
            "x",
            Control::Switch(false),
         )]),
         plugin("b", PluginState::On, Vec::new()),
         plugin("me", PluginState::On, Vec::new()),
         plugin(
            "old",
            PluginState::Unsupported { requested: true },
            Vec::new(),
         ),
      ];
      let preset = Preset {
         name:     "p".to_owned(),
         plugins:  vec!["a".to_owned(), "gone".to_owned()],
         settings: BTreeMap::from([(
            "a".to_owned(),
            BTreeMap::from([("x".to_owned(), Chosen::Switch(true))]),
         )]),
         created:  0,
      };
      let plan = plan(&preset, &plugins, "me");
      assert_eq!(plan.turn_on, vec!["a".to_owned()]);
      assert_eq!(plan.turn_off, vec!["b".to_owned()]);
      assert_eq!(plan.missing, vec!["gone".to_owned()]);
      assert_eq!(
         plan.settings.get("a"),
         Some(&vec![("x".to_owned(), Chosen::Switch(true))])
      );
      assert_eq!(plan.to_json()["settings"]["a"], json!(["x"]));
   }

   #[test]
   fn capture_keeps_switches_and_settings() {
      let plugins = vec![
         plugin("a", PluginState::On, vec![setting(
            "x",
            Control::Number(2.0),
         )]),
         plugin("b", PluginState::Off, Vec::new()),
      ];
      let preset = capture("now".to_owned(), &plugins);
      assert_eq!(preset.plugins, vec!["a".to_owned()]);
      assert_eq!(preset.settings["a"]["x"], Chosen::Number(2.0));
      assert!(!preset.settings.contains_key("b"));
      assert_eq!(plan(&preset, &plugins, "").to_json()["turn_on"], serde_json::json!([]));
   }

   #[test]
   fn preset_names_and_limits() {
      assert_eq!(preset_name("  Work ").unwrap(), "Work");
      assert_eq!(preset_name(""), Err(SurfaceError::Invalid));
      assert_eq!(preset_name("a\nb"), Err(SurfaceError::Invalid));
      assert_eq!(preset_name(&"x".repeat(81)), Err(SurfaceError::Invalid));
      let mut presets = Vec::new();
      keep_preset(&mut presets, Preset {
         name: "A".to_owned(),
         ..Preset::default()
      })
      .unwrap();
      keep_preset(&mut presets, Preset {
         name: "a".to_owned(),
         plugins: vec!["x".to_owned()],
         ..Preset::default()
      })
      .unwrap();
      assert_eq!(presets.len(), 1);
      assert_eq!(presets[0].plugins, vec!["x".to_owned()]);
   }

   #[test]
   fn given_presets_check_their_shape() {
      let preset = given(
         "s".to_owned(),
         &json!({ "plugins": ["a"], "settings": { "a": { "x": 1 } } }),
      )
      .unwrap()
      .unwrap();
      assert_eq!(preset.settings["a"]["x"], Chosen::Number(1.0));
      assert!(given("s".to_owned(), &json!({})).unwrap().is_none());
      assert_eq!(
         given("s".to_owned(), &json!({ "plugins": "a" })),
         Err(SurfaceError::Invalid)
      );
   }

   #[test]
   fn backups_round_trip() {
      let plugins = vec![plugin("a", PluginState::On, vec![setting(
         "x",
         Control::Switch(true),
      )])];
      let presets = vec![Preset {
         name: "p".to_owned(),
         plugins: vec!["a".to_owned()],
         ..Preset::default()
      }];
      let text = backup(&plugins, Some("dark.theme.css"), &presets).to_string();
      let restore = read_backup(&text).unwrap();
      assert_eq!(restore.plugins.len(), 1);
      assert_eq!(restore.plugins[0].0, "a");
      assert_eq!(restore.plugins[0].1, Some(true));
      assert_eq!(restore.plugins[0].2.get("x"), Some(&json!(true)));
      assert_eq!(restore.theme, Some(Some("dark.theme.css".to_owned())));
      assert_eq!(restore.presets, presets);
   }

   #[test]
   fn reads_equicord_backups() {
      let text = r#"{"settings": {"plugins": {"ClearURLs": {"enabled": true, "strip": false}}}, "quickCss": ""}"#;
      let restore = read_backup(text).unwrap();
      let mut strip = Map::new();
      strip.insert("strip".to_owned(), json!(false));
      assert_eq!(restore.plugins, vec![(
         "ClearURLs".to_owned(),
         Some(true),
         strip
      )]);
      assert_eq!(restore.theme, None);
      assert!(read_backup(r#"{"plugins": {"A": {"enabled": false}}}"#).is_ok());
      assert_eq!(read_backup("[]"), Err(SurfaceError::Invalid));
      assert_eq!(read_backup("nope"), Err(SurfaceError::Invalid));
   }

   #[test]
   fn names_match_shown_names() {
      let mut built = plugin("eq-clearURLs", PluginState::Off, Vec::new());
      built.header.name = Some("ClearURLs".to_owned());
      built.header.source = Some("equicord:src/plugins/clearURLs@v1".to_owned());
      let plugins = vec![built];
      assert!(named(&plugins, "eq-clearURLs").is_some());
      assert!(named(&plugins, "clearurls").is_some());
      assert!(named(&plugins, "other").is_none());
   }

   #[test]
   fn new_plugins_and_settings() {
      let known = Known::from([("a".to_owned(), BTreeSet::from(["x".to_owned()]))]);
      let current = Known::from([
         (
            "a".to_owned(),
            BTreeSet::from(["x".to_owned(), "y".to_owned()]),
         ),
         ("b".to_owned(), BTreeSet::new()),
      ]);
      assert_eq!(unseen_plugins(&current, &known), vec!["b".to_owned()]);
      assert_eq!(
         unseen_settings(&current, &known),
         BTreeMap::from([("a".to_owned(), vec!["y".to_owned()])])
      );
   }

   #[test]
   fn switch_changes_name_each_flip() {
      let before = BTreeMap::from([("a".to_owned(), true), ("b".to_owned(), false)]);
      let same = before.clone();
      assert_eq!(switch_changes(&before, &same), (Vec::new(), false));
      let flipped = BTreeMap::from([("a".to_owned(), false), ("b".to_owned(), false)]);
      assert_eq!(
         switch_changes(&before, &flipped),
         (vec![("a".to_owned(), false)], true)
      );
      let added = BTreeMap::from([
         ("a".to_owned(), true),
         ("b".to_owned(), false),
         ("c".to_owned(), true),
      ]);
      assert_eq!(switch_changes(&before, &added), (Vec::new(), true));
   }

   #[test]
   fn bad_arguments_are_invalid() {
      assert_eq!(parse_args("{"), Err(SurfaceError::Invalid));
      assert_eq!(parse_args("").unwrap(), Value::Null);
      assert_eq!(
         text_arg(&json!({ "plugin": " " }), "plugin"),
         Err(SurfaceError::Invalid)
      );
      assert_eq!(
         bool_arg(&json!({ "enabled": 1 }), "enabled"),
         Err(SurfaceError::Invalid)
      );
   }
}
