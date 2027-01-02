//! Port of Equicord's QuickThemeSwitcher by prism.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/quickThemeSwitcher.discordDesktop

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   host::{
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   plugins,
   surfaces::call,
   types::Place,
   ui::{
      Mounted,
      Shortcut,
      add_shortcut,
      set_shortcut_repeat,
      toast,
   },
};
use sunbird_sdk::{
   NoticesOp,
   PluginStoreOp,
   Surface,
   ToastKind,
   toast_args,
};

const WATCH_MS: u32 = 2_000;
/// How long the client may take to name the theme it was just told to show.
const APPLY_MS: u64 = 1_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum SortOrder {
   #[choice(value = "alphabetical", label = "A-Z")]
   Alphabetical,
   #[choice(value = "reverse", label = "Z-A")]
   Reverse,
   #[choice(value = "recent", label = "Recent")]
   Recent,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "about",
      title = "Bindings",
      description = "Use Ctrl/Cmd+Shift+Arrows to navigate (Left/Right: cycle themes, Up: enable, \
                     Down: disable).\nPress Ctrl/Cmd+Shift+Alt to reload the theme list."
   )]
   _about:             (),
   #[setting(
      key = "includeLocal",
      title = "Include Local",
      description = "Include local themes",
      default = true
   )]
   include_local:      bool,
   #[setting(
      key = "includeOnline",
      title = "Include Online",
      description = "Include online themes",
      default = true
   )]
   include_online:     bool,
   #[setting(
      key = "sortOrder",
      title = "Sort Order",
      description = "Sort method",
      default = SortOrder::Alphabetical
   )]
   sort_order:         SortOrder,
   #[setting(
      key = "autoRefresh",
      title = "Auto Refresh",
      description = "Auto-refresh theme list when changes are detected",
      default = true
   )]
   auto_refresh:       bool,
   #[setting(
      key = "showNotifications",
      title = "Show Notifications",
      description = "Show notifications when themes are added/removed",
      default = true
   )]
   show_notifications: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Watch,
   Next,
   Previous,
   Enable,
   Disable,
   Reload,
}

/// The files in the themes folder, those of themes added by link apart, and
/// the one that shows.
struct Installed {
   local:  Vec<String>,
   online: Vec<String>,
   on:     Option<String>,
}

