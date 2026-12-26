//! Keeps Cindercord and its plugins up to date through the `plugin-store`
//! surface: checks 20 seconds after start and every 6 hours (an hour after a
//! failed check), installs updates by itself when allowed, and shows an
//! updater page with the status, what's new, what's installed and how it
//! works. It also watches a plugin repository of your choice and says when it
//! ships new builds of installed plugins or new plugins.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::BTreeMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   appearance::restart,
   host::{
      defer,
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
   plugins::all,
   settings::{
      self,
      Choice,
      Kind,
      Select,
      Spec,
      SwitchSpec,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Align,
      Button,
      ButtonStyle,
      Choice as Row,
      Component,
      Mounted,
      Node,
      Select as Dropdown,
      SelectEntry,
      Space,
      Stack,
      Text,
      TextStyle,
      Toggle,
      UiError,
      choose,
      notify,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   NoticesKind,
   NoticesOp,
   SettingsPagesKind,
   SettingsPagesOp,
   Surface,
   json_text,
};

const FIRST_CHECK_MS: u32 = 20_000;
const EVERY_MS: u32 = 6 * 60 * 60 * 1000;
const RETRY_MS: u32 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// How long a check or an update may run before it counts as stuck.
const JOB_LIMIT_MS: u64 = 10 * 60 * 1000;
const POLL_MS: u32 = 1_000;

const DEFER_UPDATES: u32 = 1;
const DEFER_SOURCE: u32 = 2;
const DEFER_RESTART: u32 = 3;

const TAG_INERT: u32 = 0;
const TAG_CHECK: u32 = 1;
const TAG_UPDATE: u32 = 2;
const TAG_OPENED: u32 = 3;
const TAG_RESTART: u32 = 4;
const TAG_CHECKS: u32 = 5;
const TAG_AUTO: u32 = 6;
const TAG_LOADER: u32 = 7;
const TAG_EVERY: u32 = 8;
const TAG_NOTICE_PRESSED: u32 = 9;
const TAG_NOTICE_CLOSED: u32 = 10;
const TAG_PAGES: u32 = 100;
const PAGE_SPAN: u32 = 800;

const CHECKS: &str = "checkForUpdates";
const AUTO: &str = "autoUpdate";
const LOADER: &str = "updateEquicord";
const EVERY: &str = "equicordUpdates";
const CHECKS_TEXT: &str = "Look for new versions when Discord starts and every 6 hours. Turn this \
                           off to stop all Cordmuffin updates; Check now still works.";
const AUTO_TEXT: &str = "Install updates by themselves in the background while Discord keeps \
                         running. When off, you get an Update now button instead. Restart Discord \
                         to use the new version.";
const LOADER_TEXT: &str = "Cindercord's own changes wait as long as you pick below. When a plugin \
                           update comes, the newest Cindercord comes along with it.";
const EVERY_TEXT: &str = "How often Cindercord's own changes go in. On every change can mean a \
                          restart several times a day; with plugin updates waits for the next \
                          plugin update.";
/// How often Cindercord's own changes go in, the first by default.
const SCHEDULES: [(&str, &str); 4] = [
   ("daily", "Once a day"),
   ("weekly", "Once a week"),
   ("always", "On every change"),
   ("withPlugins", "With plugin updates"),
];

const PAGE_ID: &str = "cordmuffinUpdater";
const SEEN: &str = "seen:";
const LAST_CHECKED: &str = "lastChecked";
const LAST_LOADER: &str = "lastLoaderUpdate";
const LAST_SOURCE: &str = "lastSourceCheck";
/// Indexes list a few dozen plugins, so anything far larger is a wrong link.
const INDEX_LIMIT: usize = 1 << 20;

#[derive(Clone, PartialEq)]
enum Phase {
   Idle,
   Checking,
   /// With what else there is to say.
   UpToDate(String),
   Available(String),
   Updating(String),
   Updated(String),
   Error(String),
   Unsupported,
}

/// What the host found on its last check.
#[derive(Default)]
struct Found {
   version:   String,
   loader:    Option<String>,
   plugins:   Vec<String>,
   busy:      bool,
   failure:   Option<String>,
   /// The line the host's last update ended with, if it left one.
   status:    Option<String>,
   changelog: Vec<(String, Vec<String>)>,
}

impl Found {
   fn any(&self) -> bool {
      self.loader.is_some() || !self.plugins.is_empty()
   }

   /// What an update may put in now. Cindercord's own only with its switch on,
   /// and when nobody `asked`, only on its schedule or along with a plugin's.
   fn due(&self, asked: bool) -> Vec<String> {
      let loader = self.loader.as_ref().filter(|_| {
         switch(LOADER, false) && (asked || !self.plugins.is_empty() || now() >= loader_due_at())
      });
      loader
         .map(|version| format!("Cindercord {version}"))
         .into_iter()
         .chain(self.plugins.iter().cloned())
         .collect()
   }

   /// What waits for its time, as the status says it.
   fn held_back(&self) -> String {
      if self.loader.is_none() || !switch(LOADER, false) {
         return String::new();
      }
      if chosen(EVERY, SCHEDULES[0].0) == "withPlugins" {
         return "Cindercord has newer changes; they're added together with the next plugin \
                 update."
            .to_owned();
      }
      format!(
         "Cindercord has newer changes; they're added {}.",
         until(loader_due_at())
      )
   }
}

struct Page {
   tag:    u32,
   root:   Node,
   body:   Node,
   _shown: Mounted,
}

struct State {
   phase:   Phase,
   running: bool,
   page:    Option<Page>,
   opened:  u32,
   /// Whether the "update ready" notice went out for this find.
   told:    String,
   /// A finished update waits for a restart; later checks keep saying so.
   restart: bool,
   /// Automatic updates that keep failing only say so once.
   failed:  bool,
   /// The bar at the top of the window that offers the update.
   bar:     Option<u64>,
   /// What a click on each notification does.
   clicks:  Vec<(u64, Click)>,
}

/// What a click on a notification does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Click {
   Settings,
   Restart,
}

