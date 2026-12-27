//! Cindercord's built-in commands.
//!
//! `/debug` posts this install's details and recent log where it runs.
//! `/debug-public` posts a short summary of the install as a message, and
//! `/debug-private` shows the same summary only on this device.
//! `/plugins-public` and `/plugins-private` do the same with the list of
//! plugins that are on, as Equicord's `/equicord-plugins` lists its own.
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
pub const PLUGINS_PUBLIC: &str = "plugins-public";
pub const PLUGINS_PUBLIC_DESCRIPTION: &str = "Post the plugins you have on in this chat";
pub const PLUGINS_PRIVATE: &str = "plugins-private";
pub const PLUGINS_PRIVATE_DESCRIPTION: &str = "Show the plugins you have on, only to you";

/// One of the commands Cindercord answers itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
   Report,
   DebugPublic,
   DebugPrivate,
   PluginsPublic,
   PluginsPrivate,
}

/// Every built-in command with its name and description, in the order the
/// command list shows them.
pub const BUILTINS: [(Builtin, &str, &str); 5] = [
   (Builtin::Report, COMMAND, DESCRIPTION),
   (Builtin::DebugPublic, PUBLIC, PUBLIC_DESCRIPTION),
   (Builtin::DebugPrivate, PRIVATE, PRIVATE_DESCRIPTION),
   (
      Builtin::PluginsPublic,
      PLUGINS_PUBLIC,
      PLUGINS_PUBLIC_DESCRIPTION,
   ),
   (
      Builtin::PluginsPrivate,
      PLUGINS_PRIVATE,
      PLUGINS_PRIVATE_DESCRIPTION,
   ),
];

/// The built-in command called `name`, in any case.
#[must_use]
pub fn builtin(name: &str) -> Option<Builtin> {
   BUILTINS
      .iter()
      .find(|(_, builtin, _)| builtin.eq_ignore_ascii_case(name))
      .map(|&(builtin, ..)| builtin)
}

impl Builtin {
   #[must_use]
   pub fn name(self) -> &'static str {
      BUILTINS
         .iter()
         .find(|(builtin, ..)| *builtin == self)
         .map_or(COMMAND, |&(_, name, _)| name)
   }
}

/// Shows what the private command `name` answers in `channel`, for the debug
/// bridge. Commands that post for others to see aren't run from there.
pub fn show(name: &str, channel: &str) -> Result<(), &'static str> {
   match builtin(name) {
      Some(Builtin::DebugPrivate) => show_debug(channel),
      Some(Builtin::PluginsPrivate) => show_plugins(channel),
      Some(_) => Err("that command posts for others to see"),
      None => Err("no built-in command has that name"),
   }
}

fn show_debug(channel: &str) -> Result<(), &'static str> {
   show_local(channel, &summary())
      .then_some(())
      .ok_or("Could not show the debug summary")
}

fn show_plugins(channel: &str) -> Result<(), &'static str> {
   show_local(channel, &plugin_text(&listed(&crate::plugins())))
      .then_some(())
      .ok_or("Could not show the plugin list")
}

/// Runs `builtin` in `channel`.
///
/// `post` sends a public text message, through the platform's own send path
/// where it has one. Waits on the JS engine, wasm
/// plugins and the network, so call it from a thread of its own.
pub fn run(builtin: Builtin, channel: &str, post: impl FnOnce(&str, String)) {
   match builtin {
      Builtin::Report => send(channel),
      Builtin::DebugPublic => post(PUBLIC, summary()),
      Builtin::DebugPrivate => {
         if let Err(why) = show_debug(channel) {
            crate::toast(why);
         }
      },
      Builtin::PluginsPublic => {
         match plugin_list(&listed(&crate::plugins())) {
            PluginList::Text(text) => post(PLUGINS_PUBLIC, text),
            PluginList::File(file) => {
               if let Err(err) = upload(channel, &footer(), &file, PLUGINS_FILE) {
                  log::error!("/{PLUGINS_PUBLIC}: {err}");
                  crate::toast("Could not send the plugin list");
               }
            },
         }
      },
      Builtin::PluginsPrivate => {
         if let Err(why) = show_plugins(channel) {
            crate::toast(why);
         }
      },
   }
}

/// Posts `text` to `channel` as a plain message, for platforms without a send
/// path of their own.
pub fn post_plain(name: &str, text: &str, channel: &str) {
   let Some(platform) = crate::platform() else {
      return;
   };
   let Ok(body) = serde_json::to_vec(&serde_json::json!({ "content": text })) else {
      return;
   };
   let result = platform.discord(
      "POST",
      &format!("/channels/{channel}/messages"),
      vec![("Content-Type".to_owned(), "application/json".to_owned())],
      body,
   );
   match result {
      Ok(response) if (200..300).contains(&response.status) => {},
      Ok(response) => log::error!("/{name}: Discord answered {}", response.status),
      Err(err) => log::error!("/{name}: {err}"),
   }
}

