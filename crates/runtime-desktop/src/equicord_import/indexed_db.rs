//! Reads chosen keys of one object store out of a Chromium `IndexedDB` folder.
//! The same `LevelDB` holds every database of the site, Discord's own among
//! them: only entries of the named database's store are looked at, and only
//! the values of the keys asked for are kept.

use std::{
   cell::Cell,
   collections::BTreeMap,
   path::Path,
};

use serde_json::Value;

use super::{
   bytes::Bytes,
   leveldb::{
      Database,
      Error,
      Result,
   },
   snappy,
   structured_clone,
};

/// How often to start over when the browser moves its files meanwhile.
const TRIES: usize = 4;
/// The largest value taken.
const MOST: usize = 64 << 20;

/// What every key starts with: the ids of the database, the object store and
/// the index, 0 where a key is about the level above.
type Prefix = (u64, u64, u64);

/// The index ids of a store's values and of the files they are kept in.
const VALUES: u64 = 1;
const FILES: u64 = 3;

fn prefix(key: &mut Bytes<'_>) -> Option<Prefix> {
   let sizes = usize::from(key.byte()?);
   let mut id = |size: usize| key.take(size + 1).and_then(int);
   Some((id(sizes >> 5)?, id(sizes >> 2 & 7)?, id(sizes & 3)?))
}

/// Whether a key from `low` to `high` can be between keys `first` and `last`,
/// which are in the browser's order: by their prefixes first.
fn spans(first: &[u8], last: &[u8], low: Prefix, high: Prefix) -> bool {
   match (
      prefix(&mut Bytes::new(first)),
      prefix(&mut Bytes::new(last)),
   ) {
      (Some(first), Some(last)) => first <= high && low <= last,
      _ => true,
   }
}

/// A number in as few bytes as it needs, the lowest first.
fn int(bytes: &[u8]) -> Option<u64> {
   (1..=8).contains(&bytes.len()).then(|| {
      bytes
         .iter()
         .rev()
         .fold(0, |all, byte| all << 8 | u64::from(*byte))
   })
}

fn utf16(bytes: &[u8]) -> Option<String> {
   let (units, []) = bytes.as_chunks::<2>() else {
      return None;
   };
   char::decode_utf16(units.iter().copied().map(u16::from_be_bytes))
      .collect::<std::result::Result<_, _>>()
      .ok()
}

/// Text behind its length in UTF-16 units.
fn text(bytes: &mut Bytes<'_>) -> Option<String> {
   let size = bytes.size()?.checked_mul(2)?;
   utf16(bytes.take(size)?)
}

/// The name of the database a key of the list of them is for.
fn database_name(key: &[u8]) -> Option<String> {
   let mut key = Bytes::new(key);
   if prefix(&mut key)? != (0, 0, 0) || key.byte()? != 201 {
      return None;
   }
   text(&mut key)?;
   text(&mut key)
}

/// The object store whose name a key of `database` holds.
fn named_store(key: &[u8], database: u64) -> Option<u64> {
   let mut key = Bytes::new(key);
   if prefix(&mut key)? != (database, 0, 0) || key.byte()? != 50 {
      return None;
   }
   let store = key.varint()?;
   (key.byte()? == 0 && key.is_empty()).then_some(store)
}

/// The index id and the text a key of `store` holds.
fn store_key(key: &[u8], database: u64, store: u64) -> Option<(u64, String)> {
   let mut key = Bytes::new(key);
   let (in_database, in_store, index) = prefix(&mut key)?;
   if (in_database, in_store) != (database, store)
      || !matches!(index, VALUES | FILES)
      || key.byte()? != 1
   {
      return None;
   }
   let text = text(&mut key)?;
   key.is_empty().then_some((index, text))
}

/// The numbers and sizes of the files kept beside a value.
fn files(mut list: Bytes<'_>) -> Option<Vec<(u64, u64)>> {
   let mut files = Vec::new();
   while !list.is_empty() {
      let kind = list.byte()?;
      if kind > 1 {
         return None;
      }
      let number = list.varint()?;
      text(&mut list)?;
      files.push((number, list.varint()?));
      if kind == 1 {
         text(&mut list)?;
         list.varint()?;
      }
   }
   Some(files)
}

/// The keys found, and how many of those wanted could not be read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
   pub values:  BTreeMap<String, Value>,
   pub skipped: usize,
   /// How many of the skipped are in a file that could not be read, which may
   /// be back later.
   pub missing: usize,
}

/// The values of the keys `wanted` picks from `store` of database `name` in
/// the `.indexeddb.leveldb` folder at `dir`. Nothing when it has no such
/// database.
pub fn read(dir: &Path, name: &str, store: &str, wanted: &dyn Fn(&str) -> bool) -> Result<Found> {
   let mut last = Error::Moved;
   for _ in 0..TRIES {
      match read_once(dir, name, store, wanted) {
         Ok(found) => return Ok(found),
         Err(Error::Moved) => last = Error::Moved,
         // A half-replaced file looks damaged, a damaged one stays so.
         Err(err) if err == last => return Err(err),
         Err(err) => last = err,
      }
   }
   Err(last)
}