impl Default for State {
   fn default() -> Self {
      Self {
         phase:   Phase::Idle,
         running: false,
         page:    None,
         opened:  0,
         told:    String::new(),
         restart: false,
         failed:  false,
         bar:     None,
         clicks:  Vec::new(),
      }
   }
}

thread_local! {
   /// Hears of clicks on the notices, where the client tells of them.
   static NOTICES: RefCell<Option<[Listener; 2]>> = const { RefCell::new(None) };
   static STATE: RefCell<State> = RefCell::new(State::default());
   /// Goes up whenever the checks are switched, so an older wait ends.
   static WATCH: Cell<u64> = const { Cell::new(0) };
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

fn switch(key: &str, default: bool) -> bool {
   match settings::get(key) {
      settings::Value::Switch(on) => on,
      _ => default,
   }
}

fn chosen(key: &str, default: &str) -> String {
   match settings::get(key) {
      settings::Value::Text(text) if !text.is_empty() => text,
      _ => default.to_owned(),
   }
}

fn stored_ms(key: &str) -> u64 {
   storage::get(key)
      .and_then(|text| text.trim().parse().ok())
      .unwrap_or(0)
}

fn store_ms(key: &str, ms: u64) {
   if let Err(err) = storage::set(key, &ms.to_string()) {
      write(Level::Warn, &format!("remembering {key}: {err:?}"));
   }
}

fn switch_spec(key: &str, title: &str, description: &str, default: bool) -> Spec {
   Spec {
      key:         key.to_owned(),
      title:       title.to_owned(),
      description: Some(description.to_owned()),
      kind:        Kind::Switch(SwitchSpec {
         default,
         holds: None,
      }),
   }
}

fn define_settings() {
   let choice = |value: &str, label: &str| {
      Choice {
         value: value.to_owned(),
         label: label.to_owned(),
      }
   };
   settings::define(&[
      Spec {
         key:         "openUpdater".to_owned(),
         title:       "Open".to_owned(),
         description: Some(
            "Cordmuffin Updater\nStatus, Check now, Update now, what's new and what's installed"
               .to_owned(),
         ),
         kind:        Kind::Button(None),
      },
      switch_spec(
         CHECKS,
         "Check for updates",
         CHECKS_TEXT,
         true,
      ),
      switch_spec(
         AUTO,
         "Automatically update",
         AUTO_TEXT,
         true,
      ),
      switch_spec(
         LOADER,
         "Also update Cindercord",
         LOADER_TEXT,
         false,
      ),
      Spec {
         key:         EVERY.to_owned(),
         title:       "Cindercord updates".to_owned(),
         description: Some(EVERY_TEXT.to_owned()),
         kind:        Kind::Select(Select {
            options: SCHEDULES.map(|(value, label)| choice(value, label)).to_vec(),
            default: SCHEDULES[0].0.to_owned(),
         }),
      },
      Spec {
         key:         "source".to_owned(),
         title:       "Watch a repository".to_owned(),
         description: Some(
            "GitHub owner/repo or an https link to a plugin index. You're told when it has new \
             builds or new plugins"
               .to_owned(),
         ),
         kind:        Kind::Text(String::new()),
      },
      Spec {
         key:         "checkNow".to_owned(),
         title:       "Check the repository now".to_owned(),
         description: None,
         kind:        Kind::Button(None),
      },
      Spec {
         key:         "addRepository".to_owned(),
         title:       "Add it to Repositories".to_owned(),
         description: Some("So its plugins can be installed and updated".to_owned()),
         kind:        Kind::Button(None),
      },
   ]);
}

// ---------------------------------------------------------------------------
// Plugin store
// ---------------------------------------------------------------------------

fn json_string(value: &str) -> String {
   let mut out = String::with_capacity(value.len() + 2);
   out.push('"');
   for c in value.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn surface_error(err: UiError) -> String {
   match err {
      UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform => {
         "this build has no plugin store".to_owned()
      },
      UiError::Refused => "the plugin store refused it".to_owned(),
      UiError::Invalid => "the plugin store didn't take it".to_owned(),
      UiError::WrongKind | UiError::Failed => "it didn't work, see the log".to_owned(),
   }
}

fn store(op: &str, args: &str) -> Result<Value, UiError> {
   let answer = call(Surface::PluginStore.name(), op, args)?;
   Ok(Value::parse(&answer).unwrap_or_else(|| Value::parse("null").expect("null parses")))
}

fn texts(value: Option<Value>) -> Vec<String> {
   value
      .map(|list| {
         list
            .items()
            .into_iter()
            .filter_map(|item| item.text())
            .collect()
      })
      .unwrap_or_default()
}

fn whats_new() -> Result<Found, UiError> {
   let answer = store("whats-new", "{}")?;
   let text = |key: &str| {
      answer
         .get(key)
         .and_then(|value| value.text())
         .filter(|text| !text.is_empty())
   };
   Ok(Found {
      version:   text("version").unwrap_or_default(),
      loader:    text("loader"),
      plugins:   texts(answer.get("plugins")),
      busy:      answer
         .get("busy")
         .and_then(|busy| busy.boolean())
         .unwrap_or(false),
      failure:   text("failure"),
      status:    text("status"),
      changelog: answer
         .get("changelog")
         .map(|sections| {
            sections
               .items()
               .into_iter()
               .filter_map(|section| {
                  let title = section.get("title")?.text()?;
                  Some((title, texts(section.get("items"))))
               })
               .collect()
         })
         .unwrap_or_default(),
   })
}

/// Waits until the host's check or update is done, and what it found then.
async fn settle() -> Result<Found, UiError> {
   let started = now();
   // The job is queued, so the first look can come before it starts.
   sleep(POLL_MS).await;
   loop {
      let found = whats_new()?;
      if !found.busy {
         return Ok(found);
      }
      if now().saturating_sub(started) > JOB_LIMIT_MS {
         return Ok(Found {
            failure: Some("it took more than 10 minutes".to_owned()),
            status: None,
            ..found
         });
      }
      sleep(POLL_MS).await;
   }
}

fn names(list: &[String]) -> String {
   const SHOWN: usize = 5;
   let mut text = list
      .iter()
      .take(SHOWN)
      .cloned()
      .collect::<Vec<_>>()
      .join(", ");
   if list.len() > SHOWN {
      text.push_str(&format!(" and {} more", list.len() - SHOWN));
   }
   text
}

/// Every name, the last after an "and".
fn join_names(list: &[String]) -> String {
   match list {
      [] => String::new(),
      [one] => one.clone(),
      [first @ .., last] => format!("{} and {last}", first.join(", ")),
   }
}

/// When a time ahead comes, like `in 5 hours`.
fn until(time: u64) -> String {
   let minutes = time.saturating_sub(now()).div_ceil(60_000).max(1);
   let (count, unit) = match minutes {
      0..60 => (minutes, "minute"),
      60..2880 => (minutes.div_ceil(60), "hour"),
      _ => (minutes.div_ceil(1440), "day"),
   };
   format!("in {count} {unit}{}", if count == 1 { "" } else { "s" })
}

fn ago(time: u64) -> String {
   let minutes = (now().saturating_sub(time) as f64 / 60_000.0).round() as u64;
   if minutes < 1 {
      return "just now".to_owned();
   }
   if minutes < 60 {
      return format!(
         "{minutes} minute{} ago",
         if minutes == 1 { "" } else { "s" }
      );
   }
   let hours = (minutes as f64 / 60.0).round() as u64;
   if hours < 48 {
      return format!("{hours} hour{} ago", if hours == 1 { "" } else { "s" });
   }
   format!("{} days ago", (hours as f64 / 24.0).round() as u64)
}

// ---------------------------------------------------------------------------
// Checking and updating
// ---------------------------------------------------------------------------

fn set_phase(phase: Phase) {
   STATE.with_borrow_mut(|state| state.phase = phase);
   redraw();
}

/// When Cindercord's own changes may go in without a plugin's, per the
/// settings.
fn loader_due_at() -> u64 {
   let last = stored_ms(LAST_LOADER);
   match chosen(EVERY, SCHEDULES[0].0).as_str() {
      "always" => 0,
      "weekly" => last + 7 * DAY_MS,
      "withPlugins" => u64::MAX,
      _ => last + DAY_MS,
   }
}

/// Hears of clicks on the notices, `None` where the client can't tell.
fn listen_notices() -> Option<[Listener; 2]> {
   let on = |tag, kind: NoticesKind| listen(tag, Surface::Notices.name(), kind.name(), "null");
   Some([
      on(TAG_NOTICE_PRESSED, NoticesKind::Pressed).ok()?,
      on(TAG_NOTICE_CLOSED, NoticesKind::Closed).ok()?,
   ])
}

fn notice(op: NoticesOp, args: &str) -> Option<u64> {
   NOTICES.with_borrow(Option::is_some).then_some(())?;
   let shown = call(Surface::Notices.name(), op.name(), args).ok()?;
   Value::parse(&shown)?.get("id")?.unsigned()
}

/// A notification that does `click` when it is clicked, `false` where the
/// client has none of those.
fn clickable(title: &str, body: &str, click: Click) -> bool {
   let args = format!(
      "{{\"title\":{},\"body\":{}}}",
      json_text(title),
      json_text(body),
   );
   let Some(id) = notice(NoticesOp::Notify, &args) else {
      return false;
   };
   STATE.with_borrow_mut(|state| state.clicks.push((id, click)));
   true
}

/// Closes the bar that offers the update, whose button doesn't do it itself.
fn close_bar() {
   if let Some(id) = STATE.with_borrow_mut(|state| state.bar.take()) {
      let _ = call(
         Surface::Notices.name(),
         NoticesOp::Close.name(),
         &format!("{{\"id\":{id}}}"),
      );
   }
}

/// Says that an update failed. One nobody asked for says so once, until an
/// update works again.
fn failed(reason: String, asked: bool) {
   let said = STATE.with_borrow_mut(|state| std::mem::replace(&mut state.failed, true));
   if (asked || !said)
      && !clickable(
         "Cordmuffin couldn't update",
         &format!("{reason} Discord keeps the version it has. Click for details."),
         Click::Settings,
      )
   {
      notify(
         "Cordmuffin couldn't update",
         Some(&format!(
            "{reason} Discord keeps the version it has. Open Cordmuffin Updater for details."
         )),
         false,
      );
   }
   set_phase(Phase::Error(reason));
}

/// Restarts Discord once the user agrees.
async fn confirm_restart() {
   let row = |label: &str| {
      Row {
         label:  label.to_owned(),
         icon:   None,
         danger: false,
      }
   };
   let picked = choose(
      Some("Restart Discord?".to_owned()),
      Some(
         "The Cordmuffin update is used after a restart. Calls, streams and unsent messages are \
          dropped."
            .to_owned(),
      ),
      vec![row("Restart now"), row("Later")],
   )
   .await;
   if picked == Some(0) {
      restart_discord();
   }
}

fn restart_discord() {
   if restart().is_err() {
      toast("Couldn't restart Discord. Close and open it yourself.");
   }
}

/// Checks once and, when allowed, updates. `asked` is a press of Check now.
/// Answers whether it worked, to pick the next wait.
async fn check_updates(asked: bool) -> bool {
   if STATE.with_borrow(|state| state.running) {
      return true;
   }
   STATE.with_borrow_mut(|state| state.running = true);
   let worked = run_check(asked).await;
   STATE.with_borrow_mut(|state| state.running = false);
   redraw();
   worked
}

async fn run_check(asked: bool) -> bool {
   let before = STATE.with_borrow(|state| state.phase.clone());
   set_phase(Phase::Checking);
   let how = if asked { "{}" } else { r#"{"quiet":true}"# };
   if let Err(err) = store("check-updates", how) {
      let unsupported = matches!(
         err,
         UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform
      );
      set_phase(if unsupported {
         Phase::Unsupported
      } else {
         Phase::Error(surface_error(err))
      });
      return unsupported;
   }
   let found = match settle().await {
      Ok(found) => found,
      Err(err) => {
         set_phase(Phase::Error(surface_error(err)));
         return false;
      },
   };
   store_ms(LAST_CHECKED, now());
   if !asked && !switch(CHECKS, true) {
      // Switched off meanwhile, so nothing may go in by itself.
      set_phase(before);
      return true;
   }
   if let Some(failure) = found.failure.clone().filter(|_| !found.any()) {
      set_phase(Phase::Error(failure));
      return false;
   }
   let due = found.due(asked);
   if due.is_empty() {
      close_bar();
      set_phase(match before {
         updated @ Phase::Updated(_) => updated,
         _ => Phase::UpToDate(found.held_back()),
      });
      return true;
   }
   if switch(AUTO, true) {
      return run_update(&found, asked).await;
   }
   let what = join_names(&due);
   set_phase(Phase::Available(what.clone()));
   if !asked && STATE.with_borrow(|state| state.bar.is_none()) {
      let args = format!(
         "{{\"text\":{},\"button\":\"Update now\",\"action\":true}}",
         json_text(&format!("A Cordmuffin update is ready: {what}.")),
      );
      let bar = notice(NoticesOp::ShowBar, &args);
      STATE.with_borrow_mut(|state| state.bar = bar);
   }
   if STATE.with_borrow(|state| state.bar.is_some()) {
      return true;
   }
   let fresh = STATE.with_borrow_mut(|state| {
      let fresh = state.told != what;
      state.told.clone_from(&what);
      fresh
   });
   if fresh && !asked {
      notify(
         "Cordmuffin update ready",
         Some(&format!(
            "A Cordmuffin update is ready: {what}. Open Cordmuffin Updater in Discord's settings \
             and press Update now."
         )),
         true,
      );
   }
   true
}

async fn run_update(found: &Found, asked: bool) -> bool {
   close_bar();
   // Cindercord's own update takes the plugins' along and needs a restart;
   // plugins alone are swapped while Discord runs.
   let loader = found
      .loader
      .as_ref()
      .map(|version| format!("Cindercord {version}"));
   let names = loader
      .iter()
      .chain(&found.plugins)
      .cloned()
      .collect::<Vec<_>>();
   let what = join_names(&names);
   set_phase(Phase::Updating(what.clone()));
   if let Err(err) = store("apply-updates", "{}") {
      failed(format!("{}.", surface_error(err)), asked);
      return false;
   }
   match settle().await {
      Ok(after) => {
         // The host ends on "Updated ..." once Cindercord's own update is in
         // place, on what went wrong, or on the plugins whose new permissions
         // were turned down. Plugins that all went in leave no line.
         let line = after.status.clone().unwrap_or_default();
         let restarts = line.starts_with("Updated ");
         let kept = line.starts_with("Kept the current ");
         let failure = if restarts || kept {
            None
         } else if line.is_empty() {
            after.failure.clone().filter(|_| after.any())
         } else {
            Some(line)
         };
         if let Some(failure) = failure {
            failed(format!("{}.", failure.trim_end_matches('.')), asked);
            return false;
         }
         let what = if kept {
            let updated = found
               .plugins
               .iter()
               .filter(|name| !after.plugins.contains(name))
               .cloned()
               .collect::<Vec<_>>();
            if updated.is_empty() {
               set_phase(Phase::Available(join_names(&after.plugins)));
               return true;
            }
            join_names(&updated)
         } else {
            what
         };
         if restarts {
            store_ms(LAST_LOADER, now());
         }
         let waiting = STATE.with_borrow_mut(|state| {
            state.failed = false;
            state.restart |= restarts;
            state.restart
         });
         let (then, click) = if restarts {
            (
               "Click here to restart Discord and use the new version, or it's used the next time \
                Discord starts.",
               Click::Restart,
            )
         } else if waiting {
            (
               "An earlier update still needs a restart: click here to restart Discord, or it's \
                used the next time Discord starts.",
               Click::Restart,
            )
         } else {
            ("Nothing else to do.", Click::Settings)
         };
         let told = clickable("Cordmuffin updated", &format!("Updated {what}. {then}"), click);
         let then = if restarts {
            "Restart Discord to use the new version, or it's used the next time Discord starts."
         } else if waiting {
            "An earlier update still needs a restart, or it's used the next time Discord starts."
         } else {
            "Nothing else to do."
         };
         if !told {
            notify(
               "Cordmuffin updated",
               Some(&format!("Updated {what}. {then}")),
               false,
            );
         }
         set_phase(if waiting {
            Phase::Updated(what)
         } else if kept {
            Phase::Available(join_names(&after.plugins))
         } else {
            Phase::UpToDate(String::new())
         });
         if restarts && asked && !told {
            defer(DEFER_RESTART, 0);
         }
         true
      },
      Err(err) => {
         failed(format!("{}.", surface_error(err)), asked);
         false
      },
   }
}

async fn update_now() {
   if STATE.with_borrow(|state| state.running) {
      return;
   }
   STATE.with_borrow_mut(|state| state.running = true);
   close_bar();
   match whats_new() {
      Ok(found) if found.any() => {
         run_update(&found, true).await;
      },
      Ok(_) => set_phase(Phase::UpToDate(String::new())),
      Err(err) => set_phase(Phase::Error(surface_error(err))),
   }
   STATE.with_borrow_mut(|state| state.running = false);
   redraw();
}

// ---------------------------------------------------------------------------
// The updater page
// ---------------------------------------------------------------------------

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text(value: impl Into<String>, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      TAG_INERT,
      &Component::Text(Text {
         value: value.into(),
         style,
         color: None,
      }),
   )
}

fn button(tag: u32, label: &str, style: ButtonStyle, disabled: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled,
      }),
   )
}

