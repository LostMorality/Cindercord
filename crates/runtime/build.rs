//! Bakes two versions into the build.
//!
//! `PHOENIX_VERSION` is the commit's UTC date and short hash,
//! `2026.11.22.2049-146126e`, so versions sort by date. Updates compare it,
//! and the release feed's `loader` field carries it. Nix builds have no git and
//! pass the same in `SUNBIRD_VERSION`. With neither it is `0`, older than any
//! release. A prerelease build (`SUNBIRD_PRERELEASE`, the workflow's run
//! number, or the commit time under Nix) appends `-pre.<run>`, so it never
//! matches a stable build or another prerelease run, and the launchers and
//! `update::Channel::of_build` can tell which channel it is.
//!
//! `CINDERCORD_STAMP` is what the settings page shows, `20261122-146126e`:
//! the commit's UTC day and short hash, with `-dirty` when tracked files
//! differ from the commit or there are untracked files under `crates/`, since
//! that source is not at the commit. `CINDERCORD_SOURCE_REF` (a tag or commit)
//! replaces the hash for builds made outside a checkout, dated by
//! `SOURCE_DATE_EPOCH` or the build time. Without either it is `unknown`.

use std::{
   env,
   process::Command,
   time::{
      SystemTime,
      UNIX_EPOCH,
   },
};

#[path = "../platform.rs"] mod platform;

fn main() {
   platform::aliases();
   // Moves on every commit, checkout and reset; the index on staging.
   for file in ["logs/HEAD", "index"] {
      let path = format!("../../.git/{file}");
      if std::path::Path::new(&path).exists() {
         println!("cargo:rerun-if-changed={path}");
      }
   }
   // Any rerun-if-changed turns off cargo's own source watching, so the Rust
   // sources are watched here too, or the `-dirty` flag goes stale after an
   // unstaged edit, a new file under `crates/`, or a `git checkout -- .`.
   // Directories are scanned recursively, so `web/` and `plugins/` stay out:
   // bundling plugins rewrites files there on every dev iteration. Unstaged
   // edits outside these paths only refresh the stamp on the next real rebuild.
   if let Some(top) = git(&["rev-parse", "--show-toplevel"]).filter(|top| !top.is_empty()) {
      for entry in ["crates", "wit", "Cargo.toml", "Cargo.lock"] {
         println!("cargo:rerun-if-changed={top}/{entry}");
      }
   }
   println!("cargo:rerun-if-env-changed=SUNBIRD_VERSION");
   println!("cargo:rerun-if-env-changed=SUNBIRD_PRERELEASE");
   println!("cargo:rerun-if-env-changed=CINDERCORD_SOURCE_REF");
   println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");

   let version = env::var("SUNBIRD_VERSION")
      .ok()
      .filter(|version| !version.is_empty())
      .or_else(|| {
         git(&[
            "log",
            "-1",
            "--no-show-signature",
            "--format=%cd-%h",
            "--date=format-local:%Y.%m.%d.%H%M",
         ])
         .filter(|version| !version.is_empty())
      })
      .unwrap_or_else(|| "0".to_owned());
   let version = match env::var("SUNBIRD_PRERELEASE") {
      Ok(run) if !run.is_empty() => {
         // The site reads the version back with `[\w.-]+` and the stepping
         // stone loaders keep a 47-byte slot for it.
         assert!(
            run.len() <= 10 && run.bytes().all(|byte| byte.is_ascii_digit()),
            "SUNBIRD_PRERELEASE must be a run number, not {run:?}"
         );
         format!("{version}-pre.{run}")
      },
      _ => version,
   };
   println!("cargo:rustc-env=PHOENIX_VERSION={version}");

   let stamp = given_ref()
      .or_else(tree_stamp)
      .unwrap_or_else(|| "unknown".to_owned());
   println!("cargo:rustc-env=CINDERCORD_STAMP={stamp}");
}

/// The stamp for `CINDERCORD_SOURCE_REF`, when it is set.
fn given_ref() -> Option<String> {
   let name = env::var("CINDERCORD_SOURCE_REF").ok()?;
   let name = name.trim();
   if name.is_empty() {
      return None;
   }
   assert!(
      valid_ref(name),
      "CINDERCORD_SOURCE_REF={name:?} is not a tag or commit: letters, digits, `.`, `_` and \
       `-`, starting with a letter or digit"
   );
   let secs = env::var("SOURCE_DATE_EPOCH")
      .ok()
      .and_then(|secs| secs.trim().parse::<u64>().ok())
      .unwrap_or_else(|| {
         SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
      });
   Some(format!("{}-{name}", day(secs)))
}

/// The stamp of the checkout this build runs in.
fn tree_stamp() -> Option<String> {
   let dated = git(&[
      "log",
      "-1",
      "--no-show-signature",
      "--format=%cd-%h",
      "--date=format-local:%Y%m%d",
   ])
   .filter(|dated| !dated.is_empty())?;
   let changed = git(&["status", "--porcelain", "--untracked-files=no"]);
   let added = git(&[
      "ls-files",
      "--others",
      "--exclude-standard",
      "--",
      ":(top)crates",
   ]);
   let clean = matches!(
      (changed, added),
      (Some(changed), Some(added)) if changed.is_empty() && added.is_empty()
   );
   Some(if clean {
      dated
   } else {
      format!("{dated}-dirty")
   })
}

fn valid_ref(name: &str) -> bool {
   name.len() <= 64
      && name.starts_with(|c: char| c.is_ascii_alphanumeric())
      && name
         .chars()
         .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `secs` since the epoch as a UTC `YYYYMMDD`.
fn day(secs: u64) -> String {
   let days = i64::try_from(secs / 86_400).unwrap_or(0);
   // Howard Hinnant's days-to-civil.
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z - era * 146_097;
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let d = doy - (153 * mp + 2) / 5 + 1;
   let m = if mp < 10 { mp + 3 } else { mp - 9 };
   let y = yoe + era * 400 + i64::from(m <= 2);
   format!("{y:04}{m:02}{d:02}")
}

/// What `git args` prints, trimmed, or `None` when it fails.
fn git(args: &[&str]) -> Option<String> {
   Command::new("git")
      .args(args)
      .env("TZ", "UTC0")
      .output()
      .ok()
      .filter(|output| output.status.success())
      .and_then(|output| String::from_utf8(output.stdout).ok())
      .map(|text| text.trim().to_owned())
}
