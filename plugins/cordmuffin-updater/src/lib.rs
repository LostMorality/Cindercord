//! Keeps Cindercord and its plugins up to date through the `plugin-store`
//! surface: checks 20 seconds after start and every 6 hours (an hour after a
//! failed check), installs updates by itself when allowed, and shows an
//! updater page with the status, what's new, what's installed and how it
//! works. It also watches a plugin repository of your choice and says when it
//! ships new builds of installed plugins or new plugins.

use std::{
   cell::RefCell,
   collections::BTreeMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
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
      Component,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      notify,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   SettingsPagesKind,
   SettingsPagesOp,
   Surface,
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

const TAG_INERT: u32 = 0;
const TAG_CHECK: u32 = 1;
const TAG_UPDATE: u32 = 2;
const TAG_OPENED: u32 = 3;
const TAG_PAGES: u32 = 100;
const PAGE_SPAN: u32 = 800;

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
   UpToDate,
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
   changelog: Vec<(String, Vec<String>)>,
}

impl Found {
   fn any(&self) -> bool {
      self.loader.is_some() || !self.plugins.is_empty()
   }

   fn describe(&self) -> String {
      let mut parts = Vec::new();
      if let Some(loader) = &self.loader {
         parts.push(format!("Cindercord {loader}"));
      }
      if !self.plugins.is_empty() {
         parts.push(names(&self.plugins));
      }
      parts.join(" and ")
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
}

impl Default for State {
   fn default() -> Self {
      Self {
         phase:   Phase::Idle,
         running: false,
         page:    None,
         opened:  0,
         told:    String::new(),
      }
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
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
         title:       "Open Cordmuffin Updater".to_owned(),
         description: Some(
            "Status, Check now, Update now, what's new and what's installed".to_owned(),
         ),
         kind:        Kind::Button(None),
      },
      switch_spec(
         "checkForUpdates",
         "Check for updates",
         "Look for updates when Discord starts and every 6 hours.",
         true,
      ),
      switch_spec(
         "autoUpdate",
         "Update automatically",
         "Install updates by themselves in the background.",
         true,
      ),
      switch_spec(
         "updateEquicord",
         "Update Cindercord itself",
         "Also install new versions of Cindercord itself.",
         false,
      ),
      Spec {
         key:         "equicordUpdates".to_owned(),
         title:       "Cindercord updates".to_owned(),
         description: Some("How often Cindercord's own changes are installed.".to_owned()),
         kind:        Kind::Select(Select {
            options: vec![
               choice("daily", "Once a day"),
               choice("weekly", "Once a week"),
               choice("always", "On every change"),
               choice("withPlugins", "With plugin updates"),
            ],
            default: "daily".to_owned(),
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

/// Whether Cindercord's own update may go in now, per the settings.
fn loader_due(found: &Found) -> bool {
   if found.loader.is_none() || !switch("updateEquicord", false) {
      return false;
   }
   let since = now().saturating_sub(stored_ms(LAST_LOADER));
   match chosen("equicordUpdates", "daily").as_str() {
      "always" => true,
      "weekly" => since >= 7 * DAY_MS,
      "withPlugins" => !found.plugins.is_empty(),
      _ => since >= DAY_MS,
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
   if let Some(failure) = found.failure.clone().filter(|_| !found.any()) {
      set_phase(Phase::Error(failure));
      return false;
   }
   if !found.any() {
      set_phase(Phase::UpToDate);
      return true;
   }
   let what = found.describe();
   // Plugin updates go in on their own; Cindercord's own only when its
   // settings allow, unless the user asks.
   let auto = switch("autoUpdate", true) && (!found.plugins.is_empty() || loader_due(&found));
   if auto && !asked {
      return run_update(&found).await;
   }
   set_phase(Phase::Available(what.clone()));
   let fresh = STATE.with_borrow_mut(|state| {
      let fresh = state.told != what;
      state.told.clone_from(&what);
      fresh
   });
   if fresh && !asked {
      notify(
         "Cordmuffin update ready",
         Some(&format!(
            "A Cordmuffin update is ready: {what}. Open Cordmuffin Updater in its plugin settings \
             and press Update now."
         )),
         true,
      );
   }
   true
}

async fn run_update(found: &Found) -> bool {
   let what = found.describe();
   set_phase(Phase::Updating(what.clone()));
   if let Err(err) = store("apply-updates", "{}") {
      let reason = surface_error(err);
      notify("Cordmuffin couldn't update", Some(&reason), false);
      set_phase(Phase::Error(reason));
      return false;
   }
   match settle().await {
      Ok(after) if after.failure.is_some() && after.any() => {
         let reason = after.failure.unwrap_or_default();
         notify("Cordmuffin couldn't update", Some(&reason), false);
         set_phase(Phase::Error(reason));
         false
      },
      Ok(_) => {
         if found.loader.is_some() {
            store_ms(LAST_LOADER, now());
         }
         notify(
            "Cordmuffin updated",
            Some(&format!(
               "Updated {what}. Restart Discord to use the new version."
            )),
            false,
         );
         set_phase(Phase::Updated(what));
         true
      },
      Err(err) => {
         let reason = surface_error(err);
         notify("Cordmuffin couldn't update", Some(&reason), false);
         set_phase(Phase::Error(reason));
         false
      },
   }
}

async fn update_now() {
   if STATE.with_borrow(|state| state.running) {
      return;
   }
   STATE.with_borrow_mut(|state| state.running = true);
   match whats_new() {
      Ok(found) if found.any() => {
         run_update(&found).await;
      },
      Ok(_) => set_phase(Phase::UpToDate),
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
      Phase::Idle => "Not checked yet.".to_owned(),
      Phase::Checking => "Checking for updates...".to_owned(),
      Phase::UpToDate => "Everything is up to date.".to_owned(),
      Phase::Available(what) => format!("Update ready: {what}."),
      Phase::Updating(what) => format!("Updating {what}..."),
      Phase::Updated(what) => format!("Updated {what}. Restart Discord to use the new version."),
      Phase::Error(why) => format!("The last check or update didn't work: {why}"),
      Phase::Unsupported => "This build can't update itself from here.".to_owned(),
   }
}

fn body() -> Result<Node, UiError> {
   let (phase, running) = STATE.with_borrow(|state| (state.phase.clone(), state.running));
   let found = whats_new().ok();
   let body = Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Md, Align::Stretch)),
   )?;

   body.insert(&text("Updates", TextStyle::Heading)?, None);
   body.insert(&text(status_line(&phase), TextStyle::Body)?, None);
   let checked = stored_ms(LAST_CHECKED);
   body.insert(
      &text(
         if checked == 0 {
            "Never checked".to_owned()
         } else {
            format!("Last checked {}", ago(checked))
         },
         TextStyle::Muted,
      )?,
      None,
   );
   let ready = found.as_ref().is_some_and(Found::any);
   let actions = Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))?;
   if ready {
      actions.insert(
         &button(TAG_UPDATE, "Update now", ButtonStyle::Primary, running)?,
         None,
      );
   }
   actions.insert(
      &button(
         TAG_CHECK,
         if running { "Checking..." } else { "Check now" },
         ButtonStyle::Secondary,
         running,
      )?,
      None,
   );
   body.insert(&actions, None);