fn status_line(phase: &Phase) -> String {
   match phase {
      Phase::Idle if !switch(CHECKS, true) => {
         "Automatic checks are off. Check now still looks for updates.".to_owned()
      },
      Phase::Idle if stored_ms(LAST_CHECKED) > 0 => {
         "A new check runs shortly after Discord starts.".to_owned()
      },
      Phase::Idle => {
         "Hasn't checked yet. The first check runs shortly after Discord starts.".to_owned()
      },
      Phase::Checking => "Checking for updates...".to_owned(),
      Phase::UpToDate(more) if more.is_empty() => "Everything is up to date.".to_owned(),
      Phase::UpToDate(more) => format!("Everything else is up to date. {more}"),
      Phase::Available(what) => format!("Update ready: {what}."),
      Phase::Updating(what) => {
         format!(
            "Updating {what}. This takes a minute or two and Discord keeps working meanwhile."
         )
      },
      Phase::Updated(what) => format!("Updated {what}. Restart Discord to use the new version."),
      Phase::Error(why) => format!("The last check or update didn't work: {why}"),
      Phase::Unsupported => "This build can't update itself from here.".to_owned(),
   }
}

/// A switch of the page, with what it does under it.
fn preference(tag: u32, label: &str, text_under: &str, on: bool) -> Result<Node, UiError> {
   let row = Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Xs, Align::Stretch)),
   )?;
   let toggle = Node::create(
      tag,
      &Component::Toggle(Toggle {
         label: label.to_owned(),
         on,
      }),
   )?;
   row.insert(&toggle, None);
   row.insert(&text(text_under, TextStyle::Muted)?, None);
   Ok(row)
}

