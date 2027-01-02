//! Synced lyrics from Lyrica, and their translations and romanizations from
//! Google Translate.

use std::collections::{
   HashMap,
   HashSet,
};

use crate::{
   ToJson as _,
   options,
   sunbird::plugin::{
      json::Value,
      log::{
         Level,
         write,
      },
      storage,
      ui::notify,
   },
   web,
};

const LYRICA: &str = "https://lyrica.thororen.com/lyrics/";
const GOOGLE: &str = "https://translate.googleapis.com/translate_a/single";
const CACHED: &str = "lyrics:";
pub const ORIGINAL: &str = "Lyrica";
const TRANSLATED: &str = "Translated";
const ROMANIZED: &str = "Romanized";
/// The versions of a song's lyrics, those made from the first after it.
pub const VERSIONS: [&str; 3] = [ORIGINAL, TRANSLATED, ROMANIZED];
/// A line that ended this long ago is no longer the current one.
const LINE_SECONDS: f64 = 8.0;

#[derive(Clone, PartialEq)]
pub struct Line {
   /// Seconds into the song.
   pub time: f64,
   /// `None` for a stretch without words.
   pub text: Option<String>,
}

/// The line sung `position` milliseconds into the song, and the one after it.
/// With `fades` a line is over some seconds after it began.
pub fn indexes(lines: &[Line], position: f64, fades: bool) -> (Option<usize>, Option<usize>) {
   let at = (position + options::delay()) / 1000.0;
   let begun = lines.partition_point(|line| line.time <= at);
   let current = begun
      .checked_sub(1)
      .filter(|&current| !fades || at - lines[current].time <= LINE_SECONDS);
   (current, (begun < lines.len()).then_some(begun))
}

/// `Err` when the network failed, `None` for a song without synced lyrics.
pub async fn fetch(artist: &str, song: &str) -> Result<Option<Vec<Line>>, String> {
   let query = web::query(&[("artist", artist), ("song", song), ("timestamps", "true")]);
   let response = web::read(format!("{LYRICA}?{query}")).await?;
   if !(200..300).contains(&response.status) {
      return Ok(None);
   }
   let json = std::str::from_utf8(&response.body)
      .ok()
      .and_then(Value::parse)
      .ok_or("not JSON")?;
   if json
      .get("status")
      .and_then(|status| status.text())
      .as_deref()
      != Some("success")
   {
      return Ok(None);
   }
   let lines = json
      .get("data")
      .and_then(|data| data.get("timed_lyrics"))
      .map(|lines| lines.items())
      .unwrap_or_default()
      .iter()
      .map(|line| {
         let text = line.get("text").and_then(|text| text.text());
         Line {
            time: line
               .get("start_time")
               .and_then(|time| time.number())
               .unwrap_or(0.0)
               / 1000.0,
            text: text
               .map(|text| text.trim().to_owned())
               .filter(|text| !text.is_empty() && text != "\u{266a}"),
         }
      })
      .collect::<Vec<_>>();
   Ok((!lines.is_empty()).then_some(lines))
}

fn encoded(lines: &[Line]) -> String {
   let lines = lines
      .iter()
      .map(|line| {
         let text = line
            .text
            .as_ref()
            .map_or_else(|| "null".to_owned(), |text| text.to_json());
         format!(r#"{{"time":{},"text":{text}}}"#, line.time)
      })
      .collect::<Vec<_>>();
   format!("[{}]", lines.join(","))
}

fn decoded(lines: &Value) -> Vec<Line> {
   lines
      .items()
      .iter()
      .filter_map(|line| {
         Some(Line {
            time: line.get("time")?.number()?,
            text: line.get("text").and_then(|text| text.text()),
         })
      })
      .collect()
}

/// Songs known to have no lyrics, until Discord restarts.
#[derive(Default)]
pub struct Missing(HashSet<String>);

impl Missing {
   pub fn has(&self, id: &str) -> bool {
      self.0.contains(id)
   }

   pub fn add(&mut self, id: String) {
      self.0.insert(id);
   }
}

fn save(id: &str, version: &str, lines: &[Line]) {
   let key = format!("{CACHED}{id}");
   let song = storage::get(&key)
      .as_deref()
      .and_then(Value::parse)
      .or_else(|| Value::parse("{}"));
   if let Some(song) = song
      && song.set(version, &encoded(lines))
      && let Err(err) = storage::set(&key, &song.to_text())
   {
      write(Level::Warn, &format!("saving lyrics: {}", err.name()));
   }
}

/// The versions of the song `id` that are kept.
pub fn versions(id: &str) -> Vec<&'static str> {
   let song = storage::get(&format!("{CACHED}{id}")).as_deref().and_then(Value::parse);
   VERSIONS
      .into_iter()
      .filter(|version| song.as_ref().is_some_and(|song| song.get(version).is_some()))
      .collect()
}

