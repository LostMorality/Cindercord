//! Reads a `LevelDB` folder that another program may have open and be writing
//! to. Files are only ever opened for reading, which locks nothing, what is
//! used of them is copied to memory, and nothing is written, not even the
//! recovery `LevelDB` itself does on opening.

use std::{
   collections::BTreeMap,
   fs::{
      self,
      File,
   },
   io::{
      ErrorKind,
      Read as _,
      Seek as _,
      SeekFrom,
   },
   path::{
      Path,
      PathBuf,
   },
};

use super::{
   bytes::Bytes,
   snappy,
};

/// The size of a log's blocks.
const LOG_BLOCK: usize = 32 << 10;
const FOOTER: usize = 48;
const MAGIC: [u8; 8] = 0xDB47_7524_8B80_FB57_u64.to_le_bytes();
/// The largest log, manifest or table block read. `LevelDB` starts a new log
/// at 4 MB and makes blocks of 4 KB, unless one value is larger.
const MOST: usize = 64 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
   /// A file went away or changed while it was read, as when the owner
   /// compacts its tables.
   Moved,
   Read(ErrorKind),
   Damaged(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;

fn moved(err: &std::io::Error) -> Error {
   match err.kind() {
      ErrorKind::NotFound => Error::Moved,
      kind => Error::Read(kind),
   }
}

fn damaged(what: &'static str) -> impl FnOnce() -> Error {
   move || Error::Damaged(what)
}

const CRC: [u32; 256] = {
   let mut table = [0; 256];
   let mut at = 0;
   while at < 256 {
      #[expect(clippy::cast_possible_truncation, reason = "it is under 256")]
      let mut crc = at as u32;
      let mut bit = 0;
      while bit < 8 {
         crc = crc >> 1 ^ (0x82F6_3B78 & (crc & 1).wrapping_neg());
         bit += 1;
      }
      table[at] = crc;
      at += 1;
   }
   table
};

/// CRC-32C, as `LevelDB` masks it.
pub(super) fn checksum(parts: &[&[u8]]) -> u32 {
   let mut crc = !0u32;
   for byte in parts.iter().copied().flatten() {
      crc = crc >> 8 ^ CRC[usize::from(crc.to_le_bytes()[0] ^ byte)];
   }
   (!crc).rotate_right(15).wrapping_add(0xA282_EAD8)
}

fn read_whole(path: &Path) -> Result<Vec<u8>> {
   let mut bytes = Vec::new();
   File::open(path)
      .and_then(|file| file.take(MOST as u64 + 1).read_to_end(&mut bytes))
      .map_err(|err| moved(&err))?;
   if bytes.len() > MOST {
      return Err(Error::Damaged("a file is too large"));
   }
   Ok(bytes)
}

/// The records of a log file. They end at the first one that is not whole:
/// its owner is still writing it, or stopped halfway.
fn log_records(log: &[u8]) -> Vec<Vec<u8>> {
   let mut records = Vec::new();
   let mut part: Option<Vec<u8>> = None;
   for block in log.chunks(LOG_BLOCK) {
      let mut block = Bytes::new(block);
      // Less than a header is filling at a block's end.
      while block.rest().len() >= 7 {
         let (Some(crc), Some(size), Some(kind)) = (
            block.array().map(u32::from_le_bytes),
            block.array().map(u16::from_le_bytes),
            block.byte(),
         ) else {
            return records;
         };
         let Some(data) = block.take(usize::from(size)) else {
            return records;
         };
         if checksum(&[&[kind], data]) != crc {
            return records;
         }
         match (kind, &mut part) {
            (1, _) => {
               part = None;
               records.push(data.to_vec());
            },
            (2, _) => part = Some(data.to_vec()),
            (3, Some(part)) => part.extend_from_slice(data),
            (4, Some(_)) => {
               let mut whole = part.take().unwrap_or_default();
               whole.extend_from_slice(data);
               records.push(whole);
            },
            _ => return records,
         }
      }
   }
   records
}

struct Table {
   /// The first and last keys in it, with their trailers.
   first: Vec<u8>,
   last:  Vec<u8>,
}

/// What a manifest says is in use.
#[derive(Default)]
struct Version {
   tables:   BTreeMap<u64, Table>,
   log:      u64,
   previous: u64,
}

impl Version {
   fn of(manifest: &[u8]) -> Option<Self> {
      let mut version = Self::default();
      for edit in log_records(manifest) {
         let mut edit = Bytes::new(&edit);
         while !edit.is_empty() {
            match edit.varint()? {
               1 => {
                  edit.sized()?;
               },
               2 => version.log = edit.varint()?,
               3 | 4 => {
                  edit.varint()?;
               },
               5 => {
                  edit.varint()?;
                  edit.sized()?;
               },
               6 => {
                  edit.varint()?;
                  version.tables.remove(&edit.varint()?);
               },
               7 => {
                  edit.varint()?;
                  let number = edit.varint()?;
                  edit.varint()?;
                  let (first, last) = (edit.sized()?.to_vec(), edit.sized()?.to_vec());
                  version.tables.insert(number, Table { first, last });
               },
               9 => version.previous = edit.varint()?,
               _ => return None,
            }
         }
      }
      Some(version)
   }
}

/// A key as stored, split from its trailer: the write it is from, and whether
/// that set the key or deleted it.
fn split_key(key: &[u8]) -> Option<(&[u8], u64, bool)> {
   let (key, trailer) = key.split_last_chunk::<8>()?;
   let trailer = u64::from_le_bytes(*trailer);
   match trailer & 0xFF {
      0 => Some((key, trailer >> 8, false)),
      1 => Some((key, trailer >> 8, true)),
      _ => None,
   }
}

/// The entries of a table's block.
fn block_entries(block: &[u8], mut each: impl FnMut(&[u8], &[u8]) -> Option<()>) -> Option<()> {
   let (rest, restarts) = block.split_last_chunk::<4>()?;
   let restarts = usize::try_from(u32::from_le_bytes(*restarts)).ok()?;
   let end = rest.len().checked_sub(restarts.checked_mul(4)?)?;
   let mut entries = Bytes::new(rest.get(..end)?);
   let mut key = Vec::new();
   while !entries.is_empty() {
      let (shared, own, value) = (entries.size()?, entries.size()?, entries.size()?);
      if shared > key.len() {
         return None;
      }
      key.truncate(shared);
      key.extend_from_slice(entries.take(own)?);
      each(&key, entries.take(value)?)?;
   }
   Some(())
}

fn read_block(file: &mut File, at: u64, size: usize) -> Result<Vec<u8>> {
   if size > MOST {
      return Err(Error::Damaged("a table block is too large"));
   }
   file.seek(SeekFrom::Start(at)).map_err(|err| moved(&err))?;
   let mut block = Vec::new();
   file
      .take(size as u64 + 5)
      .read_to_end(&mut block)
      .map_err(|err| moved(&err))?;
   let (rest, crc) = block
      .split_last_chunk::<4>()
      .filter(|_| block.len() == size + 5)
      .ok_or_else(damaged("a table block is cut off"))?;
   if checksum(&[rest]) != u32::from_le_bytes(*crc) {
      return Err(Error::Damaged("a table block's checksum is wrong"));
   }
   let kind = rest[size];
   block.truncate(size);
   match kind {
      0 => Ok(block),
      1 => snappy::unpack(&block, MOST).ok_or(Error::Damaged("a table block can't be unpacked")),
      _ => Err(Error::Damaged("a table block is packed another way")),
   }
}

/// Where a block is, from the table's index or footer.
fn handle(bytes: &mut Bytes<'_>) -> Option<(u64, usize)> {
   Some((bytes.varint()?, bytes.size()?))
}

/// The newest writes found of each key: the write's number and the value,
/// `None` for one deleted.
#[derive(Default)]
struct Newest(BTreeMap<Vec<u8>, (u64, Option<Vec<u8>>)>);

impl Newest {
   fn add(&mut self, key: &[u8], write: u64, value: Option<&[u8]>) {
      match self.0.get_mut(key) {
         Some(known) if known.0 > write => {},
         Some(known) => *known = (write, value.map(<[u8]>::to_vec)),
         None => {
            self
               .0
               .insert(key.to_vec(), (write, value.map(<[u8]>::to_vec)));
         },
      }
   }
}

/// A database as it was when it was opened.
pub struct Database {
   dir:      PathBuf,
   /// The manifest's name and size, which change with the files in use.
   manifest: (String, usize),
   tables:   BTreeMap<u64, Table>,
   /// The records of the logs, which hold what no table has yet.
   logs:     Vec<Vec<Vec<u8>>>,
}

impl Database {
   pub fn open(dir: &Path) -> Result<Self> {
      let (name, manifest) = Self::read_manifest(dir)?;
      let version = Version::of(&manifest).ok_or_else(damaged("the manifest is damaged"))?;
      let mut logs = BTreeMap::new();
      for entry in fs::read_dir(dir).map_err(|err| moved(&err))?.flatten() {
         let path = entry.path();
         let number = path
            .extension()
            .filter(|kind| *kind == "log")
            .and_then(|_| path.file_stem()?.to_str()?.parse::<u64>().ok());
         if let Some(number) = number
            && (number >= version.log || number == version.previous && number != 0)
         {
            logs.insert(number, log_records(&read_whole(&path)?));
         }
      }
      Ok(Self {
         dir:      dir.to_owned(),
         manifest: (name, manifest.len()),
         tables:   version.tables,
         logs:     logs.into_values().collect(),
      })
   }

   fn read_manifest(dir: &Path) -> Result<(String, Vec<u8>)> {
      let current = read_whole(&dir.join("CURRENT"))?;
      let name = std::str::from_utf8(&current)
         .ok()
         .map(str::trim_end)
         .filter(|name| {
            name
               .strip_prefix("MANIFEST-")
               .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
         })
         .ok_or_else(damaged("CURRENT names no manifest"))?;
      Ok((name.to_owned(), read_whole(&dir.join(name))?))
   }

   /// Whether the files in use are still those there were on opening, so
   /// nothing read since was missing a table made in between.
   pub fn unchanged(&self) -> bool {
      Self::read_manifest(&self.dir)
         .is_ok_and(|(name, manifest)| (name, manifest.len()) == self.manifest)
   }

   /// The values of the keys `wanted` picks. `within` tells from the first
   /// and last key of a stretch whether one could be in it; the rest is not
   /// unpacked.
   pub fn read(
      &self,
      within: &dyn Fn(&[u8], &[u8]) -> bool,
      wanted: &dyn Fn(&[u8]) -> bool,
   ) -> Result<BTreeMap<Vec<u8>, Vec<u8>>> {
      let mut newest = Newest::default();
      for (number, table) in &self.tables {
         let (Some((first, ..)), Some((last, ..))) =
            (split_key(&table.first), split_key(&table.last))
         else {
            return Err(Error::Damaged("the manifest is damaged"));
         };
         if within(first, last) {
            self.read_table(*number, first, within, wanted, &mut newest)?;
         }
      }
      for batch in self.logs.iter().flatten() {
         read_batch(batch, wanted, &mut newest).ok_or(Error::Damaged("a log record is damaged"))?;
      }
      Ok(newest
         .0
         .into_iter()
         .filter_map(|(key, (_, value))| Some((key, value?)))
         .collect())
   }

   fn read_table(
      &self,
      number: u64,
      first: &[u8],
      within: &dyn Fn(&[u8], &[u8]) -> bool,
      wanted: &dyn Fn(&[u8]) -> bool,
      newest: &mut Newest,
   ) -> Result<()> {
      let mut file = File::open(self.dir.join(format!("{number:06}.ldb")))
         .or_else(|_| File::open(self.dir.join(format!("{number:06}.sst"))))
         .map_err(|err| moved(&err))?;
      let size = file.metadata().map_err(|err| moved(&err))?.len();
      let mut footer = [0; FOOTER];
      let start = size
         .checked_sub(FOOTER as u64)
         .ok_or_else(damaged("a table is cut off"))?;
      file
         .seek(SeekFrom::Start(start))
         .and_then(|_| file.read_exact(&mut footer))
         .map_err(|err| moved(&err))?;
      let mut footer = Bytes::new(&footer);
      let index = handle(&mut footer)
         .and_then(|_| handle(&mut footer))
         .filter(|_| footer.rest().ends_with(&MAGIC))
         .ok_or_else(damaged("a table has no footer"))?;
      let mut blocks = Vec::new();
      let mut before = first.to_vec();
      // Each block is listed under a key no smaller than its last one.
      block_entries(&read_block(&mut file, index.0, index.1)?, |key, value| {
         let (key, ..) = split_key(key)?;
         let block = handle(&mut Bytes::new(value))?;
         if within(&before, key) {
            blocks.push(block);
         }
         before.clear();
         before.extend_from_slice(key);
         Some(())
      })
      .ok_or_else(damaged("a table's index is damaged"))?;
      for (at, size) in blocks {
         block_entries(&read_block(&mut file, at, size)?, |key, value| {
            let (key, write, set) = split_key(key)?;
            if wanted(key) {
               newest.add(key, write, set.then_some(value));
            }
            Some(())
         })
         .ok_or_else(damaged("a table block is damaged"))?;
      }
      Ok(())
   }
}

fn read_batch(batch: &[u8], wanted: &dyn Fn(&[u8]) -> bool, newest: &mut Newest) -> Option<()> {
   let mut batch = Bytes::new(batch);
   let first = u64::from_le_bytes(batch.array()?);
   let count = u32::from_le_bytes(batch.array()?);
   for at in 0..u64::from(count) {
      let set = match batch.byte()? {
         0 => false,
         1 => true,
         _ => return None,
      };
      let key = batch.sized()?;
      let value = if set { Some(batch.sized()?) } else { None };
      if wanted(key) {
         newest.add(key, first.checked_add(at)?, value);
      }
   }
   Some(())
}

#[cfg(test)]
mod tests {
   use super::{
      super::fixture::{
         self,
         Folder,
         Table as Made,
      },
      *,
   };

   fn all(dir: &Path) -> Result<BTreeMap<Vec<u8>, Vec<u8>>> {
      Database::open(dir)?.read(&|_, _| true, &|_| true)
   }

   #[test]
   fn checksums_like_leveldb() {
      // CRC-32C's check value, masked.
      assert_eq!(
         checksum(&[b"1234", b"56789"]),
         0xE306_9283_u32.rotate_right(15).wrapping_add(0xA282_EAD8)
      );
   }

   #[test]
   fn the_newest_write_wins_across_tables_and_logs() {
      let folder = Folder::new("ldb-newest");
      fixture::database(
         &folder.0,
         &[
            Made {
               number:  5,
               entries: vec![
                  (b"a".to_vec(), 3, Some(b"old".to_vec())),
                  (b"b".to_vec(), 4, Some(b"kept".to_vec())),
                  (b"c".to_vec(), 5, Some(b"gone".to_vec())),
               ],
               packed:  false,
            },
            Made {
               number:  7,
               entries: vec![
                  (b"a".to_vec(), 9, Some(b"new".to_vec())),
                  (b"a".to_vec(), 2, Some(b"oldest".to_vec())),
                  (b"d".to_vec(), 8, Some(vec![1; 9000])),
               ],
               packed:  true,
            },
         ],
         &[
            (b"c".to_vec(), None),
            (b"e".to_vec(), Some(vec![2; 80_000])),
            (b"f".to_vec(), Some(Vec::new())),
         ],
      );
      // Left behind by a compaction, so in no manifest.
      fs::write(folder.0.join("000004.ldb"), b"nonsense").unwrap();
      fs::write(folder.0.join("000003.log"), b"nonsense").unwrap();
      let found = all(&folder.0).unwrap();
      assert_eq!(found[&b"a"[..]], b"new");
      assert_eq!(found[&b"b"[..]], b"kept");
      assert_eq!(found[&b"d"[..]], vec![1; 9000]);
      assert_eq!(found[&b"e"[..]], vec![2; 80_000]);
      assert_eq!(found[&b"f"[..]], b"");
      assert_eq!(found.len(), 5);
   }

   #[test]
   fn a_log_still_being_written_ends_early() {
      let folder = Folder::new("ldb-tail");
      fixture::database(&folder.0, &[], &[
         (b"a".to_vec(), Some(b"1".to_vec())),
         (b"b".to_vec(), Some(b"2".to_vec())),
      ]);
      let log = folder.0.join("000009.log");
      let whole = fs::read(&log).unwrap();
      fs::write(&log, &whole[..whole.len() - 1]).unwrap();
      let found = all(&folder.0).unwrap();
      assert_eq!(found.len(), 1);
      assert_eq!(found[&b"a"[..]], b"1");
   }

   #[test]
   fn notices_files_that_moved() {
      let folder = Folder::new("ldb-moved");
      let table = Made {
         number:  5,
         entries: vec![(b"a".to_vec(), 3, Some(b"1".to_vec()))],
         packed:  true,
      };
      fixture::database(&folder.0, &[table], &[]);
      let opened = Database::open(&folder.0).unwrap();
      assert!(opened.unchanged());
      fs::remove_file(folder.0.join("000005.ldb")).unwrap();
      assert_eq!(opened.read(&|_, _| true, &|_| true), Err(Error::Moved));
      // What can't be in a table never opens it.
      assert_eq!(opened.read(&|_, _| false, &|_| true), Ok(BTreeMap::new()));
      let manifest = folder.0.join("MANIFEST-000001");
      let mut longer = fs::read(&manifest).unwrap();
      longer.push(0);
      fs::write(&manifest, longer).unwrap();
      assert!(!opened.unchanged());
      assert_eq!(
         Database::open(&folder.0.join("none")).err(),
         Some(Error::Moved)
      );
   }

   #[test]
   fn damage_is_an_error() {
      let folder = Folder::new("ldb-damage");
      let table = Made {
         number:  5,
         entries: vec![(b"a".to_vec(), 3, Some(vec![5; 300]))],
         packed:  true,
      };
      fixture::database(&folder.0, &[table], &[]);
      let path = folder.0.join("000005.ldb");
      let whole = fs::read(&path).unwrap();
      let mut broken = whole.clone();
      broken[40] ^= 1;
      fs::write(&path, broken).unwrap();
      assert!(matches!(all(&folder.0), Err(Error::Damaged(_))));
      fs::write(&path, &whole[..20]).unwrap();
      assert!(matches!(all(&folder.0), Err(Error::Damaged(_))));
      fs::write(folder.0.join("CURRENT"), "../elsewhere\n").unwrap();
      assert!(matches!(all(&folder.0), Err(Error::Damaged(_))));
   }
}
