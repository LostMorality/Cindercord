//! `latest.json`, the release feed's manifest: Sunbird's `version.json`
//! fields plus a SHA-256 and a size for every asset. Nothing the launcher
//! downloads is used unless both match.

use std::{
   collections::BTreeMap,
   ffi::c_void,
   fmt::Write as _,
   ptr,
};

use misstep::{
   OptionExt as _,
   ResultExt as _,
};

#[derive(serde::Deserialize)]
pub struct Manifest {
   pub loader:    String,
   #[serde(default)]
   loader_crcs:   BTreeMap<String, u32>,
   #[serde(default)]
   launcher_crcs: BTreeMap<String, u32>,
   sha256:        BTreeMap<String, String>,
   size:          BTreeMap<String, u64>,
}

/// What a downloaded asset must be.
#[derive(Debug, PartialEq, Eq)]
pub struct Expected {
   sha256: [u8; 32],
   size:   u64,
   crc:    Option<u32>,
}

impl Manifest {
   pub fn parse(text: &str) -> misstep::Result<Self> {
      let manifest: Self = serde_json::from_str(text).context("latest.json is not valid")?;
      if manifest.loader.trim().is_empty() {
         misstep::bail!("latest.json names no loader version");
      }
      Ok(manifest)
   }

   /// The checks `latest.json` lists for `asset`, which needs both a SHA-256
   /// and a size. A CRC-32 in `loader_crcs` or `launcher_crcs` is checked too.
   pub fn expected(&self, asset: &str) -> misstep::Result<Expected> {
      let hex = self
         .sha256
         .get(asset)
         .with_context(|| format!("latest.json lists no SHA-256 for {asset}"))?;
      let sha256 = parse_hex(hex)
         .with_context(|| format!("latest.json's SHA-256 for {asset} is not 64 hex digits"))?;
      let size = *self
         .size
         .get(asset)
         .with_context(|| format!("latest.json lists no size for {asset}"))?;
      let crc = self
         .loader_crcs
         .get(asset)
         .or_else(|| self.launcher_crcs.get(asset))
         .copied();
      Ok(Expected { sha256, size, crc })
   }
}

impl Expected {
   /// Why `bytes` are not this asset, or `Ok` when they are.
   pub fn check(&self, bytes: &[u8]) -> Result<(), String> {
      if bytes.len() as u64 != self.size {
         return Err(format!(
            "it is {} bytes, not the {} latest.json lists",
            bytes.len(),
            self.size
         ));
      }
      let actual = sha256(bytes).ok_or("Windows couldn't compute its SHA-256")?;
      if actual != self.sha256 {
         return Err(format!(
            "its SHA-256 is {}, not the {} latest.json lists",
            to_hex(&actual),
            to_hex(&self.sha256)
         ));
      }
      if let Some(crc) = self.crc
         && crc32fast::hash(bytes) != crc
      {
         return Err("its CRC-32 is not the one latest.json lists".to_owned());
      }
      Ok(())
   }

   pub fn matches(&self, bytes: &[u8]) -> bool {
      self.check(bytes).is_ok()
   }
}

fn parse_hex(hex: &str) -> Option<[u8; 32]> {
   let hex = hex.as_bytes();
   if hex.len() != 64 {
      return None;
   }
   let mut out = [0u8; 32];
   for (byte, pair) in out.iter_mut().zip(hex.as_chunks::<2>().0) {
      let digit = |c: u8| char::from(c).to_digit(16);
      *byte = u8::try_from(digit(pair[0])? << 4 | digit(pair[1])?).ok()?;
   }
   Some(out)
}

pub fn to_hex(bytes: &[u8]) -> String {
   bytes
      .iter()
      .fold(String::with_capacity(64), |mut out, byte| {
         let _ = write!(out, "{byte:02x}");
         out
      })
}

/// `BCRYPT_SHA256_ALG_HANDLE`, a pseudo-handle Windows 10 and later accept
/// without opening a provider.
const SHA256_ALGORITHM: usize = 0x41;

#[link(name = "bcrypt")]
unsafe extern "system" {
   fn BCryptCreateHash(
      algorithm: *mut c_void,
      hash: *mut *mut c_void,
      object: *mut u8,
      object_len: u32,
      secret: *const u8,
      secret_len: u32,
      flags: u32,
   ) -> i32;
   fn BCryptHashData(hash: *mut c_void, input: *const u8, len: u32, flags: u32) -> i32;
   fn BCryptFinishHash(hash: *mut c_void, output: *mut u8, len: u32, flags: u32) -> i32;
   fn BCryptDestroyHash(hash: *mut c_void) -> i32;
}