fn preferences(body: &Node) -> Result<(), UiError> {
   body.insert(&text("Update Preferences", TextStyle::Heading)?, None);
   body.insert(
      &text(
         "Keeps your plugins up to date. Cindercord itself only comes along when a plugin update \
          needs it, unless you turn on Cindercord updates below.",
         TextStyle::Body,
      )?,
      None,
   );
   body.insert(
      &preference(
         TAG_CHECKS,
         "Check for updates",
         CHECKS_TEXT,
         switch(CHECKS, true),
      )?,
      None,
   );
   body.insert(
      &preference(
         TAG_AUTO,
         "Automatically update",
         AUTO_TEXT,
         switch(AUTO, true),
      )?,
      None,
   );
   body.insert(&text("Cindercord updates", TextStyle::Heading)?, None);
   body.insert(
      &preference(
         TAG_LOADER,
         "Also update Cindercord",
         LOADER_TEXT,
         switch(LOADER, false),
      )?,
      None,
   );
   body.insert(&text(EVERY_TEXT, TextStyle::Muted)?, None);
   let select = Node::create_select(TAG_EVERY, &Dropdown {
      entries:  SCHEDULES
         .map(|(value, label)| {
            SelectEntry {
               value: value.to_owned(),
               label: label.to_owned(),
            }
         })
         .to_vec(),
      selected: Some(chosen(EVERY, SCHEDULES[0].0)),
   })?;
   body.insert(&select, None);
   body.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
   Ok(())
}