pub fn saved(id: &str, version: &str) -> Option<Vec<Line>> {
   let song = Value::parse(&storage::get(&format!("{CACHED}{id}"))?)?;
   Some(decoded(&song.get(version)?)).filter(|lines| !lines.is_empty())
}

pub fn purge() {
   for key in storage::keys() {
      if key.starts_with(CACHED) {
         storage::delete(&key);
      }
   }
}

pub fn forget_translations() {
   for key in storage::keys() {
      if key.starts_with(CACHED)
         && let Some(song) = storage::get(&key).as_deref().and_then(Value::parse)
         && song.remove(TRANSLATED)
      {
         let _ = storage::set(&key, &song.to_text());
      }
   }
}

/// The lyrics of the song `id` as Lyrica has them.
pub async fn original(id: &str, artist: &str, song: &str) -> Result<Option<Vec<Line>>, String> {
   if let Some(lines) = saved(id, ORIGINAL) {
      return Ok(Some(lines));
   }
   let lines = fetch(artist, song).await?;
   if let Some(lines) = &lines {
      save(id, ORIGINAL, lines);
   }
   Ok(lines)
}

pub fn failed(title: &str, body: &str) {
   if options::on(options::TOASTS) {
      notify(title, Some(body), false);
   }
}

/// Whether `lines` are in letters that need no romanization.
pub fn is_plain(lines: &[Line]) -> bool {
   lines
      .iter()
      .flat_map(|line| &line.text)
      .all(|text| text.is_ascii())
}

/// `lines` translated or romanized as `to` says, or `None` where they are to
/// stay as they are. Gives up once `current` is false.
pub async fn converted(
   id: &str,
   lines: Option<&[Line]>,
   to: &str,
   current: impl Fn() -> bool,
) -> Option<Vec<Line>> {
   let romanize = to == ROMANIZED;
   let Some(lines) = lines else {
      failed(
         "No lyrics",
         if romanize {
            "No lyrics to romanize"
         } else {
            "No lyrics to translate"
         },
      );
      return None;
   };
   if let Some(lines) = saved(id, to) {
      return Some(lines);
   }
   if romanize && is_plain(lines) {
      return None;
   }
   let done = google(lines, romanize, &current).await;
   if !current() {
      return None;
   }
   if let Some(lines) = &done {
      save(id, to, lines);
   } else {
      failed(
         "Lyrics fetch failed",
         if romanize {
            "Failed to fetch romanization"
         } else {
            "Failed to fetch translation"
         },
      );
   }
   done
}

/// One request after the other for each different line.
async fn google(lines: &[Line], romanize: bool, current: &impl Fn() -> bool) -> Option<Vec<Line>> {
   let language = if romanize {
      String::new()
   } else {
      options::language()
   };
   let mut known = HashMap::<&str, Option<String>>::new();
   let mut answered = false;
   for text in lines.iter().filter_map(|line| line.text.as_deref()) {
      if known.contains_key(text) {
         continue;
      }
      if !current() {
         return None;
      }
      let query = web::query(&[
         ("client", "gtx"),
         ("sl", "auto"),
         ("tl", &language),
         ("dt", if romanize { "rm" } else { "t" }),
         ("dj", "1"),
         ("source", "input"),
         ("q", text),
      ]);
      let response = web::read(format!("{GOOGLE}?{query}")).await.ok()?;
      if response.status == 429 {
         return None;
      }
      let sentence = std::str::from_utf8(&response.body)
         .ok()
         .filter(|_| (200..300).contains(&response.status))
         .and_then(Value::parse)
         .and_then(|json| json.get("sentences")?.items().into_iter().next());
      // A line that needs no romanization is answered without one.
      answered |= sentence.is_some();
      let answer = sentence
         .and_then(|sentence| sentence.get(if romanize { "src_translit" } else { "trans" }))
         .and_then(|text| text.text());
      known.insert(text, answer);
   }
   if !answered {
      return None;
   }
   Some(
      lines
         .iter()
         .map(|line| {
            let text = line.text.as_deref().map(|text| {
               known
                  .get(text)
                  .cloned()
                  .flatten()
                  .unwrap_or_else(|| text.to_owned())
            });
            Line {
               time: line.time,
               text,
            }
         })
         .collect(),
   )
}