/// `bytes`' SHA-256 through Windows' CNG, so no hashing crate ships in the
/// launcher.
pub fn sha256(bytes: &[u8]) -> Option<[u8; 32]> {
   let mut hash = ptr::null_mut();
   // SAFETY: a pseudo-handle CNG accepts for every call, and `hash` receives
   // an object CNG allocates, destroyed below.
   let created = unsafe {
      BCryptCreateHash(
         ptr::without_provenance_mut(SHA256_ALGORITHM),
         &raw mut hash,
         ptr::null_mut(),
         0,
         ptr::null(),
         0,
         0,
      )
   };
   if created < 0 {
      return None;
   }
   let mut out = [0u8; 32];
   let hashed = bytes
      .chunks(1 << 30)
      .all(|chunk| {
         // SAFETY: a live hash object and a chunk under 4 GiB.
         unsafe {
            BCryptHashData(
               hash,
               chunk.as_ptr(),
               u32::try_from(chunk.len()).unwrap_or(u32::MAX),
               0,
            ) >= 0
         }
      })
      // SAFETY: a live hash object and a 32-byte output for SHA-256.
      && unsafe { BCryptFinishHash(hash, out.as_mut_ptr(), 32, 0) } >= 0;
   // SAFETY: created above and destroyed once.
   unsafe { BCryptDestroyHash(hash) };
   hashed.then_some(out)
}

#[cfg(test)]
mod tests {
   use super::*;

   const EXE: &str = "Cindercord-windows-x86_64.exe";
   const DLL: &str = "phoenix-windows-x86_64.dll";

   fn manifest(body: &[u8]) -> String {
      format!(
         r#"{{
  "loader": "2026.12.05.1200-abcdef0",
  "loader_crcs": {{ "{DLL}": {crc} }},
  "launcher_crcs": {{ "{EXE}": 1 }},
  "plugins": {{ "show-me-your-name": 3191855056 }},
  "wasm_plugins": {{ "view-raw": 2580904292 }},
  "sha256": {{ "{DLL}": "{sha}", "{EXE}": "{zeros}" }},
  "size": {{ "{DLL}": {len}, "{EXE}": 3 }}
}}"#,
         crc = crc32fast::hash(body),
         sha = to_hex(&sha256(body).unwrap()),
         zeros = "0".repeat(64),
         len = body.len(),
      )
   }

   #[test]
   fn hashes_with_sha256() {
      assert_eq!(
         to_hex(&sha256(b"").unwrap()),
         "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
      );
      assert_eq!(
         to_hex(&sha256(b"abc").unwrap()),
         "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
      );
   }

   #[test]
   fn parses_latest_json() {
      let body = b"MZ loader phoenix-version:1";
      let parsed = Manifest::parse(&manifest(body)).unwrap();
      assert_eq!(parsed.loader, "2026.12.05.1200-abcdef0");
      let dll = parsed.expected(DLL).unwrap();
      assert_eq!(dll.size, body.len() as u64);
      assert_eq!(dll.crc, Some(crc32fast::hash(body)));
      let exe = parsed.expected(EXE).unwrap();
      assert_eq!((exe.sha256, exe.size, exe.crc), ([0; 32], 3, Some(1)));
      assert!(parsed.expected("phoenix-windows-aarch64.dll").is_err());
   }

   #[test]
   fn requires_sha256_and_size() {
      for broken in [
         r#"{"loader": "1", "size": {}}"#,
         r#"{"loader": "1", "sha256": {}}"#,
         r#"{"sha256": {}, "size": {}}"#,
         r#"{"loader": " ", "sha256": {}, "size": {}}"#,
         "<html>not json</html>",
      ] {
         assert!(Manifest::parse(broken).is_err(), "{broken}");
      }
      let only_hash = Manifest::parse(&format!(
         r#"{{"loader": "1", "sha256": {{"{DLL}": "{}"}}, "size": {{}}}}"#,
         "a".repeat(64)
      ))
      .unwrap();
      assert!(only_hash.expected(DLL).is_err());
      for hex in ["abc", &"g".repeat(64), &"a".repeat(65)] {
         let bad = Manifest::parse(&format!(
            r#"{{"loader": "1", "sha256": {{"{DLL}": "{hex}"}}, "size": {{"{DLL}": 1}}}}"#
         ))
         .unwrap();
         assert!(bad.expected(DLL).is_err(), "{hex}");
      }
   }

   #[test]
   fn checks_sha256_and_size() {
      let body = b"MZ loader phoenix-version:1";
      let expected = Manifest::parse(&manifest(body))
         .unwrap()
         .expected(DLL)
         .unwrap();
      assert!(expected.matches(body));
      // One byte flipped: same size, other hash.
      let mut flipped = body.to_vec();
      flipped[5] ^= 1;
      assert!(expected.check(&flipped).unwrap_err().contains("SHA-256"));
      // Cut short, as a dropped connection leaves it.
      assert!(expected.check(&body[..10]).unwrap_err().contains("bytes"));
      // Right hash and size, wrong CRC-32 in the manifest.
      let wrong_crc = Expected {
         crc: Some(0),
         ..expected
      };
      assert!(wrong_crc.check(body).unwrap_err().contains("CRC-32"));
      let no_crc = Expected {
         crc: None,
         ..wrong_crc
      };
      assert!(no_crc.matches(body));
   }
}
