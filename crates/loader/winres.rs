//! Links a Windows `VERSIONINFO`, and optionally a manifest and an icon, into
//! the binary being built. Defender scores unversioned binaries that inject
//! into another process as droppers. Shared by the loader's and the
//! launcher's build scripts.

use std::{
   env,
   fs,
   path::{
      Path,
      PathBuf,
   },
   process::Command,
};

#[derive(Clone, Copy)]
#[allow(dead_code, reason = "each build script uses one kind")]
pub enum Kind {
   App,
   Dll,
}

pub const PRODUCT: &str = "Cindercord";
const COPYRIGHT: &str = "GPL-3.0-only";

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;

/// Does nothing off Windows. GNU `ld` takes resources only as a COFF object,
/// so a GNU build without `windres` on `PATH` goes without them.
#[allow(dead_code, reason = "each build script uses one entry point")]
pub fn embed(kind: Kind, file_name: &str, description: &str, manifest: Option<&str>) {
   embed_with_icon(kind, file_name, description, manifest, None);
}

/// [`embed`], plus the `.ico` at `icon` (relative to the crate) as icon group
/// 1, which Explorer shows for the file. A missing icon file is skipped, and
/// the build script reruns once it appears.
pub fn embed_with_icon(
   kind: Kind,
   file_name: &str,
   description: &str,
   manifest: Option<&str>,
   icon: Option<&Path>,
) {
   println!("cargo:rerun-if-changed=build.rs");
   println!("cargo:rerun-if-changed=../loader/winres.rs");
   let icon = icon.and_then(|path| {
      if path.is_file() {
         println!("cargo:rerun-if-changed={}", path.display());
         Some(path)
      } else {
         if let Some(dir) = path.parent().filter(|dir| dir.is_dir()) {
            println!("cargo:rerun-if-changed={}", dir.display());
         }
         None
      }
   });
   if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
      return;
   }
   let version = env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
   let mut parts = [0u16; 4];
   for (part, text) in parts.iter_mut().zip(version.split('.')) {
      *part = text.parse().unwrap_or(0);
   }
   let version = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);
   let info = version_info(kind, parts, &[
      ("CompanyName", PRODUCT),
      ("FileDescription", description),
      ("FileVersion", &version),
      ("InternalName", file_name),
      ("LegalCopyright", COPYRIGHT),
      ("OriginalFilename", file_name),
      ("ProductName", PRODUCT),
      ("ProductVersion", &version),
   ]);

   // The empty entry every `.res` file starts with.
   let mut res: Vec<u8> = [0u32, 32, 0xFFFF, 0xFFFF]
      .iter()
      .flat_map(|word| word.to_le_bytes())
      .collect();
   res.resize(32, 0);
   resource(&mut res, RT_VERSION, 1, &info);
   if let Some(manifest) = manifest {
      resource(&mut res, RT_MANIFEST, 1, manifest.as_bytes());
   }
   if let Some(path) = icon {
      let ico = fs::read(path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
      match icon_resources(&ico) {
         Ok((images, group)) => {
            for (id, image) in (1u16..).zip(&images) {
               resource(&mut res, RT_ICON, id, image);
            }
            resource(&mut res, RT_GROUP_ICON, 1, &group);
         },
         Err(err) => println!("cargo:warning={}: {err}, {file_name} goes without an icon", path.display()),
      }
   }

   let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
   let res_path = out.join("resources.res");
   fs::write(&res_path, &res).expect("writing resources.res");
   let link = match kind {
      Kind::App => "cargo:rustc-link-arg-bins",
      Kind::Dll => "cargo:rustc-link-arg-cdylib",
   };
   if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
      println!("{link}={}", res_path.display());
      return;
   }
   let obj_path = out.join("resources.o");
   let converted = ["x86_64-w64-mingw32-windres", "windres"]
      .iter()
      .any(|tool| {
         Command::new(tool)
            .arg("-O")
            .arg("coff")
            .arg(&res_path)
            .arg(&obj_path)
            .status()
            .is_ok_and(|status| status.success())
      });
   if converted {
      println!("{link}={}", obj_path.display());
      if manifest.is_some() && matches!(kind, Kind::App) {
         shadow_default_manifest(&out);
      }
   } else {
      println!("cargo:warning=no windres on PATH, {file_name} goes without version info");
   }
}

/// MinGW `gcc` links its own `default-manifest.o` into every executable when
/// it finds one on its startfile path. That second `RT_MANIFEST` 1 makes `ld`
/// fail the `.rsrc` merge ("multiple non-default manifests") and leaves both
/// in the binary. An empty COFF object under the same name, in a directory
/// passed with `-B` (searched first), takes its place.
fn shadow_default_manifest(out: &Path) {
   let dir = out.join("no-default-manifest");
   fs::create_dir_all(&dir).expect("creating the no-default-manifest directory");
   // `IMAGE_FILE_HEADER` for AMD64 or i386 with no sections and no symbols,
   // then the 4-byte size of an empty string table.
   let machine: u16 = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
      Ok("x86") => 0x014C,
      Ok("aarch64") => 0xAA64,
      _ => 0x8664,
   };
   let mut stub = Vec::with_capacity(24);
   stub.extend_from_slice(&machine.to_le_bytes());
   stub.extend_from_slice(&0u16.to_le_bytes());
   stub.extend_from_slice(&0u32.to_le_bytes());
   stub.extend_from_slice(&20u32.to_le_bytes());
   stub.extend_from_slice(&0u32.to_le_bytes());
   stub.extend_from_slice(&0u16.to_le_bytes());
   stub.extend_from_slice(&0u16.to_le_bytes());
   stub.extend_from_slice(&4u32.to_le_bytes());
   fs::write(dir.join("default-manifest.o"), &stub).expect("writing default-manifest.o");
   // gcc joins the prefix and the file name as written, so it needs the
   // trailing separator.
   println!("cargo:rustc-link-arg-bins=-B{}{}", dir.display(), std::path::MAIN_SEPARATOR);
}

