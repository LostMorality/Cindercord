//! Reads the list of files in a ZIP and unpacks one of them.

/// A ZIP's directory is the last thing in it but for a comment of this size.
const MOST_COMMENT: usize = 65_535;
const NO_DATA: &str = "unexpected EOF";
const BAD_ZIP: &str = "invalid zip data";
const LENGTHS: [(u16, u8); 29] = [
   (3, 0),
   (4, 0),
   (5, 0),
   (6, 0),
   (7, 0),
   (8, 0),
   (9, 0),
   (10, 0),
   (11, 1),
   (13, 1),
   (15, 1),
   (17, 1),
   (19, 2),
   (23, 2),
   (27, 2),
   (31, 2),
   (35, 3),
   (43, 3),
   (51, 3),
   (59, 3),
   (67, 4),
   (83, 4),
   (99, 4),
   (115, 4),
   (131, 5),
   (163, 5),
   (195, 5),
   (227, 5),
   (258, 0),
];
const DISTANCES: [(u16, u8); 30] = [
   (1, 0),
   (2, 0),
   (3, 0),
   (4, 0),
   (5, 1),
   (7, 1),
   (9, 2),
   (13, 2),
   (17, 3),
   (25, 3),
   (33, 4),
   (49, 4),
   (65, 5),
   (97, 5),
   (129, 6),
   (193, 6),
   (257, 7),
   (385, 7),
   (513, 8),
   (769, 8),
   (1025, 9),
   (1537, 9),
   (2049, 10),
   (3073, 10),
   (4097, 11),
   (6145, 11),
   (8193, 12),
   (12_289, 12),
   (16_385, 13),
   (24_577, 13),
];
/// The order a block gives the lengths of its length codes in.
const ORDER: [usize; 19] = [
   16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// One file as the ZIP's directory has it.
pub struct Packed {
   pub path:   String,
   pub size:   usize,
   start:      usize,
   length:     usize,
   compressed: bool,
}

fn bytes<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N], String> {
   data
      .get(at..)
      .and_then(|rest| rest.first_chunk())
      .copied()
      .ok_or_else(|| BAD_ZIP.to_owned())
}

fn short(data: &[u8], at: usize) -> Result<usize, String> {
   bytes(data, at).map(|two| usize::from(u16::from_le_bytes(two)))
}

fn long(data: &[u8], at: usize) -> Result<u32, String> {
   bytes(data, at).map(u32::from_le_bytes)
}

fn size(value: u64) -> Result<usize, String> {
   usize::try_from(value).map_err(|_| BAD_ZIP.to_owned())
}

/// The sizes and place of a file too large for the directory's own fields.
fn wide(extra: &[u8], fields: [u32; 3]) -> Result<[u64; 3], String> {
   let mut values = fields.map(u64::from);
   let mut at = 0;
   while at + 4 <= extra.len() {
      let length = short(extra, at + 2)?;
      if short(extra, at)? == 1 {
         let mut from = at + 4;
         for (value, field) in values.iter_mut().zip(fields) {
            if field == u32::MAX {
               *value = u64::from_le_bytes(bytes(extra, from)?);
               from += 8;
            }
         }
         break;
      }
      at += 4 + length;
   }
   Ok(values)
}

/// How many files the directory has and where it starts.
fn directory(data: &[u8]) -> Result<(usize, usize), String> {
   let last = data.len().checked_sub(22).ok_or(BAD_ZIP)?;
   let end = (last.saturating_sub(MOST_COMMENT)..=last)
      .rev()
      .find(|&at| data[at..].starts_with(b"PK\x05\x06"))
      .ok_or(BAD_ZIP)?;
   let count = short(data, end + 8)?;
   let start = long(data, end + 16)?;
   if start != u32::MAX && count != usize::from(u16::MAX) {
      return Ok((count, start as usize));
   }
   let locator = end.checked_sub(20);
   let Some(locator) = locator.filter(|&at| data[at..].starts_with(b"PK\x06\x07")) else {
      return Ok((count, start as usize));
   };
   let at = size(u64::from_le_bytes(bytes(data, locator + 8)?))?;
   if long(data, at)? != 0x0606_4B50 {
      return Err(BAD_ZIP.to_owned());
   }
   Ok((
      size(u64::from_le_bytes(bytes(data, at + 32)?))?,
      size(u64::from_le_bytes(bytes(data, at + 48)?))?,
   ))
}