fn body() -> Result<Node, UiError> {
   let (phase, running, restarts) =
      STATE.with_borrow(|state| (state.phase.clone(), state.running, state.restart));
   let found = whats_new().ok();
   let body = Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Md, Align::Stretch)),
   )?;

   preferences(&body)?;
   body.insert(&text("Updates", TextStyle::Heading)?, None);
   body.insert(&text(status_line(&phase), TextStyle::Body)?, None);
   let checked = stored_ms(LAST_CHECKED);
   body.insert(
      &text(
         if checked == 0 {
            "Not checked yet.".to_owned()
         } else {
            format!("Last checked {}.", ago(checked))
         },
         TextStyle::Muted,
      )?,
      None,
   );
   let ready = matches!(phase, Phase::Available(_));
   let actions = Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))?;
   if restarts {
      actions.insert(
         &button(
            TAG_RESTART,
            "Restart Discord",
            ButtonStyle::Primary,
            running,
         )?,
         None,
      );
   } else if ready {
      actions.insert(
         &button(TAG_UPDATE, "Update now", ButtonStyle::Primary, running)?,
         None,
      );
   }
   actions.insert(
      &button(
         TAG_CHECK,
         if phase == Phase::Checking { "Checking..." } else { "Check now" },
         ButtonStyle::Secondary,
         running,
      )?,
      None,
   );
   if phase != Phase::Unsupported {
      body.insert(&actions, None);
   }

   if let Some(found) = &found
      && !found.changelog.is_empty()
   {
      body.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
      body.insert(
         &text(
            match phase {
               Phase::Updated(_) => "What's new in this update",
               Phase::Available(_) | Phase::Updating(_) => "What's new",
               _ => "Recent changes",
            },
            TextStyle::Heading,
         )?,
         None,
      );
      // New plugins go above every other change.
      let new = |title: &str| title.to_ascii_lowercase().starts_with("new plugin");
      let (added, rest): (Vec<_>, Vec<_>) =
         found.changelog.iter().partition(|(title, _)| new(title));
      for (title, items) in added.into_iter().chain(rest) {
         body.insert(&text(title.clone(), TextStyle::Label)?, None);
         for item in items {
            body.insert(&text(format!("• {item}"), TextStyle::Body)?, None);
         }
      }
   }

   body.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
   body.insert(&text("What's installed", TextStyle::Heading)?, None);
   if let Some(found) = &found
      && !found.version.is_empty()
   {
      body.insert(
         &text(format!("Cindercord {}.", found.version), TextStyle::Body)?,
         None,
      );
   }
   let plugins = all();
   let on = plugins.iter().filter(|plugin| plugin.enabled).count();
   body.insert(
      &text(
         format!("{} plugins, {on} on.", plugins.len()),
         TextStyle::Body,
      )?,
      None,
   );
   body.insert(
      &text(
         if switch(LOADER, false) {
            "Kept up to date: Cindercord and your plugins."
         } else {
            "Kept up to date: your plugins."
         },
         TextStyle::Body,
      )?,
      None,
   );
   if let Ok(repositories) = store("repositories", "{}") {
      let labels = repositories
         .items()
         .into_iter()
         .filter_map(|repo| repo.get("label").and_then(|label| label.text()))
         .collect::<Vec<_>>();
      if !labels.is_empty() {
         body.insert(
            &text(
               format!("Repositories: {}", labels.join(", ")),
               TextStyle::Body,
            )?,
            None,
         );
      }
   }
   let source = chosen("source", "");
   if !source.trim().is_empty() {
      body.insert(
         &text(format!("Watching {}", source.trim()), TextStyle::Body)?,
         None,
      );
   }

   body.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
   body.insert(&text("How it works", TextStyle::Heading)?, None);
   for line in [
      "Cindercord's plugins and Cindercord itself are checked against the release site, and \
       plugins from your repositories against their repository. Updates download in the \
       background while Discord keeps running; the new versions are used from the next start.",
      "With Automatically update on, plugin updates go in by themselves. Cindercord's own updates \
       go in only with Also update Cindercord on, as often as you picked.",
      "Your themes, presets and settings stay as they are.",
   ] {
      body.insert(&text(line, TextStyle::Muted)?, None);
   }
   Ok(body)
}

