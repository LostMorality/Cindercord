//! Values as V8's structured clone stores them inside Blink's envelope, read
//! as JSON the way `JSON.stringify` would write them. Maps come out as lists
//! of pairs, sets as lists and dates as milliseconds, which JSON has no other
//! form for; raw bytes come out as `null`.

use serde_json::{
   Map,
   Value,
};

use super::bytes::Bytes;

const MAX_DEPTH: usize = 128;
/// The most places lists with gaps may have in all, since their lengths are
/// only claims.
const MAX_GAPS: usize = 1 << 16;
/// The most parts a value may have.
const MAX_NODES: usize = 4 << 20;
/// How much a value may come to, since one part can be in it many times, and
/// what each part counts for besides its text.
const MOST: usize = 256 << 20;
const PART: usize = 64;

enum Node {
   Undefined,
   /// `null`, or something JSON has nothing for.
   Null,
   Switch(bool),
   Number(f64),
   Text(String),
   Binary,
   List(Vec<usize>),
   Pairs(Vec<(usize, usize)>),
   Object(Vec<(String, usize)>),
}

struct Reader<'a> {
   bytes:   Bytes<'a>,
   version: u64,
   nodes:   Vec<Node>,
   /// The nodes with an id, which a value in there twice is named by.
   objects: Vec<usize>,
   /// How many places of lists with gaps are left.
   gaps:    usize,
   /// What the names of properties may still come to: one text can name many.
   names:   usize,
}

/// The value in `bytes`, unless it is damaged or holds something plain data
/// has not, such as a file.
pub fn read(bytes: &[u8]) -> Option<Value> {
   let mut bytes = Bytes::new(bytes);
   if bytes.byte()? != 0xFF {
      return None;
   }
   let mut version = bytes.varint()?;
   // Blink 21 and up say where a list of what is in the value is.
   if bytes.peek() == Some(0xFE) {
      bytes.take(13)?;
   }
   if bytes.peek() == Some(0xFF) {
      bytes.byte()?;
      version = bytes.varint()?;
   }
   let mut reader = Reader {
      bytes,
      version,
      nodes: Vec::new(),
      objects: Vec::new(),
      gaps: MAX_GAPS,
      names: MOST,
   };
   let root = reader.value(0)?;
   let mut left = MOST;
   reader.json(root, 0, &mut left)
}

