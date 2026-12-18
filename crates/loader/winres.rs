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

/// Does nothing off Windows. MSVC links the `.res` file, and GNU `ld`, which
/// takes resources only as a COFF object, gets one written here, so no build
/// depends on `windres` being installed.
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

   let mut resources = vec![(RT_VERSION, 1, info)];
   if let Some(manifest) = manifest {
      resources.push((RT_MANIFEST, 1, manifest.as_bytes().to_vec()));
   }
   if let Some(path) = icon {
      let ico = fs::read(path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
      match icon_resources(&ico) {
         Ok((images, group)) => {
            for (id, image) in (1u16..).zip(images) {
               resources.push((RT_ICON, id, image));
            }
            resources.push((RT_GROUP_ICON, 1, group));
         },
         Err(err) => {
            println!("cargo:warning={}: {err}, {file_name} goes without an icon", path.display());
         },
      }
   }
   // Sorted by type, then ID, as a resource directory must be.
   resources.sort_by_key(|&(kind, id, _)| (kind, id));

   let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
   let link = match kind {
      Kind::App => "cargo:rustc-link-arg-bins",
      Kind::Dll => "cargo:rustc-link-arg-cdylib",
   };
   let path = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
      let path = out.join("resources.res");
      fs::write(&path, res(&resources)).expect("writing resources.res");
      path
   } else {
      let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("cargo sets CARGO_CFG_TARGET_ARCH");
      let path = out.join("resources.o");
      fs::write(&path, coff(&arch, &resources)).expect("writing resources.o");
      if manifest.is_some() && matches!(kind, Kind::App) {
         shadow_default_manifest(&out);
      }
      path
   };
   println!("{link}={}", path.display());
}

/// A `.res` file holding `resources`.
fn res(resources: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
   // The empty entry every `.res` file starts with.
   let mut res: Vec<u8> = [0u32, 32, 0xFFFF, 0xFFFF]
      .iter()
      .flat_map(|word| word.to_le_bytes())
      .collect();
   res.resize(32, 0);
   for (kind, id, data) in resources {
      resource(&mut res, *kind, *id, data);
   }
   res
}

/// The COFF `(machine, RVA relocation type)` for Rust target arch `arch`.
fn coff_machine(arch: &str) -> (u16, u16) {
   match arch {
      "x86_64" => (0x8664, 3),
      "aarch64" => (0xAA64, 2),
      "x86" => (0x014C, 7),
      other => panic!("no COFF machine for {other}"),
   }
}

/// Each type with how many resources it holds, in order.
fn resource_types(resources: &[(u16, u16, Vec<u8>)]) -> Vec<(u16, usize)> {
   let mut types: Vec<(u16, usize)> = Vec::new();
   for (kind, _, _) in resources {
      match types.last_mut() {
         Some((last, count)) if last == kind => *count += 1,
         _ => types.push((*kind, 1)),
      }
   }
   types
}

/// A resource directory header for `entries` id entries.
fn directory_header(section: &mut Vec<u8>, entries: usize) {
   section.extend([0u8; 12]);
   section.extend(0u16.to_le_bytes());
   section.extend(
      u16::try_from(entries)
         .expect("a few resources")
         .to_le_bytes(),
   );
}

