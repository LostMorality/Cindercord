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

/// The summary for `plugins`, all of them, as [`crate::plugins`] lists them.
fn summary_of(plugins: &[crate::PluginInfo]) -> String {
   let about = crate::platform().map_or_default(crate::Platform::about);
   let detail = |key: &str| {
      about
         .iter()
         .find(|(name, _)| *name == key)
         .map(|(_, value)| value.as_str())
   };
   let on = plugins.iter().filter(|plugin| plugin.state.is_on()).count();
   let own = plugins
      .iter()
      .filter(|plugin| plugin.installed && plugin.state.is_on())
      .count();
   let failed = plugins
      .iter()
      .filter_map(|plugin| plugin.state.error().map(|_| plugin.name.as_str()))
      .collect::<Vec<_>>();
   let notable = plugins
      .iter()
      .filter(|plugin| plugin.state.is_on())
      .filter(|plugin| {
         NOTABLE
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&plugin.name))
      })
      .map(|plugin| plugin.name.as_str())
      .collect::<Vec<_>>();

   let mut text = format!("**Cindercord** {}", crate::update::STAMP);
   if let Some(hash) = commit(crate::update::STAMP) {
      let _ = write!(
         text,
         " ([`{hash}`](<{}/commit/{hash}>))",
         crate::update::SITE
      );
   }
   let _ = write!(
      text,
      "\n**Client:** Discord Phoenix {}",
      detail("Discord").unwrap_or("unknown")
   );
   if let Some(system) = detail("System") {
      let _ = write!(text, "\n**Platform:** {system}");
   }
   let _ = write!(text, "\n**Plugins:** {on} on of {}", plugins.len());
   if own > 0 {
      let _ = write!(text, ", {own} added by you");
   }
   if let Some(patches) = detail("Patches") {
      let _ = write!(text, "\n**Patches:** {patches}");
   }
   if !failed.is_empty() {
      let _ = write!(
         text,
         "\n\u{26a0}\u{fe0f} **Failed to load:** {}",
         failed.join(", ")
      );
   }
   if !notable.is_empty() {
      let _ = write!(
         text,
         "\n\u{26a0}\u{fe0f} **Plugins worth mentioning:** {}",
         notable.join(", ")
      );
   }
   let problems = crate::console::problems();
   if problems > 0 {
      let _ = write!(text, "\n**Errors logged:** {problems}");
   }
   text.push_str("\n-# Cindercord runs on Discord Phoenix. Use /debug to send the full log.");
   text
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
   fn builtins_ignore_case() {
      assert!(is_builtin("Debug-Private"));
      assert!(is_builtin("debug"));
      assert!(!is_builtin("debugger"));
   }
}