impl Reader<'_> {
   fn keep(&mut self, node: Node) -> usize {
      self.nodes.push(node);
      self.nodes.len() - 1
   }

   /// Keeps `node` as the next object with an id.
   fn object(&mut self, node: Node) -> usize {
      let at = self.keep(node);
      self.objects.push(at);
      at
   }

   /// The next tag, past the filling before two-byte text.
   fn peek(&mut self) -> Option<u8> {
      while self.bytes.peek()? == 0 {
         self.bytes.byte()?;
      }
      self.bytes.peek()
   }

   /// Whether `end` is next, which it then takes.
   fn ends(&mut self, end: u8) -> Option<bool> {
      let ends = self.peek()? == end;
      if ends {
         self.bytes.byte()?;
      }
      Some(ends)
   }

   fn double(&mut self) -> Option<f64> {
      self.bytes.array().map(f64::from_le_bytes)
   }

   fn text(&mut self, tag: u8) -> Option<String> {
      let text = self.bytes.sized()?;
      match tag {
         b'"' => Some(text.iter().copied().map(char::from).collect()),
         b'S' => Some(String::from_utf8_lossy(text).into_owned()),
         b'c' => {
            let (units, []) = text.as_chunks::<2>() else {
               return None;
            };
            Some(
               char::decode_utf16(units.iter().copied().map(u16::from_le_bytes))
                  .map(|letter| letter.unwrap_or(char::REPLACEMENT_CHARACTER))
                  .collect(),
            )
         },
         _ => None,
      }
   }

   /// The pairs up to `end`, by key.
   fn properties(&mut self, end: u8, depth: usize) -> Option<Vec<(String, usize)>> {
      let mut all = Vec::new();
      while !self.ends(end)? {
         let key = self.value(depth)?;
         let key = match self.nodes.get(key)? {
            Node::Text(text) => {
               self.names = self.names.checked_sub(text.len())?;
               text.clone()
            },
            Node::Number(number) => number.to_string(),
            _ => return None,
         };
         all.push((key, self.value(depth)?));
      }
      Some(all)
   }

   fn value(&mut self, depth: usize) -> Option<usize> {
      let at = self.plain(depth)?;
      // A view of a buffer comes behind the buffer, or behind its id.
      if matches!(self.nodes.get(at)?, Node::Binary) && self.peek() == Some(b'V') {
         self.bytes.byte()?;
         for _ in 0..if self.version >= 14 { 4 } else { 3 } {
            self.bytes.varint()?;
         }
         return Some(self.object(Node::Binary));
      }
      Some(at)
   }

   #[expect(clippy::too_many_lines, reason = "one arm for each tag")]
   fn plain(&mut self, depth: usize) -> Option<usize> {
      if depth > MAX_DEPTH || self.nodes.len() >= MAX_NODES {
         return None;
      }
      let depth = depth + 1;
      self.peek()?;
      let tag = self.bytes.byte()?;
      Some(match tag {
         b'_' | b'-' => self.keep(Node::Undefined),
         b'0' => self.keep(Node::Null),
         b'T' => self.keep(Node::Switch(true)),
         b'F' => self.keep(Node::Switch(false)),
         b'I' => {
            let coded = u32::try_from(self.bytes.varint()?).ok()?;
            let sign = (coded & 1).wrapping_neg();
            self.keep(Node::Number(f64::from((coded >> 1 ^ sign).cast_signed())))
         },
         b'U' => {
            let number = u32::try_from(self.bytes.varint()?).ok()?;
            self.keep(Node::Number(f64::from(number)))
         },
         b'N' => {
            let number = self.double()?;
            self.keep(Node::Number(number))
         },
         b'Z' | b'z' => {
            let size = self.bytes.size()? >> 1;
            self.bytes.take(size)?;
            if tag == b'z' {
               self.object(Node::Null)
            } else {
               self.keep(Node::Null)
            }
         },
         b'"' | b'S' | b'c' => {
            let text = self.text(tag)?;
            self.keep(Node::Text(text))
         },
         b'y' => self.object(Node::Switch(true)),
         b'x' => self.object(Node::Switch(false)),
         b'D' | b'n' => {
            let number = self.double()?;
            self.object(Node::Number(number))
         },
         b's' | b'R' => {
            let at = self.object(Node::Null);
            self.peek()?;
            let kind = self.bytes.byte()?;
            let text = self.text(kind)?;
            if tag == b's' {
               *self.nodes.get_mut(at)? = Node::Text(text);
            } else {
               self.bytes.varint()?;
            }
            at
         },
         b'B' | b'C' => {
            self.bytes.sized()?;
            self.object(Node::Binary)
         },
         b'~' => {
            let size = self.bytes.size()?;
            self.bytes.varint()?;
            self.bytes.take(size)?;
            self.object(Node::Binary)
         },
         b'^' => {
            let id = self.bytes.size()?;
            *self.objects.get(id)?
         },
         b'o' => {
            let at = self.object(Node::Null);
            let all = self.properties(b'{', depth)?;
            self.bytes.varint()?;
            *self.nodes.get_mut(at)? = Node::Object(all);
            at
         },
         b'A' => {
            let at = self.object(Node::Null);
            let mut all = Vec::new();
            for _ in 0..self.bytes.varint()? {
               all.push(self.value(depth)?);
            }
            // A list's own properties are not in its JSON either.
            self.properties(b'$', depth)?;
            self.bytes.varint()?;
            self.bytes.varint()?;
            *self.nodes.get_mut(at)? = Node::List(all);
            at
         },
         b'a' => {
            let at = self.object(Node::Null);
            let size = self.bytes.size()?;
            self.gaps = self.gaps.checked_sub(size)?;
            let gap = self.keep(Node::Undefined);
            let mut all = vec![gap; size];
            for (key, value) in self.properties(b'@', depth)? {
               if let Some(slot) = key.parse().ok().and_then(|at: usize| all.get_mut(at)) {
                  *slot = value;
               }
            }
            self.bytes.varint()?;
            self.bytes.varint()?;
            *self.nodes.get_mut(at)? = Node::List(all);
            at
         },
         b';' => {
            let at = self.object(Node::Null);
            let mut all = Vec::new();
            while !self.ends(b':')? {
               all.push((self.value(depth)?, self.value(depth)?));
            }
            self.bytes.varint()?;
            *self.nodes.get_mut(at)? = Node::Pairs(all);
            at
         },
         b'\'' => {
            let at = self.object(Node::Null);
            let mut all = Vec::new();
            while !self.ends(b',')? {
               all.push(self.value(depth)?);
            }
            self.bytes.varint()?;
            *self.nodes.get_mut(at)? = Node::List(all);
            at
         },
         _ => return None,
      })
   }

   /// Node `at` as JSON, taking what it comes to out of `left`. One that
   /// holds itself runs out of depth.
   fn json(&self, at: usize, depth: usize, left: &mut usize) -> Option<Value> {
      if depth > MAX_DEPTH {
         return None;
      }
      let depth = depth + 1;
      let node = self.nodes.get(at)?;
      let size = match node {
         Node::Text(text) => text.len(),
         Node::Object(all) => all.iter().map(|(key, _)| key.len()).sum(),
         _ => 0,
      };
      *left = left.checked_sub(size + PART)?;
      Some(match node {
         Node::Undefined | Node::Null | Node::Binary => Value::Null,
         Node::Switch(on) => Value::Bool(*on),
         Node::Number(number) => number_json(*number),
         Node::Text(text) => Value::String(text.clone()),
         Node::List(all) => {
            Value::Array(
               all.iter()
                  .map(|at| self.json(*at, depth, left))
                  .collect::<Option<_>>()?,
            )
         },
         Node::Pairs(all) => {
            Value::Array(
               all.iter()
                  .map(|(key, value)| {
                     Some(Value::Array(vec![
                        self.json(*key, depth, left)?,
                        self.json(*value, depth, left)?,
                     ]))
                  })
                  .collect::<Option<_>>()?,
            )
         },
         Node::Object(all) => {
            let mut object = Map::new();
            for (key, value) in all {
               if !matches!(self.nodes.get(*value)?, Node::Undefined) {
                  object.insert(key.clone(), self.json(*value, depth, left)?);
               }
            }
            Value::Object(object)
         },
      })
   }
}

