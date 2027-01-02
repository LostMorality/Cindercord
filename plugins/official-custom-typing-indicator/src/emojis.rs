//! The emoji to pick from: Discord's own by the names it gives them, and those
//! of the account's servers.

use std::{
   cell::RefCell,
   cmp::Reverse,
};

use crate::{
   Emoji,
   ToJson as _,
   sunbird::plugin::{
      host::current_user,
      json::Value,
      log::{
         Level,
         write,
      },
      storage,
      stores::{
         Cell,
         sql,
      },
   },
};

/// Discord's emoji in the order of its picker, each with its names.
const TABLE: &str = include_str!("emojis.txt");
/// The most the picker shows.
const SHOWN: usize = 80;
/// How many of the most used ones Discord lists.
const FREQUENT: usize = 42;
const SURPRISES: usize = 400;
/// Where the liked emoji of an account are kept, followed by its id. Alone it
/// is where they were before each account had its own.
const LIKED: &str = "liked";

/// Of `FrecencyUserSettings`: `favorite_emojis`, `emoji_frecency`, and the list
/// in each.
const FAVORITES_FIELD: u64 = 5;
const FREQUENT_FIELD: u64 = 6;
const LIST_FIELD: u64 = 1;

/// The rows Discord keeps the account's settings in, each a protobuf.
const PRELOADED_ROW: &str = "settings.preloaded";
const FRECENCY_ROW: &str = "settings.frecency";
/// Of `PreloadedUserSettings`: `text_and_images`, and its `diversity_surrogate`
/// and `animate_emoji`.
const TEXT_FIELD: u64 = 6;
const TONE_FIELD: u64 = 1;
const ANIMATE_FIELD: u64 = 14;

struct Custom {
   id:       String,
   name:     String,
   animated: bool,
}

#[derive(Default)]
struct Known {
   /// Whose emoji settings these are.
   user:      Option<u64>,
   customs:   Vec<Custom>,
   /// Custom emoji by id and others by name.
   favorites: Vec<String>,
   frequent:  Vec<String>,
   /// The skin tone the account picked for its emoji.
   tone:      Option<char>,
   /// Whether the account turned off Play animated emoji.
   still:     bool,
}

thread_local! {
   static KNOWN: RefCell<Known> = RefCell::default();
}

impl Custom {
   fn emoji(&self) -> Emoji {
      Emoji::Custom(self.id.clone(), self.animated)
   }
}

impl Known {
   /// Forgets the emoji settings of the account that was in front before.
   fn settle(&mut self) {
      let user = current_user();
      if self.user != user {
         *self = Self {
            user,
            customs: std::mem::take(&mut self.customs),
            ..Self::default()
         };
      }
   }

   fn unicode(&self, emoji: &str) -> Emoji {
      Emoji::Unicode(
         self
            .tone
            .map_or_else(|| emoji.to_owned(), |tone| toned(emoji, tone)),
      )
   }

   fn liked(&self) -> Vec<Emoji> {
      self
         .favorites
         .iter()
         .chain(&self.frequent)
         .filter_map(|key| {
            if key.bytes().all(|letter| letter.is_ascii_digit()) {
               return self
                  .customs
                  .iter()
                  .find(|custom| custom.id == *key)
                  .map(Custom::emoji);
            }
            unicode()
               .find(|(emoji, names)| {
                  *emoji == key.as_str() || names.split(' ').any(|name| name == key.as_str())
               })
               .map(|(emoji, _)| self.unicode(emoji))
         })
         .collect()
   }

   fn all(&self) -> impl Iterator<Item = Emoji> {
      unicode()
         .map(|(emoji, _)| self.unicode(emoji))
         .chain(self.customs.iter().map(Custom::emoji))
   }

   /// The emoji named like `query`, those whose name starts with it first.
   fn named(&self, query: &str) -> Vec<Emoji> {
      let (mut first, mut rest) = (Vec::new(), Vec::new());
      let mut add = |place: Option<usize>, emoji: &dyn Fn() -> Emoji| {
         match place {
            Some(0) => first.push(emoji()),
            Some(_) => rest.push(emoji()),
            None => {},
         }
      };
      for custom in &self.customs {
         add(custom.name.to_lowercase().find(query), &|| custom.emoji());
      }
      for (emoji, names) in unicode() {
         let place = names.split(' ').filter_map(|name| name.find(query)).min();
         add(place, &|| self.unicode(emoji));
      }
      first.append(&mut rest);
      first
   }
}

fn unicode() -> impl Iterator<Item = (&'static str, &'static str)> {
   TABLE.lines().filter_map(|line| line.split_once(' '))
}