thread_local! {
   /// Hears the sidebar page being opened for as long as it is kept.
   static OPENED: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

/// Adds the page to the sidebar of Discord's settings, where the original has it.
fn add_page() -> Result<Listener, UiError> {
   let area = Surface::SettingsPages.name();
   let listener = listen(
      TAG_OPENED,
      area,
      SettingsPagesKind::PageOpened.name(),
      "null",
   )?;
   let args = format!(
      "{{\"id\":\"{PAGE_ID}\",\"title\":\"Cordmuffin Updater\",\"icon\":\"Download\",\"last\":true}}"
   );
   call(area, SettingsPagesOp::AddPage.name(), &args)?;
   Ok(listener)
}

/// Opens the settings at the page, or only the page where they can't take it.
fn show() {
   if OPENED.with_borrow(Option::is_some) {
      let args = format!("{{\"page\":\"{PAGE_ID}\"}}");
      match call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::Open.name(),
         &args,
      ) {
         Ok(_) => return,
         Err(err) => write(Level::Info, &format!("settings not opened: {}", err.name())),
      }
   }
   open_or_say();
}

fn open_or_say() {
   if let Err(err) = open_updater() {
      toast(&format!(
         "Couldn't open the updater: {}",
         surface_error(err)
      ));
   }
}

fn open_updater() -> Result<(), UiError> {
   let tag = STATE.with_borrow_mut(|state| {
      state.opened = (state.opened + 1) % PAGE_SPAN;
      TAG_PAGES + state.opened
   });
   let root = Node::create(tag, &Component::Column(stack(Space::None, Align::Stretch)))?;
   let body = body()?;
   root.insert(&body, None);
   let old = STATE.with_borrow_mut(|state| state.page.take());
   drop(old);
   let shown = open_page("Cordmuffin Updater", &root)?;
   STATE.with_borrow_mut(|state| {
      state.page = Some(Page {
         tag,
         root,
         body,
         _shown: shown,
      });
   });
   Ok(())
}

/// Redraws the page, when it is open.
fn redraw() {
   if STATE.with_borrow(|state| state.page.is_none()) {
      return;
   }
   let Ok(fresh) = body() else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      if let Some(page) = state.page.as_mut() {
         page.root.remove(&page.body);
         page.root.insert(&fresh, None);
         page.body = fresh;
      }
   });
}