/// A number as JavaScript writes it: a whole one without a point.
#[expect(
   clippy::cast_possible_truncation,
   reason = "only whole numbers a double holds exactly are cast"
)]
fn number_json(number: f64) -> Value {
   const WHOLE: f64 = 9_007_199_254_740_992.0;
   if number.fract() == 0.0 && number.abs() <= WHOLE {
      Value::from(number as i64)
   } else {
      Value::from(number)
   }
}

#[cfg(test)]
mod tests {
   use serde_json::json;

   use super::{
      super::fixture::{
         Js,
         clone,
      },
      *,
   };

   #[test]
   fn plain_data_survives() {
      let value = json!({
         "name": "caf\u{e9}", "emoji": "\u{1F600} hi", "on": true, "off": false, "none": null,
         "list": [1, -2, 3.5, "x", [], {}], "big": 1_735_000_000_000_i64, "7": "seven",
      });
      assert_eq!(read(&clone(&Js::from(&value))), Some(value));
   }

   #[test]
   fn takes_every_kind_of_object() {
      let value = Js::Object(vec![
         ("when", Js::Date(1000.0)),
         ("map", Js::Map(vec![(Js::text("a"), Js::Number(1.0))])),
         ("set", Js::Set(vec![Js::text("b"), Js::Number(-1.0)])),
         ("bytes", Js::View(vec![0, b'V', 3])),
         ("gone", Js::Undefined),
         ("gaps", Js::List(vec![Js::Undefined, Js::Number(2.0)])),
      ]);
      assert_eq!(
         read(&clone(&value)),
         Some(json!({
            "when": 1000, "map": [["a", 1]], "set": ["b", -1], "bytes": null, "gaps": [null, 2],
         }))
      );
   }

   #[test]
   fn reads_what_v8_wrote() {
      // `v8.serialize` of Node 26, its own form of a byte array swapped for
      // the one Blink writes.
      const WRITTEN: &str = concat!(
         "ff0f6f490e2205736576656e2201616105490049024902490349044e0000000000000c4049082201",
         "784004052201e9006308e5652c673dd800de2201772204636166e922016d3b22016b274902220162",
         "2c023a02220164440000000000408f402201755f22016e3022017454220162420201025642000200",
         "220172522201780122036269675a10351cdcdf020000002203626f7873220268692205616761696e",
         "5e01220273706106490a49024001067b0f",
      );
      let bytes = WRITTEN
         .as_bytes()
         .chunks(2)
         .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
         .collect::<Vec<_>>();
      assert_eq!(
         read(&bytes),
         Some(json!({
            "7": "seven", "a": [1, -2, 3.5, null, "x"], "\u{e9}": "\u{65e5}\u{672c}\u{1F600}",
            "w": "caf\u{e9}", "m": [["k", [1, "b"]]], "d": 1000, "n": null, "t": true, "b": null,
            "r": null, "big": null, "box": "hi", "again": [1, -2, 3.5, null, "x"],
            "sp": [null, null, null, null, null, 1],
         }))
      );
   }

