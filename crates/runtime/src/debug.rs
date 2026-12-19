//! `/debug`: posts this install's details and recent log where it runs.
//! `/debug-public` posts a short summary of the install as a message, and
//! `/debug-private` shows the same summary only on this device.
//!
//! The log is the console's, which already scrubbed secret settings, and
//! session headers never reach it.

use std::fmt::Write as _;

use serde::Serialize;

pub const COMMAND: &str = "debug";
pub const DESCRIPTION: &str = "Send Cindercord's recent log and this device's details here";

pub const PUBLIC: &str = "debug-public";
pub const PUBLIC_DESCRIPTION: &str = "Post Cindercord's version and setup in this chat";
pub const PRIVATE: &str = "debug-private";
pub const PRIVATE_DESCRIPTION: &str = "Show Cindercord's version and setup, only to you";

/// Plugins that change what other people's profiles, roles or activity look
/// like, or keep Discord from idling, so a bug report should mention them.
const NOTABLE: &[&str] = &[
   "AlwaysAnimate",
   "ClientTheme",
   "IdleAutoRestart",
   "Ingtoninator",
   "NeverPausePreviews",
   "NoMosaic",
   "NoProfileThemes",
   "NoRoleHeaders",
   "NoRPC",
   "NoSystemBadge",
];

const FILE: &str = "cindercord-debug.txt";
const BOUNDARY: &str = "cindercord-debug-report-boundary";

/// Posts the report to `channel` and toasts how it went. Blocks on the
/// network, so it runs off Phoenix's threads.
pub fn send(channel: &str) {
   match post(channel) {
      Ok(()) => crate::toast("Sent the debug report"),
      Err(err) => {
         log::error!("/debug: {err}");
         crate::toast("Could not send the debug report");
      },
   }
}

fn post(channel: &str) -> Result<(), String> {
   let platform = crate::platform().ok_or("no platform")?;
   let about = platform.about();
   let plugins = crate::plugins();
   let on = plugins
      .iter()
      .filter(|plugin| plugin.state.is_on())
      .map(|plugin| plugin.name.as_str())
      .collect::<Vec<_>>();
   let failed = plugins
      .iter()
      .filter_map(|plugin| plugin.state.error().map(|_| plugin.name.as_str()))
      .collect::<Vec<_>>();

   let mut summary = format!(
      "**Cindercord debug report**\nCindercord {} ({})",
      crate::update::STAMP,
      crate::update::VERSION
   );
   for (key, value) in &about {
      let _ = write!(summary, "\n{key}: {value}");
   }
   let _ = write!(
      summary,
      "\nPlugins on ({} of {}): {}\nErrors logged: {}",
      on.len(),
      plugins.len(),
      if on.is_empty() {
         "none".to_owned()
      } else {
         on.join(", ")
      },
      crate::console::problems()
   );
   if !failed.is_empty() {
      let _ = write!(summary, "\nFailed to load: {}", failed.join(", "));
   }

   let mut file = format!(
      "Cindercord {} ({})\n",
      crate::update::STAMP,
      crate::update::VERSION
   );
   for (key, value) in &about {
      let _ = writeln!(file, "{key}: {value}");
   }
   file.push_str("\nPlugins\n");
   for plugin in &plugins {
      let state = match plugin.state.error() {
         Some(error) => format!("failed: {error}"),
         None if plugin.state.is_on() => "on".to_owned(),
         None => "off".to_owned(),
      };
      let version = plugin.header.version.as_deref().unwrap_or("?");
      let _ = writeln!(file, "{} {version} ({state})", plugin.name);
   }
   file.push_str("\nLog, oldest first\n");
   for line in crate::console::lines().iter().rev() {
      let _ = writeln!(file, "{} {:<5} {}", line.time, line.level, line.text);
   }

   let response = platform
      .discord(
         "POST",
         &format!("/channels/{channel}/messages"),
         vec![(
            "Content-Type".to_owned(),
            format!("multipart/form-data; boundary={BOUNDARY}"),
         )],
         multipart(&summary, &file)?,
      )
      .map_err(|err| err.to_string())?;
   if (200..300).contains(&response.status) {
      Ok(())
   } else {
      Err(format!("Discord answered {}", response.status))
   }
}

/// Every name the debug commands answer to.
#[must_use]
pub fn is_builtin(name: &str) -> bool {
   [COMMAND, PUBLIC, PRIVATE]
      .iter()
      .any(|builtin| builtin.eq_ignore_ascii_case(name))
}