fn pad(bytes: &mut Vec<u8>) {
   bytes.resize(bytes.len().next_multiple_of(4), 0);
}

/// Splits an `.ico` file into its images, each an `RT_ICON`, and the
/// `RT_GROUP_ICON` directory that names them by ID 1, 2, ... in file order.
fn icon_resources(ico: &[u8]) -> Result<(Vec<Vec<u8>>, Vec<u8>), String> {
   let u16_at = |at: usize| ico.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
   let u32_at = |at: usize| {
      ico.get(at..at + 4)
         .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
   };
   if u16_at(0) != Some(0) || u16_at(2) != Some(1) {
      return Err("not an .ico file".to_owned());
   }
   let count = u16_at(4).filter(|&count| count > 0).ok_or("an .ico without images")?;
   let mut images = Vec::with_capacity(usize::from(count));
   let mut group: Vec<u8> = [0u16, 1, count].iter().flat_map(|w| w.to_le_bytes()).collect();
   for (index, id) in (0..usize::from(count)).zip(1u16..) {
      let entry = 6 + index * 16;
      let head = ico.get(entry..entry + 8).ok_or("a truncated .ico directory")?;
      let size = u32_at(entry + 8).ok_or("a truncated .ico directory")?;
      let offset = u32_at(entry + 12).ok_or("a truncated .ico directory")?;
      let start = usize::try_from(offset).map_err(|err| err.to_string())?;
      let end = start
         .checked_add(usize::try_from(size).map_err(|err| err.to_string())?)
         .ok_or("an .ico image past the end of the file")?;
      let image = ico.get(start..end).ok_or("an .ico image past the end of the file")?;
      images.push(image.to_vec());
      // `GRPICONDIRENTRY`: the `ICONDIRENTRY` with the file offset replaced
      // by the `RT_ICON` ID. Some encoders (Pillow) write 0 planes, which
      // `LoadImage` reads as no image, so that becomes 1.
      let planes = u16::from_le_bytes([head[4], head[5]]).max(1);
      group.extend_from_slice(&head[..4]);
      group.extend_from_slice(&planes.to_le_bytes());
      group.extend_from_slice(&head[6..8]);
      group.extend_from_slice(&size.to_le_bytes());
      group.extend_from_slice(&id.to_le_bytes());
   }
   Ok((images, group))
}

/// A `.res` entry with language en-US.
fn resource(res: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
   let size = u32::try_from(data.len()).expect("a resource under 4 GiB");
   let header = [
      size,
      32,
      0xFFFF | u32::from(kind) << 16,
      0xFFFF | u32::from(id) << 16,
      0,
      0x0409_0030,
      0,
      0,
   ];
   res.extend(header.iter().flat_map(|word| word.to_le_bytes()));
   res.extend_from_slice(data);
   pad(res);
}

fn utf16(text: &str) -> Vec<u8> {
   text
      .encode_utf16()
      .chain([0])
      .flat_map(u16::to_le_bytes)
      .collect()
}

/// A `VERSIONINFO` block, whose length the first field holds.
fn node(key: &str, value_len: usize, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
   let value_len = u16::try_from(value_len).expect("a short value");
   let mut out: Vec<u8> = [0, value_len, u16::from(text)]
      .iter()
      .flat_map(|word| word.to_le_bytes())
      .collect();
   out.extend(utf16(key));
   pad(&mut out);
   out.extend_from_slice(value);
   for child in children {
      pad(&mut out);
      out.extend_from_slice(child);
   }
   let len = u16::try_from(out.len()).expect("a block under 64 KiB");
   out[..2].copy_from_slice(&len.to_le_bytes());
   out
}

fn version_info(kind: Kind, parts: [u16; 4], strings: &[(&str, &str)]) -> Vec<u8> {
   let high = u32::from(parts[0]) << 16 | u32::from(parts[1]);
   let low = u32::from(parts[2]) << 16 | u32::from(parts[3]);
   let file_type = match kind {
      Kind::App => 1,
      Kind::Dll => 2,
   };
   // `VS_FIXEDFILEINFO`: signature, struct version, file and product versions,
   // flags mask and flags, `VOS_NT_WINDOWS32`, type, subtype and date.
   let fixed: Vec<u8> = [
      0xFEEF_04BD,
      0x0001_0000,
      high,
      low,
      high,
      low,
      0x3F,
      0,
      0x0004_0004,
      file_type,
      0,
      0,
      0,
   ]
   .iter()
   .flat_map(|word: &u32| word.to_le_bytes())
   .collect();
   let strings: Vec<_> = strings
      .iter()
      .map(|(key, value)| {
         let value = utf16(value);
         node(key, value.len() / 2, true, &value, &[])
      })
      .collect();
   let table = node("040904B0", 0, true, &[], &strings);
   let translation = node("Translation", 4, false, &[0x09, 0x04, 0xB0, 0x04], &[]);
   node("VS_VERSION_INFO", fixed.len(), false, &fixed, &[
      node("StringFileInfo", 0, true, &[], &[table]),
      node("VarFileInfo", 0, true, &[], &[translation]),
   ])
}
