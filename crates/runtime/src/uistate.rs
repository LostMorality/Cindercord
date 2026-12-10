// SPDX-License-Identifier: GPL-3.0-or-later
//! Equicord tab state that needs no Discord: the status line and the build
//! it may be about, two-press confirms, and which presses a running install
//! refuses.

/// A build that runs: its plugin, and whether it updates that plugin's own
/// installed build. Decided when the build starts, since a fresh install
/// saves its plugin before the build ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Building {
   pub plugin: String,
   pub update: bool,
}

/// How a status line reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
   Info,
   Good,
   Bad,
}

/// The tab's status line, and the build that runs, if any.
#[derive(Default, Debug)]
pub struct Banner {
   pub status:   Option<(String, Tone)>,
   /// The plugin `status` is about.
   pub about:    Option<String>,
   pub building: Option<Building>,
}

impl Banner {
   /// A build of `plugin` (shown as `name`) starts: the line says so until it
   /// ends.
   pub fn start(&mut self, plugin: &str, name: &str, update: bool) {
      let doing = if update { "Updating" } else { "Installing" };
      self.building = Some(Building {
         plugin: plugin.to_owned(),
         update,
      });
      self.say(format!("{doing} {name}..."), Tone::Info, Some(plugin));
   }

   /// The build ended with `status`.
   pub fn finish(&mut self, status: String, tone: Tone, about: Option<&str>) {
      self.building = None;
      self.say(status, tone, about);
   }

   pub fn say(&mut self, status: String, tone: Tone, about: Option<&str>) {
      self.status = Some((status, tone));
      self.about = about.map(str::to_owned);
   }

   /// Drops the line, unless a build runs: then "Installing X..." stays.
   pub fn quiet(&mut self) {
      if self.building.is_none() {
         self.status = None;
         self.about = None;
      }
   }

   /// [`Banner::quiet`] when the line is about `plugin`.
   pub fn quiet_about(&mut self, plugin: &str) {
      if self.about.as_deref() == Some(plugin) {
         self.quiet();
      }
   }

   /// The plugin the running build makes.
   #[must_use]
   pub fn building_plugin(&self) -> Option<&str> {
      self
         .building
         .as_ref()
         .map(|building| building.plugin.as_str())
   }

   /// Whether the running build of `plugin` is an update, or `None` when
   /// `plugin` is not being built.
   #[must_use]
   pub fn update_of(&self, plugin: &str) -> Option<bool> {
      self
         .building
         .as_ref()
         .filter(|building| building.plugin == plugin)
         .map(|building| building.update)
   }
}

/// How long an armed press waits for its second press.
pub const ARMED_FOR: std::time::Duration = std::time::Duration::from_secs(15);

/// A press that takes a second press on the same thing to go ahead, within
/// [`ARMED_FOR`]: a press left armed longer counts as a first press again.
#[derive(Default, Debug)]
pub struct TwoTap {
   armed: Option<(String, std::time::Instant)>,
}

impl TwoTap {
   /// A press on `key`: `true` when it goes ahead (the second press in a
   /// row), `false` when it only armed it.
   pub fn press(&mut self, key: &str) -> bool {
      self.press_at(key, std::time::Instant::now())
   }

   fn press_at(&mut self, key: &str, now: std::time::Instant) -> bool {
      if self.armed_at(key, now) {
         self.armed = None;
         true
      } else {
         self.armed = Some((key.to_owned(), now));
         false
      }
   }

   #[must_use]
   pub fn is_armed(&self, key: &str) -> bool {
      self.armed_at(key, std::time::Instant::now())
   }

   fn armed_at(&self, key: &str, now: std::time::Instant) -> bool {
      self
         .armed
         .as_ref()
         .is_some_and(|(armed, at)| armed == key && now.saturating_duration_since(*at) < ARMED_FOR)
   }

   pub fn disarm(&mut self) {
      self.armed = None;
   }
}

/// What a press would change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
   /// Loading the list again.
   Refresh,
   /// Building a plugin.
   Install,
   /// Removing a plugin.
   Remove,
}

/// What runs now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
   pub installing:   bool,
   pub list_loading: bool,
}

pub const BUSY_INSTALL: &str = "Another install is running. Wait a moment.";
pub const BUSY_LIST: &str = "Wait until the install finishes.";
pub const LIST_LOADING: &str = "The list is still loading. Wait a moment.";

/// Why `change` cannot happen now, or `None` when it can: nothing reloads
/// the list while an install runs, one install runs at a time, and no build
/// starts while the list it was pressed from is being swapped.
#[must_use]
pub const fn refusal(change: Change, activity: Activity) -> Option<&'static str> {
   match change {
      Change::Refresh if activity.installing => Some(BUSY_LIST),
      Change::Install if activity.installing => Some(BUSY_INSTALL),
      Change::Install if activity.list_loading => Some(LIST_LOADING),
      Change::Remove if activity.installing => Some(BUSY_LIST),
      _ => None,
   }
}

/// What "Removed X." says, on the tab and in the toast.
#[must_use]
pub fn removed_message(name: &str) -> String {
   format!("Removed {name}.")
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_build_holds_the_line_until_it_ends() {
      let mut banner = Banner::default();
      banner.start("eq-x", "X", false);
      assert_eq!(banner.building_plugin(), Some("eq-x"));
      assert_eq!(banner.update_of("eq-x"), Some(false));
      assert_eq!(banner.update_of("eq-y"), None);
      banner.quiet();
      assert_eq!(banner.status.as_ref().map(|(line, _)| line.as_str()), Some("Installing X..."));
      banner.finish("Installed X.".to_owned(), Tone::Good, Some("eq-x"));
      assert!(banner.building.is_none());
      banner.quiet_about("eq-y");
      assert!(banner.status.is_some());
      banner.quiet_about("eq-x");
      assert!(banner.status.is_none());
   }

   #[test]
   fn two_presses_go_ahead() {
      let mut confirm = TwoTap::default();
      assert!(!confirm.press("a"));
      assert!(confirm.is_armed("a"));
      assert!(!confirm.press("b"));
      assert!(confirm.press("b"));
      assert!(!confirm.is_armed("b"));
      confirm.press("c");
      confirm.disarm();
      assert!(!confirm.is_armed("c"));
      let start = std::time::Instant::now();
      assert!(!confirm.press_at("d", start));
      assert!(!confirm.press_at("d", start + ARMED_FOR), "an old arm counts as a first press");
      assert!(confirm.press_at("d", start + ARMED_FOR + std::time::Duration::from_secs(1)));
   }

   #[test]
   fn busy_refusals() {
      let idle = Activity::default();
      let installing = Activity {
         installing:   true,
         list_loading: false,
      };
      let loading = Activity {
         installing:   false,
         list_loading: true,
      };
      assert_eq!(refusal(Change::Install, idle), None);
      assert_eq!(refusal(Change::Install, installing), Some(BUSY_INSTALL));
      assert_eq!(refusal(Change::Install, loading), Some(LIST_LOADING));
      assert_eq!(refusal(Change::Refresh, installing), Some(BUSY_LIST));
      assert_eq!(refusal(Change::Refresh, loading), None);
      assert_eq!(refusal(Change::Remove, installing), Some(BUSY_LIST));
   }
}