/// The newest log lines that go in the file.
const LOG_LINES: usize = 200;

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
const PLUGINS_FILE: &str = "cindercord-plugins.txt";
/// The longest message Discord takes, counted in UTF-16 units so a name with
/// an emoji never makes one it refuses.
const MOST_CHARS: usize = 2000;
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
   for line in crate::console::lines().iter().take(LOG_LINES).rev() {
      let _ = writeln!(file, "{} {:<5} {}", line.time, line.level, line.text);
   }

   upload(channel, &summary, &file, FILE)
}

/// Posts `content` with `file` attached as `filename`.
fn upload(channel: &str, content: &str, file: &str, filename: &str) -> Result<(), String> {
   let platform = crate::platform().ok_or("no platform")?;
   let response = platform
      .discord(
         "POST",
         &format!("/channels/{channel}/messages"),
         vec![(
            "Content-Type".to_owned(),
            format!("multipart/form-data; boundary={BOUNDARY}"),
         )],
         multipart(content, file, filename)?,
      )
      .map_err(|err| err.to_string())?;
   if (200..300).contains(&response.status) {
      Ok(())
   } else {
      Err(format!("Discord answered {}", response.status))
   }
}

/// A plugin that is on, by the name Equicord would give it.
struct Listed {
   name:  String,
   /// Ships with Cindercord, rather than added by the user.
   stock: bool,
}

/// A bundled plugin's name as Equicord writes names: its own name for a plugin
/// it has too, else `quest-runner` as `QuestRunner`.
///
/// A plugin renamed since keeps its old id, which installs, updates and settings go by.
#[must_use]
pub fn shown_name(name: &str) -> String {
   if name == "fake-deafen" {
      return "Smokescreen".to_owned();
   }
   if let Some(name) = crate::equicord::name_of(name) {
      return name.to_owned();
   }
   let (words, end) = name
      .strip_suffix("-plus")
      .map_or((name, ""), |words| (words, "+"));
   let mut shown = words
      .split('-')
      .map(|word| {
         match word {
            "rpc" => "RPC".to_owned(),
            "youtube" => "YouTube".to_owned(),
            "cordmuffin" => "CordMuffin".to_owned(),
            word => {
               let mut letters = word.chars();
               letters.next().map_or_else(String::new, |first| {
                  first.to_uppercase().chain(letters).collect()
               })
            },
         }
      })
      .collect::<String>();
   shown.push_str(end);
   shown
}

/// The plugins that are on, without the API plugins Equicord leaves out.
fn listed(plugins: &[crate::PluginInfo]) -> Vec<Listed> {
   let sources = crate::repos::sources();
   plugins
      .iter()
      .filter(|plugin| plugin.state.is_on())
      .map(|plugin| {
         let name = plugin
            .header
            .name
            .clone()
            .filter(|shown| *shown != plugin.name)
            .unwrap_or_else(|| {
               shown_name(plugin.name.strip_prefix("eq-").unwrap_or(&plugin.name))
            });
         // Cindercord ships its plugins as files, so its own are told from
         // the user's by where they came from, as Equicord's userplugins are.
         let stock = !sources.contains_key(&plugin.name);
         Listed { name, stock }
      })
      .filter(|plugin| !crate::is_api_plugin(&plugin.name))
      .collect()
}

/// What `/plugins-public` sends.
#[derive(Debug, PartialEq, Eq)]
enum PluginList {
   Text(String),
   File(String),
}

/// The stock and user plugin names, each sorted, with a plugin that is on as
/// both Equicord's and Cindercord's own named once.
fn split(listed: &[Listed]) -> (Vec<&str>, Vec<&str>) {
   let sorted = |stock: bool| {
      let mut names = listed
         .iter()
         .filter(|plugin| plugin.stock == stock)
         .map(|plugin| plugin.name.as_str())
         .collect::<Vec<_>>();
      names.sort_unstable();
      names.dedup();
      names
   };
   (sorted(true), sorted(false))
}

/// The small line under the list that says what it is a list of.
fn footer() -> String {
   format!(
      "-# Using [Cindercord](<{}>) v{}",
      crate::update::SITE,
      env!("CARGO_PKG_VERSION")
   )
}

