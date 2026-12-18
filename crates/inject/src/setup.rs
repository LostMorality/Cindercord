//! First start on a PC without Discord Phoenix: downloads the build the
//! release's `discord.json` pins for this computer, checks its size and
//! SHA-256, and unpacks it into `%LOCALAPPDATA%\Cindercord\discord\<version>`,
//! where [`crate::discord::apply`] moves it into place like any staged update.

use std::{
   fs::{
      self,
      File,
   },
   io::BufReader,
   path::{
      Component,
      Path,
      PathBuf,
   },
   time::Duration,
};

use misstep::{
   OptionExt as _,
   ResultExt as _,
};

/// Discord's package is about 230 MB; anything far past that is not one.
const MAX_SIZE: u64 = 1 << 30;

/// The Discord build `discord.json` pins for one platform.
#[derive(Debug, PartialEq, Eq)]
pub struct Distro {
   pub version: String,
   url:         String,
   sha256:      [u8; 32],
   pub size:    u64,
}

/// What [`fetch`] is doing, for the progress dialog.
pub enum Step {
   Downloading { done: u64, total: u64 },
   Checking,
   Unpacking,
}

/// The build `pins` (`discord.json`) names for `platform`
/// (`windows-x86_64`), whose package must come from Discord's download host,
/// or from `site` when that is a local test server.
pub fn pinned(pins: &str, platform: &str, site: &str) -> misstep::Result<Distro> {
   let pins: serde_json::Value = serde_json::from_str(pins).context("discord.json is not valid")?;
   let entry = pins
      .get("distros")
      .and_then(|distros| distros.get(platform))
      .with_context(|| format!("discord.json pins no Discord for {platform}"))?;
   let text = |key: &str| {
      entry
         .get(key)
         .and_then(serde_json::Value::as_str)
         .with_context(|| format!("discord.json's {platform} entry has no {key}"))
   };
   let version = text("version")?.to_owned();
   if version.is_empty() || !version.split('.').all(|part| part.parse::<u32>().is_ok()) {
      misstep::bail!("discord.json's {platform} version {version:?} is not a version");
   }
   let url = text("url")?.to_owned();
   if !allowed(&url, site, platform) {
      misstep::bail!("discord.json's {platform} package {url} is not a Discord download");
   }
   let sha256 = parse_hex(text("sha256")?)
      .with_context(|| format!("discord.json's {platform} SHA-256 is not 64 hex digits"))?;
   let length = entry
      .get("size")
      .and_then(serde_json::Value::as_u64)
      .filter(|&size| size > 0 && size <= MAX_SIZE)
      .with_context(|| format!("discord.json's {platform} size is missing or invalid"))?;
   Ok(Distro {
      version,
      url,
      sha256,
      size: length,
   })
}

/// Discord's download host, or a local test site serving its own packages,
/// and a package built for `platform`.
fn allowed(url: &str, site: &str, platform: &str) -> bool {
   let arch = if platform.ends_with("aarch64") {
      "arm64"
   } else {
      "x64"
   };
   if !url.contains(&format!("/win/{arch}/")) {
      return false;
   }
   if site.starts_with("http://")
      && let Some(path) = url.strip_prefix(site.trim_end_matches('/'))
   {
      return path.starts_with("/distro/phoenix/");
   }
   let Some((host, path)) = url
      .strip_prefix("https://")
      .and_then(|rest| rest.split_once('/'))
   else {
      return false;
   };
   host.ends_with(".dl2.discordapp.net")
      && !host.contains(['@', ':'])
      && path.starts_with("distro/phoenix/")
}

fn parse_hex(hex: &str) -> Option<[u8; 32]> {
   if hex.len() != 64 || !hex.is_ascii() {
      return None;
   }
   let mut out = [0u8; 32];
   for (byte, pair) in out.iter_mut().zip(hex.as_bytes().chunks(2)) {
      *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
   }
   Some(out)
}