// ---------------------------------------------------------------------------
// Watching a repository
// ---------------------------------------------------------------------------

fn github_name(part: &str) -> bool {
   !part.is_empty()
      && part != "."
      && part != ".."
      && part
         .bytes()
         .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn release_index(owner: &str, repo: &str) -> String {
   format!("https://github.com/{owner}/{repo}/releases/latest/download/external.json")
}

/// The index link for `input`, read the way the Repositories page reads it.
fn index_url(input: &str) -> Option<String> {
   let input = input.trim();
   if input.is_empty() || input.chars().any(char::is_whitespace) {
      return None;
   }
   if let Some(rest) = input.strip_prefix("https://") {
      let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
      if host.is_empty() {
         return None;
      }
      let path = path.split(['?', '#']).next().unwrap_or_default();
      let segments: Vec<&str> = path
         .split('/')
         .filter(|segment| !segment.is_empty())
         .collect();
      if host.eq_ignore_ascii_case("github.com")
         && let [owner, repo] = segments.as_slice()
         && github_name(owner)
         && github_name(repo)
      {
         return Some(release_index(owner, repo.trim_end_matches(".git")));
      }
      return Some(input.to_owned());
   }
   match input.split_once('/') {
      Some((owner, repo)) if github_name(owner) && github_name(repo) => {
         Some(release_index(owner, repo))
      },
      _ => None,
   }
}

fn label(url: &str) -> String {
   url.strip_prefix("https://github.com/")
      .and_then(|rest| rest.strip_suffix("/releases/latest/download/external.json"))
      .filter(|repo| repo.split('/').count() == 2)
      .unwrap_or(url)
      .to_owned()
}

/// A plugin's name without its file extension, lowercased, so index names and
/// installed file names compare.
fn stem(name: &str) -> String {
   let lower = name.trim().to_ascii_lowercase();
   lower
      .strip_suffix(".wasm")
      .or_else(|| lower.strip_suffix(".js"))
      .unwrap_or(&lower)
      .to_owned()
}

/// Each listed plugin and what identifies its current build: the sha256, else
/// the version, else the download link.
fn parse_index(body: &[u8]) -> Result<BTreeMap<String, String>, String> {
   let text = std::str::from_utf8(body).map_err(|_| "the index is not text".to_owned())?;
   let json = Value::parse(text).ok_or_else(|| "the index is not JSON".to_owned())?;
   let mut listed = BTreeMap::new();
   for item in json.items() {
      let Some(name) = item.get("name").and_then(|name| name.text()) else {
         continue;
      };
      let build = ["sha256", "version", "url"]
         .into_iter()
         .find_map(|key| {
            item
               .get(key)
               .and_then(|value| value.text())
               .filter(|value| !value.is_empty())
         })
         .unwrap_or_default();
      listed.insert(stem(&name), build);
   }
   if listed.is_empty() {
      return Err("the index lists no plugins".to_owned());
   }
   Ok(listed)
}

fn read_seen(url: &str) -> Option<BTreeMap<String, String>> {
   let json = Value::parse(&storage::get(&format!("{SEEN}{url}"))?)?;
   Some(
      json
         .entries()
         .into_iter()
         .filter_map(|(name, build)| Some((name, build.text()?)))
         .collect(),
   )
}

fn write_seen(url: &str, listed: &BTreeMap<String, String>) {
   let body = listed
      .iter()
      .map(|(name, build)| format!("{}:{}", json_string(name), json_string(build)))
      .collect::<Vec<_>>()
      .join(",");
   if let Err(err) = storage::set(&format!("{SEEN}{url}"), &format!("{{{body}}}")) {
      write(Level::Warn, &format!("remembering {url}: {err:?}"));
   }
}

/// Checks the watched repository once. `asked` is a press of its Check now,
/// so every outcome is reported, not only news.
async fn check_source(asked: bool) {
   let source = chosen("source", "");
   if source.trim().is_empty() {
      if asked {
         toast("Set a repository to watch first");
      }
      return;
   }
   let Some(url) = index_url(&source) else {
      toast(&format!(
         "{source}: give a GitHub owner/repo or an https:// link"
      ));
      return;
   };
   let response = fetch(Request {
      method:  Method::Get,
      url:     url.clone(),
      headers: vec![("accept".to_owned(), "application/json".to_owned())],
      body:    None,
   })
   .await;
   let listed = match response {
      Ok(response) if response.status == 200 && response.body.len() <= INDEX_LIMIT => {
         parse_index(&response.body)
      },
      Ok(response) if response.status == 200 => Err("the index is too large".to_owned()),
      Ok(response) => Err(format!("HTTP {}", response.status)),
      Err(err) => Err(format!("{err:?}")),
   };
   let listed = match listed {
      Ok(listed) => listed,
      Err(err) => {
         write(Level::Warn, &format!("checking {url}: {err}"));
         if asked {
            toast(&format!("Couldn't check {}: {err}", label(&url)));
         }
         return;
      },
   };
   store_ms(LAST_SOURCE, now());

   let installed: Vec<String> = all().iter().map(|plugin| stem(&plugin.name)).collect();
   let Some(seen) = read_seen(&url) else {
      write_seen(&url, &listed);
      let have = listed
         .keys()
         .filter(|name| installed.contains(name))
         .count();
      toast(&format!(
         "Watching {} for updates: {} plugins, {have} installed",
         label(&url),
         listed.len()
      ));
      return;
   };

   let updated: Vec<String> = listed
      .iter()
      .filter(|(name, build)| {
         installed.contains(name) && seen.get(*name).is_some_and(|old| old != *build)
      })
      .map(|(name, _)| name.clone())
      .collect();
   let added: Vec<String> = listed
      .keys()
      .filter(|name| !seen.contains_key(*name) && !installed.contains(name))
      .cloned()
      .collect();
   write_seen(&url, &listed);

   let repo = label(&url);
   match (updated.is_empty(), added.is_empty()) {
      (false, _) => {
         toast(&format!(
            "{repo} updated {}. Add it to Repositories so updates install with the rest",
            names(&updated)
         ))
      },
      (true, false) => toast(&format!("{repo} has new plugins: {}", names(&added))),
      (true, true) if asked => toast(&format!("{repo}: everything is up to date")),
      (true, true) => {},
   }
   if !updated.is_empty() && !added.is_empty() {
      toast(&format!("{repo} also has new plugins: {}", names(&added)));
   }
}

fn add_repository() {
   let source = chosen("source", "");
   if source.trim().is_empty() {
      toast("Set a repository to watch first");
      return;
   }
   match store(
      "add-repository",
      &format!("{{\"url\":{}}}", json_string(source.trim())),
   ) {
      Ok(_) => {},
      Err(UiError::Invalid) => {
         toast(&format!(
            "{}: give a GitHub owner/repo or an https:// link",
            source.trim()
         ))
      },
      Err(err) => toast(&format!("Couldn't add it: {}", surface_error(err))),
   }
}

struct CordmuffinUpdater;

#[sunbird_sdk::plugin(
   grants: [http, plugins, surfaces],
   platform: "desktop",
   description: "Keeps Cindercord and its plugins up to date, shows what's new, and watches a plugin repository for new builds",
   version: "1.2.2",
   author: "Cindercord",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for CordmuffinUpdater {
   async fn init() -> Result<(), String> {
      define_settings();
      NOTICES.set(listen_notices());
      defer(DEFER_UPDATES, 0);
      defer(DEFER_SOURCE, 0);
      match add_page() {
         Ok(listener) => OPENED.with_borrow_mut(|slot| *slot = Some(listener)),
         Err(err) => write(Level::Info, &format!("no settings page ({})", err.name())),
      }
      Ok(())
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let id = Value::parse(&payload).and_then(|json| json.get("id"));
      if matches!(tag, TAG_NOTICE_PRESSED | TAG_NOTICE_CLOSED) {
         let Some(id) = id.and_then(|id| id.unsigned()) else {
            return;
         };
         let (offer, click) = STATE.with_borrow_mut(|state| {
            let offer = state.bar == Some(id);
            if offer && tag == TAG_NOTICE_CLOSED {
               state.bar = None;
            }
            let at = state.clicks.iter().position(|(shown, _)| *shown == id);
            (offer, at.map(|at| state.clicks.remove(at).1))
         });
         match click.filter(|_| tag == TAG_NOTICE_PRESSED) {
            Some(Click::Settings) => show(),
            Some(Click::Restart) => confirm_restart().await,
            None if offer && tag == TAG_NOTICE_PRESSED => update_now().await,
            None => {},
         }
         return;
      }
      let page = id.and_then(|id| id.text());
      if tag == TAG_OPENED && page.as_deref() == Some(PAGE_ID) {
         open_or_say();
      }
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         DEFER_UPDATES => {
            // `id` is the wait before this check: 0 first, 1 normal, 2 retry.
            let watch = WATCH.get();
            sleep(match id {
               0 => FIRST_CHECK_MS,
               2 => RETRY_MS,
               _ => EVERY_MS,
            })
            .await;
            if WATCH.get() != watch {
               return;
            }
            // Nothing more to fetch while an update waits for a restart.
            let waiting = STATE.with_borrow(|state| state.restart);
            let next = if switch(CHECKS, true) && !waiting && !check_updates(false).await {
               2
            } else {
               1
            };
            defer(DEFER_UPDATES, next);
         },
         DEFER_SOURCE => {
            sleep(if id == 0 {
               FIRST_CHECK_MS + 10_000
            } else {
               EVERY_MS
            })
            .await;
            if switch(CHECKS, true) {
               check_source(false).await;
            }
            defer(DEFER_SOURCE, 1);
         },
         DEFER_RESTART => confirm_restart().await,
         _ => {},
      }
   }

   async fn setting_changed(key: String, _value: settings::Value) {
      if key == CHECKS {
         WATCH.set(WATCH.get() + 1);
         if switch(CHECKS, true) {
            defer(DEFER_UPDATES, 0);
         }
      }
      redraw();
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         "openUpdater" => show(),
         "checkNow" => check_source(true).await,
         "addRepository" => add_repository(),
         _ => {},
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_CHECK, Event::Press) => {
            check_updates(true).await;
         },
         (TAG_UPDATE, Event::Press) => update_now().await,
         (TAG_RESTART, Event::Press) => restart_discord(),
         (TAG_CHECKS | TAG_AUTO | TAG_LOADER, Event::Toggled(on)) => {
            let key = match tag {
               TAG_CHECKS => CHECKS,
               TAG_AUTO => AUTO,
               _ => LOADER,
            };
            settings::set(key, &settings::Value::Switch(on));
         },
         (TAG_EVERY, Event::Input(value)) => {
            settings::set(EVERY, &settings::Value::Text(value));
         },
         (tag, Event::Dismissed) => {
            let old = STATE.with_borrow_mut(|state| {
               if state.page.as_ref().is_some_and(|page| page.tag == tag) {
                  state.page.take()
               } else {
                  None
               }
            });
            drop(old);
         },
         _ => {},
      }
   }
}