fn read_once(dir: &Path, name: &str, store: &str, wanted: &dyn Fn(&str) -> bool) -> Result<Found> {
   let opened = Database::open(dir)?;
   let found = read_store(&opened, dir, name, store, wanted)?;
   if opened.unchanged() {
      Ok(found)
   } else {
      Err(Error::Moved)
   }
}

fn read_store(
   opened: &Database,
   dir: &Path,
   name: &str,
   store: &str,
   wanted: &dyn Fn(&str) -> bool,
) -> Result<Found> {
   let database = opened
      .read(
         &|first, last| spans(first, last, (0, 0, 0), (0, 0, 0)),
         &|key| database_name(key).is_some_and(|found| found == name),
      )?
      .values()
      .filter_map(|id| int(id))
      .max();
   let Some(database) = database.filter(|id| *id != 0) else {
      return Ok(Found::default());
   };
   let about = (database, 0, 0);
   let store = opened
      .read(&|first, last| spans(first, last, about, about), &|key| {
         named_store(key, database).is_some()
      })?
      .iter()
      .filter(|(_, found)| utf16(found).is_some_and(|found| found == store))
      .filter_map(|(key, _)| named_store(key, database))
      .max();
   let Some(store) = store.filter(|id| *id != 0) else {
      return Ok(Found::default());
   };
   let entries = opened.read(
      &|first, last| {
         spans(
            first,
            last,
            (database, store, VALUES),
            (database, store, FILES),
         )
      },
      &|key| store_key(key, database, store).is_some_and(|(_, key)| wanted(&key)),
   )?;
   let (mut values, mut kept) = (BTreeMap::new(), BTreeMap::new());
   for (key, value) in entries {
      match store_key(&key, database, store) {
         Some((VALUES, key)) => values.insert(key, value),
         Some((_, key)) => kept.insert(key, value),
         None => None,
      };
   }
   let mut found = Found::default();
   for (key, value) in values {
      let missing = Cell::new(false);
      let file = |at: usize, size: u64| {
         let list = files(Bytes::new(kept.get(&key)?))?;
         let bytes = read_file(dir, database, *list.get(at)?, size);
         missing.set(bytes.is_none());
         bytes
      };
      if let Some(value) = decode(&value, &file) {
         found.values.insert(key, value);
      } else {
         found.skipped += 1;
         found.missing += usize::from(missing.get());
      }
   }
   Ok(found)
}

/// The value in a store's entry: a version, then the value itself, packed, or
/// the place in the entry's files of the one it is in.
fn decode(entry: &[u8], file: &dyn Fn(usize, u64) -> Option<Vec<u8>>) -> Option<Value> {
   let mut entry = Bytes::new(entry);
   entry.varint()?;
   let mut value = entry.rest().to_vec();
   if let Some(place) = value.strip_prefix(&[0xFF, 0x11, 1]) {
      let mut place = Bytes::new(place);
      let size = place.varint()?;
      value = file(place.size()?, size)?;
   }
   if let Some(packed) = value.strip_prefix(&[0xFF, 0x11, 2]) {
      value = snappy::unpack(packed, MOST)?;
   }
   structured_clone::read(&value)
}

/// File `number` of the folder beside the database, when it is as large as
/// both the value and the list of files say.
fn read_file(dir: &Path, database: u64, (number, size): (u64, u64), said: u64) -> Option<Vec<u8>> {
   use std::io::Read as _;

   if size != said || size > MOST as u64 {
      return None;
   }
   let path = dir
      .with_extension("blob")
      .join(format!("{database:x}"))
      .join(format!("{:02x}", number >> 8 & 0xFF))
      .join(format!("{number:x}"));
   let mut bytes = Vec::new();
   std::fs::File::open(path)
      .ok()?
      .take(size + 1)
      .read_to_end(&mut bytes)
      .ok()?;
   (bytes.len() as u64 == size).then_some(bytes)
}

#[cfg(test)]
mod tests {
   use std::fs;

   use serde_json::json;

   use super::{
      super::fixture::{
         self,
         Folder,
         Js,
         Kept,
      },
      *,
   };

   fn picks(key: &str) -> bool {
      key.starts_with("ok")
   }