/// Downloads, checks and unpacks `distro` into `home\discord\<version>`,
/// telling `step` what it does; an error from `step` cancels. Returns the
/// unpacked folder. Leaves nothing behind when it fails.
pub fn fetch(
   distro: &Distro,
   home: &Path,
   step: &dyn Fn(Step) -> misstep::Result<()>,
) -> misstep::Result<PathBuf> {
   let dir = home.join("discord");
   fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
   let package = dir.join(format!("{}.distro", distro.version));
   let partial = dir.join(format!("{}.partial", distro.version));
   let ready = dir.join(&distro.version);
   let fetched = (|| {
      step(Step::Downloading {
         done:  0,
         total: distro.size,
      })?;
      crate::http::download_large(
         &distro.url,
         &package,
         Duration::from_hours(1),
         usize::try_from(distro.size).unwrap_or(usize::MAX),
         |done| {
            step(Step::Downloading {
               done,
               total: distro.size,
            })
         },
      )
      .context("downloading Discord")?;
      step(Step::Checking)?;
      let bytes = fs::read(&package).context("reading the download")?;
      if bytes.len() as u64 != distro.size {
         misstep::bail!(
            "the download is {} bytes, discord.json says {}",
            bytes.len(),
            distro.size
         );
      }
      if crate::manifest::sha256(&bytes).is_none_or(|sha| sha != distro.sha256) {
         misstep::bail!("the download's SHA-256 is not the one discord.json lists");
      }
      drop(bytes);
      step(Step::Unpacking)?;
      let _ = fs::remove_dir_all(&partial);
      unpack(&package, &partial)?;
      if crate::discord::phoenix(&partial).is_none() {
         misstep::bail!("the package holds no Discord Phoenix");
      }
      let _ = fs::remove_dir_all(&ready);
      fs::rename(&partial, &ready).context("moving the unpacked Discord into place")?;
      Ok(ready.clone())
   })();
   let _ = fs::remove_file(&package);
   if fetched.is_err() {
      let _ = fs::remove_dir_all(&partial);
   }
   fetched
}

/// Unpacks the `files/` part of a Brotli-compressed tar into `to`, skipping
/// anything that would land outside it.
fn unpack(package: &Path, to: &Path) -> misstep::Result<()> {
   let file = File::open(package).context("opening the download")?;
   let reader = brotli_decompressor::Decompressor::new(BufReader::new(file), 1 << 16);
   let mut archive = tar::Archive::new(reader);
   let unpacked = (|| -> std::io::Result<()> {
      for entry in archive.entries()? {
         let mut entry = entry?;
         if !entry.header().entry_type().is_file() {
            continue;
         }
         let path = entry.path()?.into_owned();
         let Ok(rel) = path.strip_prefix("files") else {
            continue;
         };
         if rel.as_os_str().is_empty()
            || !rel
               .components()
               .all(|part| matches!(part, Component::Normal(_)))
         {
            continue;
         }
         let dest = to.join(rel);
         if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
         }
         entry.unpack(&dest)?;
      }
      Ok(())
   })();
   Ok(unpacked.context("unpacking Discord's package")?)
}

#[cfg(test)]
mod tests {
   use std::{
      io::{
         Read as _,
         Write as _,
      },
      net::TcpListener,
      thread,
   };

   use super::*;

   const PLATFORM: &str = "windows-x86_64";

   /// A Brotli stream of uncompressed meta-blocks holding `data`.
   fn brotli_stored(data: &[u8]) -> Vec<u8> {
      struct Bits {
         out:  Vec<u8>,
         used: u32,
      }
      impl Bits {
         fn put(&mut self, value: u32, count: u32) {
            for bit in 0..count {
               if self.used.is_multiple_of(8) {
                  self.out.push(0);
               }
               if value >> bit & 1 == 1 {
                  *self.out.last_mut().unwrap() |= 1 << (self.used % 8);
               }
               self.used += 1;
            }
         }
         fn align(&mut self) {
            self.used = self.used.next_multiple_of(8);
         }
      }
      let mut bits = Bits {
         out:  Vec::new(),
         used: 0,
      };
      // WBITS 16.
      bits.put(0, 1);
      for chunk in data.chunks(1 << 16) {
         // Not last, 4 nibbles, length - 1, uncompressed.
         bits.put(0, 1);
         bits.put(0, 2);
         bits.put(u32::try_from(chunk.len() - 1).unwrap(), 16);
         bits.put(1, 1);
         bits.align();
         bits.out.extend_from_slice(chunk);
         bits.used = u32::try_from(bits.out.len() * 8).unwrap();
      }
      // Last and empty.
      bits.put(1, 1);
      bits.put(1, 1);
      bits.out
   }

   fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
      let mut builder = tar::Builder::new(Vec::new());
      for (path, data) in files {
         // Written by hand, since `set_path` refuses the `..` entry.
         let mut header = tar::Header::new_gnu();
         header.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
         header.set_size(data.len() as u64);
         header.set_mode(0o644);
         header.set_cksum();
         builder.append(&header, *data).unwrap();
      }
      brotli_stored(&builder.into_inner().unwrap())
   }

   /// Serves `body` for every request on a local port, `count` times.
   fn serve(body: Vec<u8>, count: usize) -> String {
      let listener = TcpListener::bind("127.0.0.1:0").unwrap();
      let site = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
      thread::spawn(move || {
         for stream in listener.incoming().take(count) {
            let mut stream = stream.unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = write!(
               stream,
               "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
               body.len()
            );
            let _ = stream.write_all(&body);
         }
      });
      site
   }

   fn pins(origin: &str, sha: &str, length: usize) -> String {
      format!(
         r#"{{"distros": {{"{PLATFORM}": {{"version": "2.0.100825", "url": "{origin}/distro/phoenix/development/win/x64/2.0.100825/full.distro", "sha256": "{sha}", "size": {length}}}}}}}"#
      )
   }

   fn hex(bytes: &[u8]) -> String {
      use std::fmt::Write as _;
      bytes.iter().fold(String::new(), |mut out, byte| {
         let _ = write!(out, "{byte:02x}");
         out
      })
   }

   fn temp(name: &str) -> PathBuf {
      let dir =
         std::env::temp_dir().join(format!("cindercord-setup-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&dir);
      dir
   }

   #[test]
   fn reads_the_pin() {
      let site = "https://github.com/x/y/releases/latest/download";
      let real = pins(
         "https://development.dl2.discordapp.net",
         &"ab".repeat(32),
         230_097_030,
      );
      let distro = pinned(&real, PLATFORM, site).unwrap();
      assert_eq!(distro.version, "2.0.100825");
      assert_eq!(distro.size, 230_097_030);
      assert!(pinned(&real, "windows-aarch64", site).is_err());
   }

   #[test]
   fn refuses_other_hosts_and_platforms() {
      let site = "https://github.com/x/y/releases/latest/download";
      let sha = "ab".repeat(32);
      for host in [
         "https://evil.example",
         "http://development.dl2.discordapp.net",
         "https://dl2.discordapp.net.evil.example",
         "http://127.0.0.1:9",
      ] {
         assert!(
            pinned(&pins(host, &sha, 10), PLATFORM, site).is_err(),
            "{host}"
         );
      }
      let arm =
         pins("https://development.dl2.discordapp.net", &sha, 10).replace("/x64/", "/arm64/");
      assert!(pinned(&arm, PLATFORM, site).is_err());
      assert!(
         pinned(
            &pins("https://development.dl2.discordapp.net", "zz", 10),
            PLATFORM,
            site
         )
         .is_err()
      );
   }

   #[test]
   fn downloads_checks_and_unpacks() {
      let body = package(&[
         ("files/DiscordDevelopment.exe", b"exe"),
         ("files/discord_media.exe", b"media"),
         ("files/../escape.txt", b"no"),
         ("files/sub/data.bin", &vec![7u8; 70_000]),
      ]);
      let sha = hex(&crate::manifest::sha256(&body).unwrap());
      let length = body.len();
      let site = serve(body, 1);
      let distro = pinned(&pins(&site, &sha, length), PLATFORM, &site).unwrap();
      let home = temp("ok");
      let ready = fetch(&distro, &home, &|_| Ok(())).unwrap();
      assert_eq!(ready, home.join(r"discord\2.0.100825"));
      assert_eq!(fs::read(ready.join("discord_media.exe")).unwrap(), b"media");
      assert_eq!(fs::read(ready.join(r"sub\data.bin")).unwrap().len(), 70_000);
      assert!(!home.join(r"discord\escape.txt").exists());
      assert!(!home.join(r"discord\2.0.100825.distro").exists());
      let app = home.join("app");
      crate::discord::apply(&home, &app).unwrap();
      assert!(crate::discord::phoenix(&app).is_some());
      fs::remove_dir_all(&home).unwrap();
   }

   #[test]
   fn a_wrong_hash_leaves_nothing() {
      let body = package(&[("files/discord_media.exe", b"media")]);
      let length = body.len();
      let site = serve(body, 1);
      let distro = pinned(&pins(&site, &"00".repeat(32), length), PLATFORM, &site).unwrap();
      let home = temp("bad");
      let err = fetch(&distro, &home, &|_| Ok(())).unwrap_err();
      assert!(format!("{err:#}").contains("SHA-256"), "{err:#}");
      assert_eq!(fs::read_dir(home.join("discord")).unwrap().count(), 0);
      fs::remove_dir_all(&home).unwrap();
   }

   #[test]
   fn cancel_stops_the_download() {
      let body = package(&[("files/discord_media.exe", &vec![1u8; 200_000])]);
      let sha = hex(&crate::manifest::sha256(&body).unwrap());
      let length = body.len();
      let site = serve(body, 1);
      let distro = pinned(&pins(&site, &sha, length), PLATFORM, &site).unwrap();
      let home = temp("cancel");
      let cancel = |step: Step| {
         match step {
            Step::Downloading { done, .. } if done > 0 => misstep::bail!("canceled"),
            _ => Ok(()),
         }
      };
      assert!(fetch(&distro, &home, &cancel).is_err());
      assert_eq!(fs::read_dir(home.join("discord")).unwrap().count(), 0);
      fs::remove_dir_all(&home).unwrap();
   }
}