/// The files of the ZIP `data`, folders left out. Of two with one path the
/// later counts.
pub fn list(data: &[u8]) -> Result<Vec<Packed>, String> {
   let (count, mut at) = directory(data)?;
   let mut files = Vec::<Packed>::new();
   let mut known = std::collections::HashMap::<String, usize>::new();
   for _ in 0..count {
      if long(data, at)? != 0x0201_4B50 {
         return Err(BAD_ZIP.to_owned());
      }
      let [named, extra, comment] = [
         short(data, at + 28)?,
         short(data, at + 30)?,
         short(data, at + 32)?,
      ];
      let name = data.get(at + 46..at + 46 + named).ok_or(BAD_ZIP)?;
      let more = data
         .get(at + 46 + named..at + 46 + named + extra)
         .ok_or(BAD_ZIP)?;
      let [full, length, header] = wide(more, [
         long(data, at + 24)?,
         long(data, at + 20)?,
         long(data, at + 42)?,
      ])?;
      let path = if short(data, at + 8)? & 0x800 == 0 {
         name.iter().map(|&byte| char::from(byte)).collect()
      } else {
         String::from_utf8_lossy(name).into_owned()
      };
      let compressed = match short(data, at + 10)? {
         0 => false,
         8 => true,
         other => return Err(format!("unknown compression type {other}")),
      };
      at += 46 + named + extra + comment;
      if path.ends_with('/') {
         continue;
      }
      let header = size(header)?;
      if long(data, header)? != 0x0403_4B50 {
         return Err(BAD_ZIP.to_owned());
      }
      let start = header + 30 + short(data, header + 26)? + short(data, header + 28)?;
      let length = size(length)?;
      if start.checked_add(length).is_none_or(|end| end > data.len()) {
         return Err(NO_DATA.to_owned());
      }
      let file = Packed {
         path: path.clone(),
         size: if compressed { size(full)? } else { length },
         start,
         length,
         compressed,
      };
      if let Some(&place) = known.get(&path) {
         files[place] = file;
      } else {
         known.insert(path, files.len());
         files.push(file);
      }
   }
   Ok(files)
}

impl Packed {
   /// The file's own bytes, out of the ZIP `data` it is in.
   pub fn unpack(&self, data: &[u8]) -> Result<Vec<u8>, String> {
      let held = &data[self.start..self.start + self.length];
      if self.compressed {
         inflate(held, self.size).map_err(str::to_owned)
      } else {
         Ok(held.to_vec())
      }
   }
}

struct Bits<'a> {
   data: &'a [u8],
   at:   usize,
   held: u32,
   have: u32,
}

impl Bits<'_> {
   fn take(&mut self, count: u32) -> Result<u32, &'static str> {
      while self.have < count {
         let byte = *self.data.get(self.at).ok_or(NO_DATA)?;
         self.held |= u32::from(byte) << self.have;
         self.at += 1;
         self.have += 8;
      }
      let value = self.held & ((1 << count) - 1);
      self.held >>= count;
      self.have -= count;
      Ok(value)
   }
}

/// A canonical Huffman code: how many codes each length has, and the symbols
/// in their order.
struct Code {
   counts:  [u16; 16],
   symbols: Vec<u16>,
}

impl Code {
   fn new(lengths: &[u8]) -> Self {
      let mut counts = [0; 16];
      for &length in lengths {
         counts[usize::from(length)] += 1;
      }
      counts[0] = 0;
      let mut next = [0; 16];
      for length in 1..16 {
         next[length] = next[length - 1] + usize::from(counts[length - 1]);
      }
      let mut symbols = vec![0; lengths.iter().filter(|&&length| length > 0).count()];
      for (symbol, &length) in (0..).zip(lengths) {
         if length > 0 {
            symbols[next[usize::from(length)]] = symbol;
            next[usize::from(length)] += 1;
         }
      }
      Self { counts, symbols }
   }