   #[test]
   fn reads_only_the_keys_asked_for() {
      let folder = Folder::new("idb-keys");
      let dir = fixture::browser(&folder.0, "https_discord.com_0", &[
         ("ok", Js::from(&json!({"a": [1, 2]})), Kept::Table),
         (
            "ok-packed",
            Js::from(&json!("x".repeat(5000))),
            Kept::Packed,
         ),
         ("ok-file", Js::from(&json!("y".repeat(90_000))), Kept::File),
         ("ok-file-packed", Js::from(&json!("z")), Kept::PackedFile),
         ("ok-log", Js::from(&json!(7)), Kept::Log),
         ("Vencord_cloudSecret", Js::from(&json!("hush")), Kept::Table),
      ]);
      let found = read(&dir, "VencordData", "VencordStore", &picks).unwrap();
      assert_eq!(found.skipped, 0);
      assert_eq!(found.values.len(), 5);
      assert_eq!(found.values["ok"], json!({"a": [1, 2]}));
      assert_eq!(found.values["ok-packed"], json!("x".repeat(5000)));
      assert_eq!(found.values["ok-file"], json!("y".repeat(90_000)));
      assert_eq!(found.values["ok-file-packed"], json!("z"));
      assert_eq!(found.values["ok-log"], json!(7));
      // The fixture's other database, "keyval", has an "ok" of its own.
      assert_eq!(
         read(&dir, "VencordData", "keyval", &picks).unwrap(),
         Found::default()
      );
      assert_eq!(
         read(&dir, "Nothing", "VencordStore", &picks).unwrap(),
         Found::default()
      );
   }

   #[test]
   fn a_value_it_can_not_read_is_skipped() {
      let folder = Folder::new("idb-skip");
      let dir = fixture::browser(&folder.0, "https_discord.com_0", &[
         ("ok", Js::from(&json!(1)), Kept::Table),
         ("ok-file", Js::from(&json!(2)), Kept::File),
      ]);
      fs::remove_dir_all(dir.with_extension("blob")).unwrap();
      let found = read(&dir, "VencordData", "VencordStore", &picks).unwrap();
      assert_eq!((found.values.len(), found.skipped, found.missing), (1, 1, 1));
   }

   #[test]
   fn leaves_the_folder_as_it_was() {
      let folder = Folder::new("idb-same");
      let dir = fixture::browser(&folder.0, "https_discord.com_0", &[(
         "ok",
         Js::from(&json!(1)),
         Kept::Log,
      )]);
      let list = || {
         let mut all = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| {
               let path = entry.unwrap().path();
               (fs::read(&path).unwrap(), path)
            })
            .collect::<Vec<_>>();
         all.sort();
         all
      };
      let before = list();
      read(&dir, "VencordData", "VencordStore", &picks).unwrap();
      assert_eq!(before, list());
   }

   #[test]
   #[cfg(windows)]
   fn reads_beside_a_running_browser() {
      use std::os::windows::fs::OpenOptionsExt as _;

      let folder = Folder::new("idb-open");
      let dir = fixture::browser(&folder.0, "https_discord.com_0", &[(
         "ok",
         Js::from(&json!(1)),
         Kept::Log,
      )]);
      // Chromium holds its log open for writing and lets others read, and
      // holds LOCK for itself alone.
      let log = fs::OpenOptions::new()
         .append(true)
         .share_mode(3)
         .open(dir.join("000009.log"))
         .unwrap();
      let lock = fs::OpenOptions::new()
         .write(true)
         .create(true)
         .truncate(false)
         .share_mode(0)
         .open(dir.join("LOCK"))
         .unwrap();
      let found = read(&dir, "VencordData", "VencordStore", &picks).unwrap();
      assert_eq!(found.values["ok"], json!(1));
      drop((log, lock));
   }

   #[test]
   fn damage_never_does_more_than_fail() {
      let folder = Folder::new("idb-fuzz");
      let dir = fixture::browser(&folder.0, "https_discord.com_0", &[
         (
            "ok",
            Js::from(&json!({"a": [1, "two", null, {"b": 1.5}]})),
            Kept::Table,
         ),
         ("ok-packed", Js::from(&json!("x".repeat(300))), Kept::Packed),
         ("ok-log", Js::from(&json!([true, false])), Kept::Log),
      ]);
      let mut random = 0x2545_F491_4F6C_DD1D_u64;
      let mut next = |below: usize| {
         random ^= random << 13;
         random ^= random >> 7;
         random ^= random << 17;
         usize::try_from(random % below as u64).unwrap()
      };
      let names = ["000005.ldb", "000009.log", "MANIFEST-000001", "CURRENT"];
      for round in 0..400 {
         let path = dir.join(names[round % names.len()]);
         let whole = fs::read(&path).unwrap();
         let mut broken = whole.clone();
         for _ in 0..=next(3) {
            let at = next(broken.len());
            broken[at] = u8::try_from(next(256)).unwrap();
         }
         if next(4) == 0 {
            broken.truncate(next(broken.len()));
         }
         fs::write(&path, broken).unwrap();
         let _ = read(&dir, "VencordData", "VencordStore", &picks);
         fs::write(&path, whole).unwrap();
      }
      // The same behind the checksums, where the reader is on its own.
      let entry = [
         &[1][..],
         &fixture::clone(&Js::from(&json!({"a": [1, "two", null]}))),
      ]
      .concat();
      for _ in 0..20_000 {
         let mut broken = entry.clone();
         for _ in 0..=next(3) {
            let at = next(broken.len());
            broken[at] = u8::try_from(next(256)).unwrap();
         }
         let _ = decode(&broken, &|_, _| None);
         let _ = snappy::unpack(&broken, 1 << 16);
      }
   }
}