/// The list as Equicord's message: a code block of names per kind.
fn plugin_text(listed: &[Listed]) -> String {
   let (stock, user) = split(listed);
   let block =
      |names: &[&str]| format!("```\n{}\n```", names.join(", ").replace("```", "\\`\\`\\`"));
   // An empty code block breaks Discord's markdown, so a kind with no
   // plugins only gets its heading.
   let section = |title: &str, names: &[&str]| {
      if names.is_empty() {
         format!("**{title} (0)**")
      } else {
         format!("**{title} ({}):**\n{}", names.len(), block(names))
      }
   };
   let mut text = section("Enabled Plugins", &stock);
   if !user.is_empty() {
      let _ = write!(text, "\n{}", section("Enabled UserPlugins", &user));
   }
   let _ = write!(text, "\n{}", footer());
   text
}

/// The message, or a text file like Equicord's when the list is too long for
/// one.
fn plugin_list(listed: &[Listed]) -> PluginList {
   let text = plugin_text(listed);
   if text.encode_utf16().count() <= MOST_CHARS {
      return PluginList::Text(text);
   }
   let (stock, user) = split(listed);
   let mut file = format!("Enabled Stock Plugins ({}):\n", stock.len());
   for name in &stock {
      let _ = writeln!(file, "  - {name}");
   }
   if !user.is_empty() {
      let _ = write!(file, "\nEnabled User Plugins ({}):\n", user.len());
      for name in &user {
         let _ = writeln!(file, "  - {name}");
      }
   }
   let _ = write!(
      file,
      "\n---\nTotal Enabled Plugins: {}\nWarning: Due to the high number of enabled plugins, \
       support may be limited.",
      stock.len() + user.len()
   );
   PluginList::File(file)
}

/// Every name the debug commands answer to.
#[must_use]
pub fn is_builtin(name: &str) -> bool {
   builtin(name).is_some()
}

/// The short summary `/debug-public` and `/debug-private` show. Waits on
/// the JS engine and on wasm plugins, which can wait on Discord's threads, so
/// call it from a thread of its own.
#[must_use]
pub fn summary() -> String {
   summary_of(&crate::plugins())
}