/// Whether a skin tone can follow `letter`. Those of two people are left out,
/// which take one for each.
const fn takes_tone(letter: char) -> bool {
   matches!(
      letter,
      '\u{261D}'
         | '\u{26F9}'
         | '\u{270A}'..='\u{270D}'
         | '\u{1F385}'
         | '\u{1F3C2}'..='\u{1F3C4}'
         | '\u{1F3C7}'
         | '\u{1F3CA}'..='\u{1F3CC}'
         | '\u{1F442}'..='\u{1F443}'
         | '\u{1F446}'..='\u{1F450}'
         | '\u{1F466}'..='\u{1F469}'
         | '\u{1F470}'..='\u{1F478}'
         | '\u{1F47C}'
         | '\u{1F481}'..='\u{1F483}'
         | '\u{1F485}'..='\u{1F487}'
         | '\u{1F4AA}'
         | '\u{1F574}'..='\u{1F575}'
         | '\u{1F57A}'
         | '\u{1F590}'
         | '\u{1F595}'..='\u{1F596}'
         | '\u{1F645}'..='\u{1F647}'
         | '\u{1F64B}'..='\u{1F64F}'
         | '\u{1F6A3}'
         | '\u{1F6B4}'..='\u{1F6B6}'
         | '\u{1F6C0}'
         | '\u{1F6CC}'
         | '\u{1F90C}'
         | '\u{1F90F}'
         | '\u{1F918}'..='\u{1F91C}'
         | '\u{1F91E}'..='\u{1F91F}'
         | '\u{1F926}'
         | '\u{1F930}'..='\u{1F939}'
         | '\u{1F93D}'..='\u{1F93E}'
         | '\u{1F977}'
         | '\u{1F9B5}'..='\u{1F9B6}'
         | '\u{1F9B8}'..='\u{1F9B9}'
         | '\u{1F9BB}'
         | '\u{1F9CD}'..='\u{1F9CF}'
         | '\u{1F9D1}'..='\u{1F9DD}'
         | '\u{1FAC3}'..='\u{1FAC5}'
         | '\u{1FAF0}'..='\u{1FAF8}'
   )
}

/// `emoji` in the skin tone `tone`, as it is where it takes none.
fn toned(emoji: &str, tone: char) -> String {
   let mut places = emoji
      .char_indices()
      .filter(|&(_, letter)| takes_tone(letter));
   let (Some((at, letter)), None) = (places.next(), places.next()) else {
      return emoji.to_owned();
   };
   let (person, rest) = emoji.split_at(at + letter.len_utf8());
   format!("{person}{tone}{}", rest.trim_start_matches('\u{FE0F}'))
}

/// Whether animated emoji play, as the account's own setting has it.
pub fn animate() -> bool {
   KNOWN.with_borrow(|known| !known.still)
}

/// `text` when it is one emoji Discord has, whatever its skin tone.
fn typed(text: &str) -> Option<Emoji> {
   let bare = |text: &str| {
      text
         .chars()
         .filter(|letter| !matches!(letter, '\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}'))
         .collect::<String>()
   };
   let text = text.trim();
   let wanted = bare(text);
   (!wanted.is_empty() && unicode().any(|(emoji, _)| bare(emoji) == wanted))
      .then(|| Emoji::Unicode(text.to_owned()))
}

/// What the picker shows for `query`: without one the favorite and most used
/// emoji, or all where Discord told of none.
pub fn found(query: &str) -> Vec<Emoji> {
   let wanted = query.trim().replace(':', "").to_lowercase();
   KNOWN.with_borrow(|known| {
      let pool = if wanted.is_empty() {
         let liked = known.liked();
         if liked.is_empty() {
            known.all().take(SHOWN).collect()
         } else {
            liked
         }
      } else {
         known.named(&wanted)
      };
      let mut found = Vec::<Emoji>::new();
      for emoji in pool {
         if found.len() == SHOWN {
            break;
         }
         if !found.contains(&emoji) {
            found.push(emoji);
         }
      }
      if found.is_empty() {
         found.extend(typed(query));
      }
      found
   })
}

/// What Discord calls `emoji`, or the emoji itself where that was typed in.
pub fn label(emoji: &Emoji) -> String {
   KNOWN.with_borrow(|known| {
      let name = match emoji {
         Emoji::Custom(id, _) => {
            known
               .customs
               .iter()
               .find(|custom| custom.id == *id)
               .map(|custom| custom.name.as_str())
         },
         Emoji::Unicode(text) => {
            unicode()
               .find(|(plain, _)| plain == text || known.unicode(plain) == *emoji)
               .and_then(|(_, names)| names.split(' ').next())
         },
      };
      match (name, emoji) {
         (Some(name), _) => format!(":{name}:"),
         (None, Emoji::Unicode(text)) => text.clone(),
         (None, Emoji::Custom(..)) => String::new(),
      }
   })
}