   if let Some(found) = &found
      && !found.changelog.is_empty()
   {
      body.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
      body.insert(
         &text(
            if ready {
               "What's new"
            } else {
               "Recent changes"
            },
            TextStyle::Heading,
         )?,
         None,
      );
      for (title, items) in &found.changelog {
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
         &text(format!("Cindercord {}", found.version), TextStyle::Body)?,
         None,
      );
   }
   let plugins = all();
   let on = plugins.iter().filter(|plugin| plugin.enabled).count();
   body.insert(
      &text(
         format!("{} plugins, {on} on", plugins.len()),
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
      "With Update automatically on, plugin updates go in by themselves. Cindercord's own updates \
       go in only with Update Cindercord itself on, as often as Cindercord updates says.",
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
   version: "1.2.0",
   author: "Cindercord",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for CordmuffinUpdater {
   async fn init() -> Result<(), String> {
      define_settings();
      defer(DEFER_UPDATES, 0);
      defer(DEFER_SOURCE, 0);
      match add_page() {
         Ok(listener) => OPENED.with_borrow_mut(|slot| *slot = Some(listener)),
         Err(err) => write(Level::Info, &format!("no settings page ({})", err.name())),
      }
      Ok(())
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let page = Value::parse(&payload)
         .and_then(|json| json.get("id"))
         .and_then(|id| id.text());
      if tag == TAG_OPENED && page.as_deref() == Some(PAGE_ID) {
         open_or_say();
      }
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         DEFER_UPDATES => {
            // `id` is the wait before this check: 0 first, 1 normal, 2 retry.
            sleep(match id {
               0 => FIRST_CHECK_MS,
               2 => RETRY_MS,
               _ => EVERY_MS,
            })
            .await;
            let next = if switch("checkForUpdates", true) && !check_updates(false).await {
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
            if switch("checkForUpdates", true) {
               check_source(false).await;
            }
            defer(DEFER_SOURCE, 1);
         },
         _ => {},
      }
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