/// The short summary `/debug-public` and `/debug-private` show. Waits on
/// the JS engine and on wasm plugins, which can wait on Discord's threads, so
/// call it from a thread of its own.
#[must_use]
pub fn summary() -> String {
   summary_of(&crate::plugins())
}

/// The summary for `plugins`, all of them, as [`crate::plugins`] lists them,
/// laid out as Equicord's `/equicord-debug` lays out its own.
fn summary_of(plugins: &[crate::PluginInfo]) -> String {
   let about = crate::platform().map_or_default(crate::Platform::about);
   let detail = |key: &str| {
      about
         .iter()
         .find(|(name, _)| *name == key)
         .map(|(_, value)| value.as_str())
   };
   let stamp = crate::update::STAMP;
   let built = built_on(stamp);

   let mut version = format!("v{}", env!("CARGO_PKG_VERSION"));
   if let Some(hash) = commit(stamp) {
      let _ = write!(
         version,
         " \u{2022} [{hash}](<{}/commit/{hash}>)",
         crate::update::SITE
      );
   }
   if let Some(day) = built {
      let _ = write!(version, " - {}", day.label());
   }
   let mut info = vec![
      ("Cindercord", version),
      (
         "Client",
         format!(
            "Discord Phoenix v{}",
            detail("Discord").unwrap_or("unknown")
         ),
      ),
   ];
   if let Some(system) = detail("System") {
      info.push(("Platform", platform_name(system)));
   }

   let failed = plugins
      .iter()
      .filter_map(|plugin| plugin.state.error().map(|_| plugin.name.as_str()))
      .collect::<Vec<_>>();
   let mut notable = NOTABLE
      .iter()
      .filter(|name| {
         plugins
            .iter()
            .any(|plugin| plugin.state.is_on() && same_plugin(&plugin.name, name))
      })
      .copied()
      .collect::<Vec<_>>();
   notable.sort_unstable();
   let patches = detail("Patches").filter(|patches| !patches.starts_with("all "));
   let outdated = built.is_some_and(|day| today().is_some_and(|today| today > day.number + 14));

   let mut warnings = Vec::new();
   if commit(stamp).is_none() {
      warnings.push("Cindercord DevBuild".to_owned());
   }
   if crate::safe_mode() {
      warnings.push("Safe Mode (plugins are off this start)".to_owned());
   }
   if let Some(patches) = patches {
      warnings.push(format!("Patches: {patches}"));
   }
   if !failed.is_empty() {
      warnings.push(format!("Failed Plugins: {}", failed.join(", ")));
   }
   if outdated {
      warnings.push(">2 Weeks Outdated".to_owned());
   }
   if !notable.is_empty() {
      warnings.push(format!(
         "Potentially Problematic Plugins: {}\n-# Note: These plugins might not be the cause of \
          your problem. They are simply plugins that cause common issues.",
         notable.join(", ")
      ));
   }

   let mut text = format!(
      ">>> {}",
      info
         .iter()
         .map(|(key, value)| format!("**{key}**: {value}"))
         .collect::<Vec<_>>()
         .join("\n")
   );
   for warning in warnings {
      let _ = write!(text, "\n\u{26a0}\u{fe0f} {warning}");
   }
   text
}

/// Whether plugin `name` is `wanted`, an Equicord plugin name, as either
/// Equicord's port (`eq-NoRPC`) or a Cindercord plugin (`no-rpc`).
fn same_plugin(name: &str, wanted: &str) -> bool {
   let name = name.strip_prefix("eq-").unwrap_or(name);
   name
      .chars()
      .filter(|&c| c != '-')
      .map(|c| c.to_ascii_lowercase())
      .eq(wanted.chars().map(|c| c.to_ascii_lowercase()))
}

/// `Windows 10.0.26300 (x86_64)` as Equicord names it, `Windows 11`; any
/// other system as it is.
fn platform_name(system: &str) -> String {
   let build = system
      .strip_prefix("Windows ")
      .and_then(|rest| rest.split([' ', '.']).nth(2))
      .and_then(|build| build.parse::<u32>().ok());
   match build {
      Some(22000..) => "Windows 11".to_owned(),
      Some(10240..) => "Windows 10".to_owned(),
      Some(9200..) => "Windows 8.1".to_owned(),
      Some(7600..) => "Windows 7".to_owned(),
      _ => system.to_owned(),
   }
}

/// The day a stamp like `20261122-146126e` was built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Built {
   year:   i64,
   month:  u32,
   day:    u32,
   /// Days since 1970-01-01.
   number: i64,
}