/// What a surprise is drawn from.
pub fn surprises() -> Vec<Emoji> {
   KNOWN.with_borrow(|known| {
      let mut pool = known.liked();
      pool.extend(known.all().take(SURPRISES));
      pool
   })
}

/// Row `key` of the account's settings in Discord's cache.
async fn kept(key: &str) -> Option<Vec<u8>> {
   let found = sql(
      "SELECT v FROM user_settings_proto WHERE k = ? LIMIT 1".to_owned(),
      vec![key.to_owned()],
   )
   .await
   .ok()?;
   match found.rows.into_iter().next()?.into_iter().next()? {
      Cell::Blob(bytes) => Some(bytes),
      _ => None,
   }
}

/// Reads the emoji of the account's servers and its emoji settings from
/// Discord's cache, and where that lacks the liked ones, those told of before.
pub async fn load() {
   let user = current_user();
   let found = sql(
      "SELECT json_extract(e.value, '$.id'), json_extract(e.value, '$.name'), \
       coalesce(json_extract(e.value, '$.animated'), 0) FROM guild_emojis AS g, \
       json_each(CAST(g.v AS TEXT)) AS e WHERE coalesce(json_extract(e.value, '$.available'), 1)"
         .to_owned(),
      Vec::new(),
   )
   .await;
   let customs = match found {
      Ok(found) => {
         found
            .rows
            .iter()
            .filter_map(|row| {
               let id = match row.first()? {
                  Cell::Text(id) => id.clone(),
                  Cell::Integer(id) => id.to_string(),
                  _ => return None,
               };
               let Cell::Text(name) = row.get(1)? else {
                  return None;
               };
               Some(Custom {
                  id,
                  name: name.clone(),
                  animated: matches!(row.get(2), Some(Cell::Integer(1))),
               })
            })
            .collect()
      },
      Err(err) => {
         write(Level::Warn, &format!("reading server emojis: {err}"));
         Vec::new()
      },
   };
   let (look, liked) = (kept(PRELOADED_ROW).await, kept(FRECENCY_ROW).await);
   // Another account came to the front, which has them read anew.
   if current_user() != user {
      return;
   }
   KNOWN.with_borrow_mut(Known::settle);
   if let Some(settings) = look {
      KNOWN.with_borrow_mut(|known| (known.tone, known.still) = (None, false));
      learn_look(&settings);
   }
   if let Some(settings) = liked {
      learn_liked(&settings);
   }
   KNOWN.with_borrow_mut(|known| {
      known.customs = customs;
      if known.favorites.is_empty()
         && known.frequent.is_empty()
         && let Some(text) = stored(user)
         && let Some(kept) = Value::parse(&text)
      {
         let list = |key: &str| {
            kept
               .get(key)
               .map(|list| list.items())
               .unwrap_or_default()
               .iter()
               .filter_map(Value::text)
               .collect()
         };
         known.favorites = list("favorites");
         known.frequent = list("frequent");
      }
   });
}

/// What was kept of `user`'s liked emoji. Those from before each account had
/// its own become the first one's that asks.
fn stored(user: Option<u64>) -> Option<String> {
   let own = user.and_then(|user| storage::get(&format!("{LIKED}-{user}")));
   own.or_else(|| {
      let old = storage::get(LIKED)?;
      store(user, &old);
      Some(old)
   })
}

fn store(user: Option<u64>, liked: &str) {
   let Some(user) = user else {
      return;
   };
   match storage::set(&format!("{LIKED}-{user}"), liked) {
      Ok(()) => storage::delete(LIKED),
      Err(err) => write(Level::Warn, &format!("saving liked emoji: {}", err.name())),
   }
}

/// Takes the favorite and most used emoji from the account's saved settings, a
/// base64 protobuf. Whether it has any.
pub fn learn(proto: &str) -> bool {
   base64(proto).is_some_and(|bytes| learn_liked(&bytes))
}

/// Takes the skin tone and whether emoji play from an update of the account's
/// settings, a base64 protobuf. Whether it has either.
pub fn learn_settings(proto: &str) -> bool {
   base64(proto).is_some_and(|bytes| learn_look(&bytes))
}

fn learn_look(bytes: &[u8]) -> bool {
   let Some(text) = message(bytes, TEXT_FIELD) else {
      return false;
   };
   let (tone, animate) = (message(text, TONE_FIELD), message(text, ANIMATE_FIELD));
   KNOWN.with_borrow_mut(|known| {
      known.settle();
      // An update can leave out what it doesn't change.
      if let Some(tone) = tone {
         known.tone = message(tone, 1)
            .and_then(|tone| str::from_utf8(tone).ok()?.chars().next())
            .filter(|tone| matches!(tone, '\u{1F3FB}'..='\u{1F3FF}'));
      }
      if let Some(animate) = animate {
         known.still = number(animate, 1) == 0;
      }
   });
   tone.is_some() || animate.is_some()
}