/// A COFF object with one `.rsrc` section holding `resources`, each with
/// language en-US, as `windres -O coff` writes it. `resources` are sorted by
/// type, then ID.
fn coff(arch: &str, resources: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
   const HEADER: usize = 20;
   const SECTION: usize = 40;
   const DIRECTORY: usize = 16;
   const ENTRY: usize = 8;
   const DATA_ENTRY: usize = 16;
   const SUBDIRECTORY: u32 = 0x8000_0000;
   // `IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ`.
   const CHARACTERISTICS: u32 = 0x4000_0040;
   const STATIC: u8 = 3;
   let (machine, rva_relocation) = coff_machine(arch);
   let types = resource_types(resources);
   let count = resources.len();
   let directory = |entries: usize| DIRECTORY + entries * ENTRY;
   // The type directory, then a name directory per type, then a language
   // directory per resource, then the data entries, then the data.
   let names_at = directory(types.len());
   let languages_at = names_at
      + types
         .iter()
         .map(|&(_, entries)| directory(entries))
         .sum::<usize>();
   let entries_at = languages_at + count * directory(1);
   let mut data_at = entries_at + count * DATA_ENTRY;
   let mut section = Vec::new();
   let header = directory_header;
   let u32_at = |at: usize| u32::try_from(at).expect("a resource section under 4 GiB");

   header(&mut section, types.len());
   let mut next_names = names_at;
   for &(kind, entries) in &types {
      section.extend(u32::from(kind).to_le_bytes());
      section.extend((u32_at(next_names) | SUBDIRECTORY).to_le_bytes());
      next_names += directory(entries);
   }
   let mut index = 0;
   for &(_, entries) in &types {
      header(&mut section, entries);
      for (_, id, _) in &resources[index..index + entries] {
         section.extend(u32::from(*id).to_le_bytes());
         section.extend((u32_at(languages_at + index * directory(1)) | SUBDIRECTORY).to_le_bytes());
         index += 1;
      }
   }
   for index in 0..count {
      header(&mut section, 1);
      section.extend(0x0409u32.to_le_bytes());
      section.extend(u32_at(entries_at + index * DATA_ENTRY).to_le_bytes());
   }
   // Each entry's address is an RVA the linker fills in through a relocation
   // against the section, from the offset written here.
   let mut relocations = Vec::new();
   for (_, _, data) in resources {
      relocations.push(u32_at(section.len()));
      section.extend(u32_at(data_at).to_le_bytes());
      section.extend(u32_at(data.len()).to_le_bytes());
      section.extend([0u8; 8]);
      data_at = (data_at + data.len()).next_multiple_of(8);
   }
   for (_, _, data) in resources {
      section.extend_from_slice(data);
      section.resize(section.len().next_multiple_of(8), 0);
   }

   let raw_at = HEADER + SECTION;
   let relocations_at = raw_at + section.len();
   let symbols_at = relocations_at + relocations.len() * 10;
   let mut out = Vec::new();
   out.extend(machine.to_le_bytes());
   out.extend(1u16.to_le_bytes());
   out.extend(0u32.to_le_bytes());
   out.extend(u32_at(symbols_at).to_le_bytes());
   out.extend(1u32.to_le_bytes());
   out.extend(0u16.to_le_bytes());
   out.extend(0u16.to_le_bytes());

   out.extend(*b".rsrc\0\0\0");
   out.extend(0u32.to_le_bytes());
   out.extend(0u32.to_le_bytes());
   out.extend(u32_at(section.len()).to_le_bytes());
   out.extend(u32_at(raw_at).to_le_bytes());
   out.extend(u32_at(relocations_at).to_le_bytes());
   out.extend(0u32.to_le_bytes());
   out.extend(
      u16::try_from(relocations.len())
         .expect("a few relocations")
         .to_le_bytes(),
   );
   out.extend(0u16.to_le_bytes());
   out.extend(CHARACTERISTICS.to_le_bytes());

   out.extend(section);
   for at in relocations {
      out.extend(at.to_le_bytes());
      out.extend(0u32.to_le_bytes());
      out.extend(rva_relocation.to_le_bytes());
   }
   // Symbol 0, the section itself, which every relocation names.
   out.extend(*b".rsrc\0\0\0");
   out.extend(0u32.to_le_bytes());
   out.extend(1i16.to_le_bytes());
   out.extend(0u16.to_le_bytes());
   out.extend([STATIC, 0]);
   // An empty string table is its own 4-byte length.
   out.extend(4u32.to_le_bytes());
   out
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