   #[test]
   fn other_forms_v8_writes() {
      let read = |body: &[u8]| read(&[&[0xFF, 0x14, 0xFF, 0x0F], body].concat());
      // A list with gaps, a boxed text, an object twice and a pattern.
      assert_eq!(
         read(b"a\x03U\x01\"\x01x@\x01\x03"),
         Some(json!([null, "x", null]))
      );
      assert_eq!(read(b"s\"\x02hi"), Some(json!("hi")));
      assert_eq!(
         read(b"A\x03o\"\x01aT{\x01^\x01R\"\x01.\x00$\x00\x03"),
         Some(json!([{"a": true}, {"a": true}, null]))
      );
      // A buffer by itself, a view of one named by its id, and a big number.
      assert_eq!(
         read(b"A\x03B\x01\x07^\x01VB\x00\x01\x00Z\x10\x01\x02\x03\x04\x05\x06\x07\x08$\x00\x03"),
         Some(json!([null, null, null]))
      );
      // Blink's list of contents, and a value from before it had an envelope.
      assert_eq!(
         super::read(b"\xFF\x15\xFE\0\0\0\0\0\0\0\0\0\0\0\0\xFF\x0FT"),
         Some(json!(true))
      );
      assert_eq!(super::read(b"\xFF\x0DS\x02ok"), Some(json!("ok")));
   }

   #[test]
   fn refuses_what_is_not_plain_or_whole() {
      let read = |body: &[u8]| read(&[&[0xFF, 0x14, 0xFF, 0x0F], body].concat());
      assert_eq!(super::read(b""), None);
      assert_eq!(super::read(b"T"), None);
      assert_eq!(read(b""), None);
      // A file, an unknown id, a list that isn't there, a half letter.
      assert_eq!(read(b"\\b"), None);
      assert_eq!(read(b"^\x00"), None);
      assert_eq!(read(b"A\xFF\xFF\xFF\xFF\x0FT"), None);
      assert_eq!(read(b"a\xFF\xFF\xFF\x0F@\x00\x00"), None);
      assert_eq!(read(b"c\x03abc"), None);
      // One that holds itself, and one nested without end.
      assert_eq!(read(b"o\"\x01a^\x00{\x01"), None);
      assert_eq!(read(&[b"A\x01".repeat(100_000)].concat()), None);
   }

   #[test]
   fn claims_do_not_add_up_to_much_memory() {
      let read = |body: &[u8]| read(&[&[0xFF, 0x14, 0xFF, 0x0F], body].concat());
      // Lists with 40,000 gaps each: one is fine, a second is one too many.
      let gaps = &b"a\xC0\xB8\x02@\x00\xC0\xB8\x02"[..];
      assert!(read(gaps).is_some());
      assert_eq!(read(&[&b"A\x02"[..], gaps, gaps, b"$\x00\x02"].concat()), None);
      // As many parts as there are bytes.
      let mut many = b"A\x80\x80\x80\x04".to_vec();
      many.resize(many.len() + (8 << 20), b'0');
      many.extend(b"$\x00\x80\x80\x80\x04");
      assert_eq!(read(&many), None);
      // An empty list whose own properties, which are left out, all have one
      // long name.
      let named = |times: usize| {
         let mut list = b"A\x00s\"\x80\x80\x04".to_vec();
         list.resize(list.len() + (64 << 10), b'x');
         list.push(b'0');
         list.extend(b"^\x010".repeat(times));
         list.extend(b"$\x00\x00");
         list
      };
      assert_eq!(read(&named(10)), Some(json!([])));
      assert_eq!(read(&named(MOST / (64 << 10))), None);
   }

   #[test]
   fn a_part_used_over_and_over_stays_small() {
      // Thirty lists of the one before, twice: a billion texts.
      let mut body = Vec::new();
      let depth = 30u8;
      body.extend(b"A\x02".repeat(usize::from(depth)));
      body.extend(b"\"\x01x\"\x01x$\x00\x02");
      for at in (0..depth - 1).rev() {
         body.extend([b'^', at + 1, b'$', 0, 2]);
      }
      assert_eq!(read(&[&[0xFF, 0x14, 0xFF, 0x0F], &body[..]].concat()), None);
   }
}