fn learn_liked(bytes: &[u8]) -> bool {
   let (favorites, frequent) = (favorites_in(bytes), frequent_in(bytes));
   if favorites.is_none() && frequent.is_none() {
      return false;
   }
   let kept = KNOWN.with_borrow_mut(|known| {
      known.settle();
      // An update can leave out what it doesn't change.
      if let Some(favorites) = favorites {
         known.favorites = favorites;
      }
      if let Some(frequent) = frequent {
         known.frequent = frequent;
      }
      let list = |names: &[String]| {
         names
            .iter()
            .map(|name| name.to_json())
            .collect::<Vec<_>>()
            .join(",")
      };
      format!(
         "{{\"favorites\":[{}],\"frequent\":[{}]}}",
         list(&known.favorites),
         list(&known.frequent)
      )
   });
   store(current_user(), &kept);
   true
}

fn favorites_in(bytes: &[u8]) -> Option<Vec<String>> {
   let names = messages(message(bytes, FAVORITES_FIELD)?, LIST_FIELD)
      .filter_map(|name| String::from_utf8(name.to_vec()).ok())
      .collect();
   Some(names)
}

/// The most used first, by `frecency` (3) and then `total_uses` (1) of each
/// entry's value (2).
fn frequent_in(bytes: &[u8]) -> Option<Vec<String>> {
   let mut used = messages(message(bytes, FREQUENT_FIELD)?, LIST_FIELD)
      .filter_map(|entry| {
         let name = String::from_utf8(message(entry, 1)?.to_vec()).ok()?;
         let item = message(entry, 2)?;
         Some((number(item, 3), number(item, 1), name))
      })
      .collect::<Vec<_>>();
   used.sort_by_key(|&(one, two, ..)| Reverse((one, two)));
   used.truncate(FREQUENT);
   Some(used.into_iter().map(|(.., name)| name).collect())
}

enum Part<'a> {
   Number(u64),
   Bytes(&'a [u8]),
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
   let mut value = 0;
   for shift in (0..64).step_by(7) {
      let (byte, rest) = bytes.split_first()?;
      *bytes = rest;
      value |= u64::from(byte & 0x7F) << shift;
      if byte & 0x80 == 0 {
         return Some(value);
      }
   }
   None
}

/// The fields of a protobuf, up to one that doesn't parse.
fn parts(mut bytes: &[u8]) -> impl Iterator<Item = (u64, Part<'_>)> {
   std::iter::from_fn(move || {
      loop {
         let key = varint(&mut bytes)?;
         let size = match key & 7 {
            0 => return Some((key >> 3, Part::Number(varint(&mut bytes)?))),
            1 => 8,
            2 => usize::try_from(varint(&mut bytes)?).ok()?,
            5 => 4,
            _ => return None,
         };
         let (body, rest) = bytes.split_at_checked(size)?;
         bytes = rest;
         if key & 7 == 2 {
            return Some((key >> 3, Part::Bytes(body)));
         }
      }
   })
}

fn messages(bytes: &[u8], wanted: u64) -> impl Iterator<Item = &[u8]> {
   parts(bytes).filter_map(move |(field, part)| {
      match part {
         Part::Bytes(body) if field == wanted => Some(body),
         _ => None,
      }
   })
}

fn message(bytes: &[u8], wanted: u64) -> Option<&[u8]> {
   messages(bytes, wanted).last()
}

fn number(bytes: &[u8], wanted: u64) -> u64 {
   parts(bytes)
      .filter_map(|(field, part)| {
         match part {
            Part::Number(number) if field == wanted => Some(number),
            _ => None,
         }
      })
      .last()
      .unwrap_or(0)
}

fn base64(text: &str) -> Option<Vec<u8>> {
   let mut out = Vec::with_capacity(text.len() * 3 / 4);
   let (mut bits, mut count) = (0_u32, 0_u32);
   for byte in text.bytes() {
      let value = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'+' | b'-' => 62,
         b'/' | b'_' => 63,
         b'=' | b'\n' | b'\r' => continue,
         _ => return None,
      };
      bits = bits << 6 | u32::from(value);
      count += 6;
      if count >= 8 {
         count -= 8;
         out.push((bits >> count & 0xFF) as u8);
         bits &= (1 << count) - 1;
      }
   }
   Some(out)
}
