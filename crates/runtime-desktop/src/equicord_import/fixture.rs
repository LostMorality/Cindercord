//! Writes browser databases for the tests, the way Chromium lays them out.

#![expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "the tests' values are small"
)]

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
};

use serde_json::Value;

use super::leveldb::checksum;

/// A folder of a test's own, removed with it.
pub struct Folder(pub PathBuf);

impl Folder {
   pub fn new(name: &str) -> Self {
      let path = std::env::temp_dir().join(format!("equicord-data-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&path);
      fs::create_dir_all(&path).unwrap();
      Self(path)
   }
}

impl Drop for Folder {
   fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
   }
}

pub fn varint(mut value: usize) -> Vec<u8> {
   let mut out = Vec::new();
   while value > 0x7F {
      out.push((value & 0x7F) as u8 | 0x80);
      value >>= 7;
   }
   out.push(value as u8);
   out
}

fn sized(bytes: &[u8]) -> Vec<u8> {
   [&varint(bytes.len()), bytes].concat()
}

pub fn pack(bytes: &[u8]) -> Vec<u8> {
   let mut out = varint(bytes.len());
   for part in bytes.chunks(1 << 16) {
      out.push(61 << 2);
      out.extend(((part.len() - 1) as u16).to_le_bytes());
      out.extend(part);
   }
   out
}

/// A key, the write it is from, and what it was set to.
pub type Entry = (Vec<u8>, u64, Option<Vec<u8>>);

pub struct Table {
   pub number:  u64,
   pub entries: Vec<Entry>,
   pub packed:  bool,
}

fn full_key((key, write, value): &Entry) -> Vec<u8> {
   let trailer = write << 8 | u64::from(value.is_some());
   [&key[..], &trailer.to_le_bytes()].concat()
}

fn block(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
   let (mut out, mut restarts) = (Vec::new(), Vec::new());
   let mut before: &[u8] = &[];
   for (at, (key, value)) in entries.iter().enumerate() {
      let shared = if at % 16 == 0 {
         restarts.push(out.len() as u32);
         0
      } else {
         key.iter()
            .zip(before)
            .take_while(|(one, two)| one == two)
            .count()
      };
      out.extend(varint(shared));
      out.extend(varint(key.len() - shared));
      out.extend(varint(value.len()));
      out.extend(&key[shared..]);
      out.extend(value);
      before = key;
   }
   for restart in &restarts {
      out.extend(restart.to_le_bytes());
   }
   out.extend((restarts.len() as u32).to_le_bytes());
   out
}

/// Adds `body` to `file` and answers where it is.
fn put_block(file: &mut Vec<u8>, body: Vec<u8>, packed: bool) -> Vec<u8> {
   let at = file.len();
   let body = if packed { pack(&body) } else { body };
   let kind = [u8::from(packed)];
   file.extend(&body);
   file.extend(kind);
   file.extend(checksum(&[&body, &kind]).to_le_bytes());
   [varint(at), varint(body.len())].concat()
}

fn table(entries: &[Entry], packed: bool) -> Vec<u8> {
   let (mut file, mut index, mut open) = (Vec::new(), Vec::new(), Vec::new());
   for (at, entry) in entries.iter().enumerate() {
      open.push((full_key(entry), entry.2.clone().unwrap_or_default()));
      let size = open
         .iter()
         .map(|(key, value): &(Vec<u8>, Vec<u8>)| key.len() + value.len());
      if size.sum::<usize>() > 4096 || at + 1 == entries.len() {
         let last = open.last().unwrap().0.clone();
         index.push((last, put_block(&mut file, block(&open), packed)));
         open.clear();
      }
   }
   let about = put_block(&mut file, block(&[]), false);
   let index = put_block(&mut file, block(&index), packed);
   let mut footer = [about, index].concat();
   footer.resize(40, 0);
   file.extend(footer);
   file.extend(0xDB47_7524_8B80_FB57_u64.to_le_bytes());
   file
}

fn log(records: &[Vec<u8>]) -> Vec<u8> {
   const BLOCK: usize = 32 << 10;
   let mut out = Vec::new();
   for record in records {
      let (mut rest, mut first) = (&record[..], true);
      loop {
         let left = BLOCK - out.len() % BLOCK;
         if left < 7 {
            out.resize(out.len() + left, 0);
            continue;
         }
         let (part, after) = rest.split_at(rest.len().min(left - 7));
         let kind = [match (first, after.is_empty()) {
            (true, true) => 1,
            (true, false) => 2,
            (false, false) => 3,
            (false, true) => 4,
         }];
         out.extend(checksum(&[&kind, part]).to_le_bytes());
         out.extend((part.len() as u16).to_le_bytes());
         out.extend(kind);
         out.extend(part);
         (rest, first) = (after, false);
         if rest.is_empty() {
            break;
         }
      }
   }
   out
}

/// Writes a database of `tables` and a log of `writes`, newer than all of
/// them.
pub fn database(dir: &Path, tables: &[Table], writes: &[(Vec<u8>, Option<Vec<u8>>)]) {
   let mut edit = [
      &[1][..],
      &sized(b"idb_cmp1"),
      &[2, 9, 9, 0, 3, 10, 4],
      &varint(500),
   ]
   .concat();
   // One that is gone again.
   edit.extend([7, 0, 4, 1]);
   edit.extend([sized(&[0; 12]), sized(&[0; 12])].concat());
   let mut manifest = vec![edit];
   let mut edit = vec![6, 0, 4];
   for made in tables {
      let mut entries = made.entries.clone();
      entries.sort_by(|one, two| one.0.cmp(&two.0).then(two.1.cmp(&one.1)));
      let file = table(&entries, made.packed);
      edit.extend([7, 1]);
      edit.extend(varint(made.number as usize));
      edit.extend(varint(file.len()));
      edit.extend(sized(&full_key(entries.first().unwrap())));
      edit.extend(sized(&full_key(entries.last().unwrap())));
      fs::write(dir.join(format!("{:06}.ldb", made.number)), file).unwrap();
   }
   manifest.push(edit);
   fs::write(dir.join("MANIFEST-000001"), log(&manifest)).unwrap();
   fs::write(dir.join("CURRENT"), "MANIFEST-000001\n").unwrap();
   let writes = writes
      .iter()
      .zip(100u64..)
      .map(|((key, value), write)| {
         let mut batch = [&write.to_le_bytes()[..], &1u32.to_le_bytes()].concat();
         batch.push(u8::from(value.is_some()));
         batch.extend(sized(key));
         batch.extend(value.iter().flat_map(|value| sized(value)));
         batch
      })
      .collect::<Vec<_>>();
   fs::write(dir.join("000009.log"), log(&writes)).unwrap();
}

/// A JavaScript value.
#[derive(Clone)]
pub enum Js {
   Undefined,
   Json(Value),
   Number(f64),
   Date(f64),
   Object(Vec<(&'static str, Self)>),
   List(Vec<Self>),
   Map(Vec<(Self, Self)>),
   Set(Vec<Self>),
   View(Vec<u8>),
}

impl From<&Value> for Js {
   fn from(value: &Value) -> Self {
      Self::Json(value.clone())
   }
}

impl Js {
   pub fn text(text: &str) -> Self {
      Self::Json(Value::from(text))
   }

   fn write(&self, out: &mut Vec<u8>) {
      match self {
         Self::Undefined => out.push(b'_'),
         Self::Json(value) => json(value, out),
         Self::Number(number) if number.fract() == 0.0 && number.abs() < 1.0e9 => {
            let number = *number as i32;
            out.push(b'I');
            out.extend(varint((number << 1 ^ number >> 31) as u32 as usize));
         },
         Self::Number(number) | Self::Date(number) => {
            out.push(if matches!(self, Self::Date(_)) {
               b'D'
            } else {
               b'N'
            });
            out.extend(number.to_le_bytes());
         },
         Self::Object(all) => {
            out.push(b'o');
            for (key, value) in all {
               json(&Value::from(*key), out);
               value.write(out);
            }
            out.push(b'{');
            out.extend(varint(all.len()));
         },
         Self::List(all) => {
            out.push(b'A');
            out.extend(varint(all.len()));
            for value in all {
               value.write(out);
            }
            out.extend([b'$', 0]);
            out.extend(varint(all.len()));
         },
         Self::Map(all) => {
            out.push(b';');
            for (key, value) in all {
               key.write(out);
               value.write(out);
            }
            out.push(b':');
            out.extend(varint(all.len() * 2));
         },
         Self::Set(all) => {
            out.push(b'\'');
            for value in all {
               value.write(out);
            }
            out.push(b',');
            out.extend(varint(all.len()));
         },
         Self::View(bytes) => {
            out.push(b'B');
            out.extend(sized(bytes));
            out.extend([b'V', b'B', 0]);
            out.extend(varint(bytes.len()));
            out.push(0);
         },
      }
   }
}

fn json(value: &Value, out: &mut Vec<u8>) {
   match value {
      Value::Null => out.push(b'0'),
      Value::Bool(on) => out.push(if *on { b'T' } else { b'F' }),
      Value::Number(number) => Js::Number(number.as_f64().unwrap()).write(out),
      Value::String(text) => {
         let units = text.encode_utf16().collect::<Vec<_>>();
         if units.iter().all(|unit| *unit < 0x100) {
            out.push(b'"');
            out.extend(sized(
               &units.iter().map(|unit| *unit as u8).collect::<Vec<_>>(),
            ));
         } else {
            let size = varint(units.len() * 2);
            if (out.len() + 1 + size.len()) % 2 == 1 {
               out.push(0);
            }
            out.push(b'c');
            out.extend(size);
            out.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
         }
      },
      Value::Array(all) => Js::List(all.iter().map(Js::from).collect()).write(out),
      Value::Object(all) => {
         out.push(b'o');
         for (key, value) in all {
            // V8 writes a key that is an index as a number.
            match key.parse::<u32>() {
               Ok(at) if at < 1 << 30 => Js::Number(f64::from(at)).write(out),
               _ => json(&Value::from(key.as_str()), out),
            }
            json(value, out);
         }
         out.push(b'{');
         out.extend(varint(all.len()));
      },
   }
}

/// `value` as Blink stores it.
pub fn clone(value: &Js) -> Vec<u8> {
   let mut out = vec![0xFF, 0x14, 0xFF, 0x0F];
   value.write(&mut out);
   out
}

/// Where a value is kept.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kept {
   Table,
   Packed,
   File,
   PackedFile,
   Log,
}

fn utf16(text: &str) -> Vec<u8> {
   text.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

fn text(text: &str) -> Vec<u8> {
   [varint(text.encode_utf16().count()), utf16(text)].concat()
}

/// Writes the `IndexedDB` of `origin` under the profile at `root`, with a
/// database of Discord's own beside `VencordData`, and answers its folder.
pub fn browser(root: &Path, origin: &str, entries: &[(&str, Js, Kept)]) -> PathBuf {
   let base = root.join("IndexedDB");
   let dir = base.join(format!("{origin}.indexeddb.leveldb"));
   let blobs = base
      .join(format!("{origin}.indexeddb.blob"))
      .join("2")
      .join("01");
   fs::create_dir_all(&dir).unwrap();
   fs::create_dir_all(&blobs).unwrap();
   let mut names = Vec::new();
   for (id, name, store) in [
      (1, "keyval-store", "keyval"),
      (2, "VencordData", "VencordStore"),
   ] {
      names.push((
         [
            &[0, 0, 0, 0, 201][..],
            &text(&format!("{origin}@1")),
            &text(name),
         ]
         .concat(),
         1,
         Some(vec![id]),
      ));
      names.push((vec![0, id, 0, 0, 50, 1, 0], 2, Some(utf16(store))));
      // Its key path, which is about the store as well.
      names.push((vec![0, id, 0, 0, 50, 1, 1], 2, Some(vec![0, 0, 0])));
   }
   let key = |id, index, name: &str| [&[0, id, 1, index, 1][..], &text(name)].concat();
   let entry = |value: &[u8]| [&[3][..], value].concat();
   let (mut values, mut writes) = (Vec::new(), Vec::new());
   values.push((
      key(1, 1, "ok"),
      3,
      Some(entry(&clone(&Js::text("Discord's own")))),
   ));
   for (at, (name, value, kept)) in entries.iter().enumerate() {
      let mut value = clone(value);
      if matches!(kept, Kept::Packed | Kept::PackedFile) {
         value = [&[0xFF, 0x11, 2][..], &pack(&value)].concat();
      }
      if matches!(kept, Kept::File | Kept::PackedFile) {
         let number = 0x100 + at;
         fs::write(blobs.join(format!("{number:x}")), &value).unwrap();
         // A picture of the value's own comes first.
         let list = [
            &[1][..],
            &varint(7),
            &text("image/png"),
            &varint(4),
            &text("a.png"),
            &varint(5),
            &[0],
            &varint(number),
            &text("application/x-blink-idb-value-wrapper"),
            &varint(value.len()),
         ]
         .concat();
         values.push((key(2, 3, name), 4, Some(list)));
         value = [&[0xFF, 0x11, 1][..], &varint(value.len()), &[1]].concat();
      }
      if *kept == Kept::Log {
         // An older one in a table.
         values.push((key(2, 1, name), 4, Some(entry(b"old"))));
         writes.push((key(2, 1, name), Some(entry(&value))));
      } else {
         values.push((key(2, 1, name), 4, Some(entry(&value))));
      }
   }
   database(
      &dir,
      &[
         Table {
            number:  5,
            entries: names,
            packed:  true,
         },
         Table {
            number:  6,
            entries: values,
            packed:  true,
         },
      ],
      &writes,
   );
   dir
}