impl Built {
   /// `Nov 22, 2026`, as Equicord's medium US date.
   fn label(self) -> String {
      const MONTHS: [&str; 12] = [
         "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
      ];
      let month = MONTHS[usize::try_from(self.month - 1).unwrap_or_default()];
      format!("{month} {}, {}", self.day, self.year)
   }
}

fn built_on(stamp: &str) -> Option<Built> {
   let date = stamp
      .get(..8)
      .filter(|date| date.bytes().all(|byte| byte.is_ascii_digit()))?;
   let year = date[..4].parse::<i64>().ok()?;
   let month = date[4..6]
      .parse::<u32>()
      .ok()
      .filter(|month| (1..=12).contains(month))?;
   let day = date[6..]
      .parse::<u32>()
      .ok()
      .filter(|day| (1..=31).contains(day))?;
   Some(Built {
      year,
      month,
      day,
      number: days_from_civil(year, month, day),
   })
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let year_of_era = year - era * 400;
   let month = i64::from(month);
   let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
   let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
   era * 146_097 + day_of_era - 719_468
}

/// Days since 1970-01-01, UTC, now.
fn today() -> Option<i64> {
   let since = std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .ok()?;
   i64::try_from(since.as_secs() / 86_400).ok()
}

/// The commit hash in a stamp like `20261122-146126e`, none for a build whose
/// source differs from its commit or that has no commit.
fn commit(stamp: &str) -> Option<&str> {
   let (_, hash) = stamp.split_once('-')?;
   (hash.len() >= 7 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hash)
}

/// Shows the summary in `channel` as a message only this device sees, as
/// Discord's own commands answer. False when Phoenix took no message.
#[must_use]
pub fn show_private(channel: &str) -> bool {
   let guild = channel
      .parse::<u64>()
      .ok()
      .zip(crate::state())
      .and_then(|(channel, state)| crate::store::channel_guild(&state.files_dir(), channel))
      .map(|guild| guild.to_string());
   let Ok(embeds) = serde_json::value::RawValue::from_string("[]".to_owned()) else {
      return false;
   };
   let options = crate::local::Options {
      author:   "Cindercord",
      guild_id: guild.as_deref(),
      embeds:   &embeds,
   };
   crate::local::add(channel, &summary(), &options).is_some()
}

#[derive(Serialize)]
struct Payload<'a> {
   content:     &'a str,
   attachments: [Attachment; 1],
}

#[derive(Serialize)]
struct Attachment {
   id:       u8,
   filename: &'static str,
}

/// The message as `payload_json` and the log as `files[0]`.
fn multipart(summary: &str, file: &str) -> Result<Vec<u8>, String> {
   let payload = serde_json::to_string(&Payload {
      content:     summary,
      attachments: [Attachment {
         id:       0,
         filename: FILE,
      }],
   })
   .map_err(|err| err.to_string())?;
   Ok(format!(
      "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: \
       application/json\r\n\r\n{payload}\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; \
       name=\"files[0]\"; filename=\"{FILE}\"\r\nContent-Type: \
       text/plain\r\n\r\n{file}\r\n--{BOUNDARY}--\r\n"
   )
   .into_bytes())
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn commit_reads_clean_stamps_only() {
      assert_eq!(commit("20261122-146126e"), Some("146126e"));
      assert_eq!(commit("20261122-146126e-dirty"), None);
      assert_eq!(commit("unknown"), None);
   }

   #[test]
   fn reads_build_days() {
      let day = built_on("20261219-066a886").unwrap();
      assert_eq!(day.label(), "Dec 19, 2026");
      assert_eq!(days_from_civil(1970, 1, 1), 0);
      assert_eq!(days_from_civil(2000, 3, 1), 11_017);
      assert_eq!(built_on("unknown"), None);
   }

   #[test]
   fn names_like_equicord() {
      assert_eq!(platform_name("Windows 10.0.26300 (x86_64)"), "Windows 11");
      assert_eq!(platform_name("Windows 10.0.19045 (x86_64)"), "Windows 10");
      assert_eq!(platform_name("macOS 15.1"), "macOS 15.1");
      assert!(same_plugin("eq-NoRPC", "NoRPC"));
      assert!(same_plugin("no-rpc", "NoRPC"));
      assert!(!same_plugin("custom-rpc", "NoRPC"));
   }

   #[test]
   fn builtins_ignore_case() {
      assert!(is_builtin("Debug-Private"));
      assert!(is_builtin("debug"));
      assert!(!is_builtin("debugger"));
   }
}
