//! SymSpell's full English lists: downloaded once from the same pinned files as
//! the original, checked against their SHA-256 and kept in the plugin's
//! database.

use crate::sunbird::plugin::{
   database::{
      self,
      Value,
   },
   http::{
      FetchError,
      Method,
      Request,
      fetch,
   },
   log::{
      Level,
      write,
   },
};

struct Source {
   name:   &'static str,
   url:    &'static str,
   sha256: &'static str,
}

const WORDS: Source = Source {
   name:   "unigrams",
   url:    "https://cdn.jsdelivr.net/gh/wolfgarbe/SymSpell@91fe939e9c1259813ee817e95239629c5badf8ec/SymSpell/frequency_dictionary_en_82_765.txt",
   sha256: "c604e1121e398ae7c7fbf777f11e0a0f2fa66eda932cb9fba1321466cf3acd7b",
};
const PAIRS: Source = Source {
   name:   "bigrams",
   url:    "https://cdn.jsdelivr.net/gh/wolfgarbe/SymSpell@91fe939e9c1259813ee817e95239629c5badf8ec/SymSpell/frequency_bigramdictionary_en_243_342.txt",
   sha256: "fd892a160184101dd7ae807ac5a302d01fcea1c47304181a8ed7ed9c94545bcd",
};
/// How much of a list one row holds. The host takes no value over 4 MB.
const PART: usize = 2 << 20;
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS lists (name TEXT PRIMARY KEY, data BLOB NOT NULL)";

pub struct Lists {
   pub words:  Option<String>,
   pub pairs:  Option<String>,
   /// Whether one of them could not be had.
   pub failed: bool,
}

/// The name part `at` of `source` is kept under.
fn part(source: &Source, at: usize) -> Value {
   Value::Text(format!("{}:{at}", source.name))
}

/// The kept copy if it is whole.
async fn kept(source: &Source) -> Option<Vec<u8>> {
   let mut data = Vec::new();
   for at in 0.. {
      let found = database::query("SELECT data FROM lists WHERE name = ?".to_owned(), vec![
         part(source, at),
      ])
      .await
      .inspect_err(|err| {
         write(Level::Warn, &format!("The kept {} can't be read: {err}", source.name));
      })
      .ok()?;
      match found
         .rows
         .into_iter()
         .next()
         .and_then(|row| row.into_iter().next())
      {
         Some(Value::Blob(bytes)) => data.extend(bytes),
         _ => break,
      }
   }
   (sha256(&data) == source.sha256).then_some(data)
}

async fn download(source: &Source) -> Result<Vec<u8>, String> {
   let name = source.name;
   let response = fetch(Request {
      method:  Method::Get,
      url:     source.url.to_owned(),
      headers: vec![("User-Agent".to_owned(), "Autocorrect".to_owned())],
      body:    None,
   })
   .await
   .map_err(|err| {
      match err {
         FetchError::BadUrl => format!("{name}: bad address"),
         FetchError::Timeout => format!("{name}: the download stopped"),
         FetchError::TooLarge => format!("{name}: too large"),
         FetchError::Network(why) => format!("{name}: {why}"),
      }
   })?;
   if response.status != 200 {
      return Err(format!("{name}: HTTP {}", response.status));
   }
   if sha256(&response.body) != source.sha256 {
      return Err(format!("{name}: the downloaded file didn't match its checksum"));
   }
   // A copy that can't be kept must not throw away a good download.
   for (at, bytes) in response.body.chunks(PART).enumerate() {
      if let Err(err) = database::execute(
         "INSERT OR REPLACE INTO lists(name, data) VALUES(?, ?)".to_owned(),
         vec![part(source, at), Value::Blob(bytes.to_vec())],
      )
      .await
      {
         write(Level::Warn, &format!("The {name} couldn't be kept: {err}"));
         break;
      }
   }
   Ok(response.body)
}

async fn get(source: &Source) -> Option<String> {
   let data = match kept(source).await {
      Some(data) => data,
      None => {
         match download(source).await {
            Ok(data) => data,
            Err(err) => {
               write(Level::Warn, &format!("Some word lists couldn't be downloaded: {err}"));
               return None;
            },
         }
      },
   };
   Some(String::from_utf8_lossy(&data).into_owned())
}

pub async fn load() -> Lists {
   if let Err(err) = database::execute(SCHEMA.to_owned(), Vec::new()).await {
      write(Level::Warn, &format!("No place to keep the word lists: {err}"));
   }
   let words = get(&WORDS).await;
   let pairs = get(&PAIRS).await;
   Lists {
      failed: words.is_none() || pairs.is_none(),
      words,
      pairs,
   }
}

const ROUND: [u32; 64] = [
   0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
   0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
   0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
   0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
   0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
   0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
   0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
   0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
];

/// The SHA-256 of `data` in lowercase hex.
fn sha256(data: &[u8]) -> String {
   let mut state: [u32; 8] = [
      0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
   ];
   let (blocks, rest) = data.as_chunks::<64>();
   for block in blocks {
      compress(&mut state, block);
   }
   let mut tail = rest.to_vec();
   tail.push(0x80);
   while tail.len() % 64 != 56 {
      tail.push(0);
   }
   tail.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
   for block in tail.as_chunks::<64>().0 {
      compress(&mut state, block);
   }
   state.iter().map(|word| format!("{word:08x}")).collect()
}

fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
   let mut words = [0u32; 64];
   for (word, bytes) in words.iter_mut().zip(block.as_chunks::<4>().0) {
      *word = u32::from_be_bytes(*bytes);
   }
   for i in 16..64 {
      let (a, b) = (words[i - 15], words[i - 2]);
      let low = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
      let high = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
      words[i] = words[i - 16]
         .wrapping_add(low)
         .wrapping_add(words[i - 7])
         .wrapping_add(high);
   }
   let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
   for (word, round) in words.iter().zip(ROUND) {
      let one = h
         .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
         .wrapping_add((e & f) ^ (!e & g))
         .wrapping_add(round)
         .wrapping_add(*word);
      let two = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
         .wrapping_add((a & b) ^ (a & c) ^ (b & c));
      (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(one), c, b, a, one.wrapping_add(two));
   }
   for (held, new) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
      *held = held.wrapping_add(new);
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn hashes_like_everyone_else() {
      assert_eq!(
         sha256(b"abc"),
         "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
      );
      assert_eq!(sha256(&[b'a'; 119]), "31eba51c313a5c08226adf18d4a359cfdfd8d2e816b13f4af952f7ea6584dcfb");
   }
}