/// The Sunbird this Cindercord is merged up to, its version and stamp, as
/// `scripts/sunbird-base.sh` writes them.
const SUNBIRD: &str = include_str!("../assets/sunbird.txt");
const SUNBIRD_SITE: &str = "https://github.com/sunbird-tools/sunbird";
const EQUICORD_SITE: &str = "https://github.com/Equicord/Equicord";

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

   let mut info = vec![(
      "Cindercord",
      release(env!("CARGO_PKG_VERSION"), stamp, crate::update::SITE),
   )];
   if let Some((version, stamp)) = SUNBIRD.trim().split_once(' ') {
      info.push(("Sunbird", release(version, stamp, SUNBIRD_SITE)));
   }
   if let Some(((version, day), hash)) =
      crate::equicord::table_version().zip(crate::equicord::table_commit())
   {
      let stamp = format!("{day}-{}", hash.get(..8).unwrap_or(hash));
      info.push(("Equicord", release(version, &stamp, EQUICORD_SITE)));
   }
   info.push(
      (
         "Client",
         format!(
            "Discord Phoenix v{}",
            detail("Discord").unwrap_or("unknown")
         ),
      ),
   );
   if let Some(system) = detail("System") {
      info.push(("Platform", platform_name(system)));
   }

   let on = plugins.iter().filter(|plugin| plugin.state.is_on()).count();
   info.push(("Plugins", format!("{on} of {} on", plugins.len())));
   let patches = detail("Patches");
   let whole = patches.is_some_and(|patches| patches.starts_with("all "));
   if let Some(patches) = patches.filter(|_| whole) {
      info.push(("Patches", patches.to_owned()));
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
   let outdated = built.is_some_and(|day| today().is_some_and(|today| today > day.number + 14));

   let mut warnings = Vec::new();
   if commit(stamp).is_none() {
      warnings.push("Cindercord DevBuild".to_owned());
   }
   if crate::safe_mode() {
      warnings.push("Safe Mode (plugins are off this start)".to_owned());
   }
   if let Some(patches) = patches.filter(|_| !whole) {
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

/// A version with the commit and day its stamp names, as Equicord writes its
/// own: `v1.2.3 • [146126e](<link>) - Nov 22, 2026`.
fn release(version: &str, stamp: &str, site: &str) -> String {
   let mut text = format!("v{version}");
   if let Some(hash) = commit(stamp) {
      let _ = write!(text, " \u{2022} [{hash}](<{site}/commit/{hash}>)");
   }
   if let Some(day) = built_on(stamp) {
      let _ = write!(text, " - {}", day.label());
   }
   text
}

/// Whether plugin `name` is `wanted`, an Equicord plugin name, as either
/// Equicord's port (`eq-NoRPC`) or a Cindercord plugin (`no-rpc`).
fn same_plugin(name: &str, wanted: &str) -> bool {
   crate::equicord::list::same_name(name.strip_prefix("eq-").unwrap_or(name), wanted)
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

/// Shows `text` in `channel` as a message from Cindercord only this device
/// sees, as Discord's own commands answer. False when Phoenix took no message.
#[must_use]
pub fn show_local(channel: &str, text: &str) -> bool {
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
      author:   crate::local::Author::Named("Cindercord"),
      guild_id: guild.as_deref(),
      embeds:   &embeds,
   };
   crate::local::add(channel, text, &options).is_some()
}

#[derive(Serialize)]
struct Payload<'a> {
   content:     &'a str,
   attachments: [Attachment<'a>; 1],
}

#[derive(Serialize)]
struct Attachment<'a> {
   id:       u8,
   filename: &'a str,
}

/// The message as `payload_json` and `file` as `files[0]`, named `filename`.
fn multipart(content: &str, file: &str, filename: &str) -> Result<Vec<u8>, String> {
   let payload = serde_json::to_string(&Payload {
      content,
      attachments: [Attachment { id: 0, filename }],
   })
   .map_err(|err| err.to_string())?;
   Ok(format!(
      "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: \
       application/json\r\n\r\n{payload}\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; \
       name=\"files[0]\"; filename=\"{filename}\"\r\nContent-Type: \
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
   fn shows_what_it_is_built_on() {
      let (version, stamp) = SUNBIRD.trim().split_once(' ').unwrap();
      assert!(version.starts_with(|c: char| c.is_ascii_digit()));
      assert!(commit(stamp).is_some() && built_on(stamp).is_some());

      let text = summary_of(&[]);
      for line in [
         "**Sunbird**: v",
         "**Equicord**: v",
         "**Plugins**: 0 of 0 on",
      ] {
         assert!(text.contains(line), "{line} not in {text}");
      }
      assert_eq!(
         release("1.2.3", "20261122-146126e", "https://x"),
         "v1.2.3 \u{2022} [146126e](<https://x/commit/146126e>) - Nov 22, 2026"
      );
      assert_eq!(release("1.2.3", "unknown", "https://x"), "v1.2.3");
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

   fn plugin(name: &str, stock: bool) -> Listed {
      Listed {
         name: name.to_owned(),
         stock,
      }
   }

   #[test]
   fn lists_plugins_like_equicord() {
      let text = plugin_text(&[
         plugin("ImageLink", true),
         plugin("ILoveSpam", true),
         plugin("ImageLink", true),
         plugin("MyThing", false),
      ]);
      assert_eq!(
         text,
         format!(
            "**Enabled Plugins (2):**\n```\nILoveSpam, ImageLink\n```\n**Enabled UserPlugins \
             (1):**\n```\nMyThing\n```\n{}",
            footer()
         )
      );
      assert_eq!(
         plugin_list(&[plugin("A", true)]),
         PluginList::Text(format!("**Enabled Plugins (1):**\n```\nA\n```\n{}", footer()))
      );
      assert_eq!(
         plugin_text(&[plugin("Mine", false)]),
         format!(
            "**Enabled Plugins (0)**\n**Enabled UserPlugins (1):**\n```\nMine\n```\n{}",
            footer()
         )
      );
      let listed = |count: usize| {
         (0..count)
            .map(|index| plugin(&format!("P{index}"), true))
            .collect::<Vec<_>>()
      };
      assert!(matches!(plugin_list(&listed(150)), PluginList::Text(_)));
      let many = listed(500);
      let PluginList::File(file) = plugin_list(&many) else {
         panic!("a long list goes out as a file");
      };
      assert!(file.starts_with("Enabled Stock Plugins (500):\n  - P0\n"));
      assert!(file.contains("Total Enabled Plugins: 500"));
   }

   #[test]
   fn names_plugins_like_equicord() {
      for (name, shown) in [
         ("advanced-permissions", "AdvancedPermissions"),
         ("pin-dms", "PinDMs"),
         ("xs-overlay", "XSOverlay"),
         ("quest-runner", "QuestRunner"),
         ("greet-sticker-picker-plus", "GreetStickerPicker+"),
         ("custom-rpc-share", "CustomRPCShare"),
         ("youtube-description", "YouTubeDescription"),
         ("fake-deafen", "Smokescreen"),
      ] {
         assert_eq!(shown_name(name), shown);
      }
      assert!(footer().starts_with("-# Using [Cindercord](<https://"));
   }

   #[test]
   fn builtins_ignore_case() {
      assert!(is_builtin("Debug-Private"));
      assert!(is_builtin("debug"));
      assert!(!is_builtin("debugger"));
      assert_eq!(builtin("Plugins-Private"), Some(Builtin::PluginsPrivate));
      assert_eq!(Builtin::PluginsPublic.name(), PLUGINS_PUBLIC);
      assert!(show(PLUGINS_PUBLIC, "1").is_err());
      assert!(show(COMMAND, "1").is_err());
   }
}