   fn read(&self, bits: &mut Bits<'_>) -> Result<usize, &'static str> {
      let (mut code, mut first, mut index) = (0, 0, 0);
      for count in &self.counts[1..] {
         let count = u32::from(*count);
         code |= bits.take(1)?;
         if code < first + count {
            return Ok(usize::from(self.symbols[(index + code - first) as usize]));
         }
         index += count;
         first = (first + count) << 1;
         code <<= 1;
      }
      Err("invalid length/literal")
   }
}

fn fixed() -> (Code, Code) {
   let mut lengths = [8; 288];
   lengths[144..256].fill(9);
   lengths[256..280].fill(7);
   (Code::new(&lengths), Code::new(&[5; 30]))
}

fn dynamic(bits: &mut Bits<'_>) -> Result<(Code, Code), &'static str> {
   let literals = bits.take(5)? as usize + 257;
   let distances = bits.take(5)? as usize + 1;
   let given = bits.take(4)? as usize + 4;
   let mut own = [0; 19];
   for &place in &ORDER[..given] {
      own[place] = bits.take(3)?.to_le_bytes()[0];
   }
   let code = Code::new(&own);
   let mut lengths = Vec::with_capacity(literals + distances);
   while lengths.len() < literals + distances {
      let (value, times) = match code.read(bits)? {
         16 => {
            let last = *lengths.last().ok_or("invalid length/literal")?;
            (last, bits.take(2)? + 3)
         },
         17 => (0, bits.take(3)? + 3),
         18 => (0, bits.take(7)? + 11),
         symbol => (symbol.to_le_bytes()[0], 1),
      };
      lengths.extend(std::iter::repeat_n(value, times as usize));
   }
   lengths.truncate(literals + distances);
   Ok((
      Code::new(&lengths[..literals]),
      Code::new(&lengths[literals..]),
   ))
}

/// Unpacks DEFLATE `data` into `most` bytes and no more.
fn inflate(data: &[u8], most: usize) -> Result<Vec<u8>, &'static str> {
   let mut bits = Bits {
      data,
      at: 0,
      held: 0,
      have: 0,
   };
   let mut out = Vec::with_capacity(most.min(1 << 24));
   loop {
      let last = bits.take(1)? == 1;
      let (literals, distances) = match bits.take(2)? {
         0 => {
            bits.held = 0;
            bits.have = 0;
            let length = data
               .get(bits.at..bits.at + 2)
               .map(|two| usize::from(two[0]) | usize::from(two[1]) << 8)
               .ok_or(NO_DATA)?;
            let from = bits.at + 4;
            out.extend_from_slice(data.get(from..from + length).ok_or(NO_DATA)?);
            bits.at = from + length;
            if out.len() >= most || last {
               break;
            }
            continue;
         },
         1 => fixed(),
         2 => dynamic(&mut bits)?,
         _ => return Err("invalid block type"),
      };
      loop {
         let symbol = literals.read(&mut bits)?;
         if symbol < 256 {
            out.push(symbol.to_le_bytes()[0]);
         } else if symbol == 256 {
            break;
         } else {
            let &(base, extra) = LENGTHS.get(symbol - 257).ok_or("invalid length/literal")?;
            let length = usize::from(base) + bits.take(u32::from(extra))? as usize;
            let &(base, extra) = distances
               .read(&mut bits)
               .ok()
               .and_then(|symbol| DISTANCES.get(symbol))
               .ok_or("invalid distance")?;
            let back = usize::from(base) + bits.take(u32::from(extra))? as usize;
            let from = out.len().checked_sub(back).ok_or("invalid distance")?;
            for at in from..from + length {
               out.push(out[at]);
            }
         }
         if out.len() > most {
            break;
         }
      }
      if last || out.len() >= most {
         break;
      }
   }
   out.truncate(most);
   Ok(out)
}