#[derive(Default)]
struct State {
   themes: Vec<String>,
   at:     usize,
   on:     Option<String>,
   /// What showed before a shortcut's change, while `unsure` it took.
   before: Option<String>,
   unsure: bool,
   /// When a shortcut last changed the theme.
   acted:  u64,
   /// How many local themes there were, and which ones added by link.
   count:  usize,
   links:  Vec<String>,
   _keys:  Vec<Mounted>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn store(op: PluginStoreOp, args: &str) -> Option<Value> {
   match call(Surface::PluginStore.name(), op.name(), args) {
      Ok(answer) => Value::parse(&answer),
      Err(err) => {
         write(Level::Warn, &format!("themes: {}", err.name()));
         None
      },
   }
}

/// None when the client couldn't say, which is no reason to forget themes.
fn installed() -> Option<Installed> {
   let mut found = Installed {
      local:  Vec::new(),
      online: Vec::new(),
      on:     None,
   };
   for theme in store(PluginStoreOp::Themes, "{}")?.items() {
      let Some(file) = theme.get("name").and_then(|name| name.text()) else {
         continue;
      };
      if file == "source.theme.css" {
         continue;
      }
      if theme.get("enabled").and_then(|on| on.boolean()) == Some(true) {
         found.on = Some(file.clone());
      }
      if theme.get("online").and_then(|online| online.boolean()) == Some(true) {
         found.online.push(file);
      } else {
         found.local.push(file);
      }
   }
   Some(found)
}

fn quoted(text: &str) -> String {
   let mut out = String::from("\"");
   for ch in text.chars() {
      match ch {
         '"' | '\\' => out.extend(['\\', ch]),
         ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

/// The themes to switch between, in the order of the settings.
fn listed(found: Installed, options: &Options) -> Vec<String> {
   let mut themes = Vec::new();
   if options.include_local {
      themes.extend(found.local);
   }
   if options.include_online {
      themes.extend(found.online);
   }
   let name = |file: &String| file.strip_suffix(".css").unwrap_or(file).to_lowercase();
   match options.sort_order {
      SortOrder::Alphabetical => themes.sort_by_key(name),
      SortOrder::Reverse => themes.sort_by_key(|file| std::cmp::Reverse(name(file))),
      SortOrder::Recent => {},
   }
   themes
}

fn changed(from: usize, to: usize, what: &str) -> String {
   let action = if to > from { "Added" } else { "Removed" };
   let count = to.abs_diff(from);
   format!(
      "{action} {count} {what}{}",
      if count > 1 { "s" } else { "" }
   )
}

impl State {
   fn place(&self, file: Option<&String>) -> Option<usize> {
      self.themes.iter().position(|theme| Some(theme) == file)
   }

   /// Learns which theme shows, unless one was only just picked here.
   fn follow(&mut self, on: Option<String>) {
      if on != self.on {
         if now().saturating_sub(self.acted) < APPLY_MS {
            return;
         }
         // A theme that could not be applied keeps its turn, or the ones after
         // it could never be reached.
         if !(self.unsure && on == self.before) {
            self.at = self.place(on.as_ref()).unwrap_or(0);
         }
         self.on = on;
      }
      self.unsure = false;
   }

   fn set(&mut self, file: &str, on: bool) {
      let args = format!("{{\"name\":{},\"enabled\":{on}}}", quoted(file));
      if store(PluginStoreOp::SetTheme, &args).is_some() {
         let shown = on.then(|| file.to_owned());
         self.before = std::mem::replace(&mut self.on, shown);
         self.unsure = true;
         self.acted = now();
      }
   }

   fn switch(&mut self, next: bool) {
      let count = self.themes.len();
      if count == 0 {
         return;
      }
      self.at = (self.at + if next { 1 } else { count - 1 }) % count;
      let file = self.themes[self.at].clone();
      self.set(&file, true);
   }

   fn toggle(&mut self, on: bool) {
      let Some(file) = self.themes.get(self.at).cloned() else {
         return;
      };
      if on != (self.on.as_ref() == Some(&file)) {
         self.set(&file, on);
      }
   }

   fn refresh(&mut self, found: Installed, silent: bool) {
      let on = found.on.clone();
      let old = self.themes.get(self.at).cloned();
      let count = self.themes.len();
      self.themes = listed(found, &Options::load());
      self.follow(on);
      self.at = self
         .place(old.as_ref())
         .or_else(|| self.place(self.on.as_ref()))
         .unwrap_or(0);
      if !silent && self.themes.len() != count {
         told(&changed(count, self.themes.len(), "theme"));
      }
   }

   fn watch(&mut self) {
      let options = Options::load();
      if !options.auto_refresh {
         return;
      }
      let Some(found) = installed() else {
         return;
      };
      let links = std::mem::replace(&mut self.links, found.online.clone()) != found.online;
      let before = self.count;
      let count = if options.include_local {
         found.local.len()
      } else {
         before
      };
      if before != 0 && count != before {
         self.refresh(found, false);
         if options.show_notifications {
            told(&changed(before, count, "local theme"));
         }
      } else if links {
         self.refresh(found, false);
      } else {
         self.follow(found.on);
      }
      self.count = count;
   }
}

/// Says `text` in Discord's green toast.
fn told(text: &str) {
   let args = toast_args(text, ToastKind::Success);
   if call(Surface::Notices.name(), NoticesOp::Toast.name(), &args).is_err() {
      toast(text);
   }
}

struct QuickThemeSwitcher;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [surfaces, plugins],
   description: "Quickly switch between themes using keyboard shortcuts.",
   version: "1.0.0",
   min_sunbird: "2026.12.25.1200",
   author: "prism",
)]
impl Plugin for QuickThemeSwitcher {
   async fn init() -> Result<(), String> {
      // A grant holds only while its import is in the build.
      std::hint::black_box(plugins::all as fn() -> _);
      let mut keys = Vec::new();
      for (hook, key, alt) in [
         (Hook::Next, "right", false),
         (Hook::Previous, "left", false),
         (Hook::Enable, "up", false),
         (Hook::Disable, "down", false),
         // Whichever of the three is pressed last.
         (Hook::Reload, "alt", true),
         (Hook::Reload, "shift", true),
         (Hook::Reload, "control", true),
         // As with any other key while the three are held.
         (Hook::Reload, "right", true),
         (Hook::Reload, "left", true),
         (Hook::Reload, "up", true),
         (Hook::Reload, "down", true),
      ] {
         let shortcut = Shortcut {
            key: key.to_owned(),
            ctrl: true,
            shift: true,
            alt,
         };
         let held = add_shortcut(hook.into(), &shortcut)
            .map_err(|err| format!("no shortcuts here: {}", err.name()))?;
         if let Err(err) = set_shortcut_repeat(&held, true) {
            write(Level::Info, &format!("no repeats: {}", err.name()));
         }
         keys.push(held);
      }
      let found = installed();
      let watch = found.is_some();
      STATE.with_borrow_mut(|state| {
         state._keys = keys;
         if let Some(found) = found {
            let options = Options::load();
            let on = found.on.clone();
            state.count = if options.include_local {
               found.local.len()
            } else {
               0
            };
            state.links.clone_from(&found.online);
            state.themes = listed(found, &options);
            state.follow(on);
         }
      });
      if watch {
         defer(Hook::Watch.into(), 0);
      }
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      loop {
         sleep(WATCH_MS).await;
         STATE.with_borrow_mut(State::watch);
      }
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      if !matches!(event, Event::Press) {
         return;
      }
      let found = installed();
      STATE.with_borrow_mut(|state| {
         if tag == Hook::Reload {
            if let Some(found) = found {
               state.refresh(found, true);
            }
            told(&format!("Reloaded {} themes", state.themes.len()));
            return;
         }
         if let Some(found) = found {
            state.follow(found.on);
         }
         match tag {
            Hook::Next => state.switch(true),
            Hook::Previous => state.switch(false),
            Hook::Enable => state.toggle(true),
            Hook::Disable => state.toggle(false),
            Hook::Watch | Hook::Reload => {},
         }
      });
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      let silent = match key {
         OptionsKey::IncludeLocal => options.include_local,
         OptionsKey::IncludeOnline => options.include_online,
         OptionsKey::SortOrder => true,
         _ => return,
      };
      if let Some(found) = installed() {
         STATE.with_borrow_mut(|state| state.refresh(found, silent));
      }
   }
}
