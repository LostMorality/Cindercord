//! The song Last.fm says is playing, from its API with the user's key, else
//! from the profile page.

use std::cell::RefCell;

use crate::{
   Track,
   html::find,
   setting,
   sunbird::plugin::{
      json::Value,
      log::{
         Level,
         write,
      },
   },
   web::{
      Answer,
      encode,
      get,
      tidy,
   },
};

const SITE: &str = "https://www.last.fm";
/// The user has their activity set to private.
const LOGIN_REQUIRED: i64 = 17;

// Last.fm serves about half the requests without these an error page.
const BROWSER_HEADERS: [(&str, &str); 14] = [
   (
      "accept",
      "text/html,application/xhtml+xml,application/xml;q=0.9,image/jxl,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7",
   ),
   ("accept-language", "en-US,en;q=0.9"),
   ("cache-control", "no-cache"),
   ("pragma", "no-cache"),
   ("priority", "u=0, i"),
   ("upgrade-insecure-requests", "1"),
   (
      "user-agent",
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36",
   ),
   (
      "sec-ch-ua",
      r#""Chromium";v="158", "Not.A/Brand";v="24", "Google Chrome";v="158""#,
   ),
   ("sec-ch-ua-mobile", "?0"),
   ("sec-ch-ua-platform", r#""Windows""#),
   ("sec-fetch-dest", "document"),
   ("sec-fetch-mode", "navigate"),
   ("sec-fetch-site", "none"),
   (
      "cookie",
      "lfmjs=1; X-UA-Device-Type=desktop; X-UA-Country-Code=US; lpfrmo=0; lfmanon=0; not_first_visit=1",
   ),
];

thread_local! {
   static UNUSABLE_KEY: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn profile(username: &str) -> String {
   format!("{SITE}/user/{username}")
}

/// An error is an answer that makes no sense, which leaves the song shown as it
/// is. Failing to get one takes it down.
pub async fn now_playing(username: &str) -> Result<Option<Track>, String> {
   let key = setting("apiKey");
   if !key.is_empty() && UNUSABLE_KEY.with_borrow(|unusable| *unusable != key) {
      match recent_tracks(username, &key).await {
         Ok(answer) if refuses_key(&answer) => {
            UNUSABLE_KEY.set(key);
            write(Level::Debug, "User API key is unusable");
         },
         Ok(answer) => return from_api(&answer),
         Err(err) => {
            write(Level::Error, &format!("Failed to query Last.FM API: {err}"));
            return Ok(None);
         },
      }
   }
   Ok(scrape(username).await.unwrap_or_else(|err| {
      write(Level::Debug, &format!("Failed to scrape Last.FM: {err}"));
      None
   }))
}

async fn recent_tracks(username: &str, key: &str) -> Result<Answer, String> {
   get(
      format!(
         "https://ws.audioscrobbler.com/2.0/?method=user.getrecenttracks&api_key={}&user={}&limit=1&format=json",
         encode(key),
         encode(username)
      ),
      &[],
   )
   .await
}

fn refuses_key(answer: &Answer) -> bool {
   match answer.status {
      429 => true,
      403 => {
         Value::parse(&answer.body)
            .and_then(|json| json.get("error"))
            .and_then(|error| error.integer())
            != Some(LOGIN_REQUIRED)
      },
      _ => false,
   }
}

fn from_api(answer: &Answer) -> Result<Option<Track>, String> {
   let json = answer.json()?;
   if let Some(error) = json.get("error").and_then(|error| error.integer())
      && error != 0
   {
      let message = text(&json, "message").unwrap_or_default();
      write(Level::Error, &format!("Error from Last.fm API: {error}: {message}"));
      return Ok(None);
   }
   let Some(recent) = json.get("recenttracks") else {
      return Ok(None);
   };
   let tracks = recent.get("track").ok_or("no tracks in the answer")?;
   let Some(track) = tracks.items().into_iter().next() else {
      return Ok(None);
   };
   let playing = track
      .get("@attr")
      .and_then(|attr| attr.get("nowplaying"))
      .is_some_and(|playing| {
         playing.boolean().unwrap_or_else(|| playing.text().is_some_and(|text| !text.is_empty()))
      });
   if !playing {
      return Ok(None);
   }
   let named = |key| {
      track
         .get(key)
         .map(|value| text(&value, "#text").unwrap_or_default())
         .ok_or_else(|| format!("the track has no {key}"))
   };
   let artist = named("artist")?;
   let album = named("album")?;
   let artist_url = format!("{SITE}/music/{}", encode(&artist));
   let image = track.get("image").and_then(|images| {
      images
         .items()
         .into_iter()
         .find(|image| text(image, "size").as_deref() == Some("large"))
         .and_then(|image| text(&image, "#text"))
   });
   Ok(Some(Track {
      name: text(&track, "name").unwrap_or_else(|| "Unknown".to_owned()),
      url: text(&track, "url"),
      album_url: Some(format!("{artist_url}/{}", encode(&album))),
      artist_url: (!artist.is_empty()).then_some(artist_url),
      artist: if artist.is_empty() { "Unknown".to_owned() } else { artist },
      album,
      image,
      service: None,
   }))
}

/// The text at `key`, unless it is empty.
fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

async fn scrape(username: &str) -> Result<Option<Track>, String> {
   let valid = (2..=15).contains(&username.len())
      && username
         .bytes()
         .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
   if !valid {
      return Err("Invalid Last.FM username".to_owned());
   }
   let mut headers = BROWSER_HEADERS.to_vec();
   headers.push(("sec-fetch-user", "?1"));
   let answer = get(
      format!("{SITE}/user/{username}/partial/recenttracks"),
      &headers,
   )
   .await?;
   if !answer.ok() {
      return Err(format!(
         "Failed to fetch Last.FM recent tracks: {}",
         answer.status
      ));
   }
   let (_, list) = find(&answer.body, |tag| tag.has_class("chartlist"))
      .ok_or("Didn't find chartlist element")?;
   let Some((_, row)) = find(list, |tag| tag.has_class("chartlist-row--now-scrobbling")) else {
      return Ok(None);
   };
   from_row(row)
      .map(Some)
      .ok_or_else(|| "The playing track has parts missing".to_owned())
}

fn from_row(row: &str) -> Option<Track> {
   let link = |class: &str| {
      let (_, inner) = find(row, |tag| tag.has_class(class))?;
      let (link, _) = find(inner, |tag| tag.name.eq_ignore_ascii_case("a"))?;
      Some((
         link.attr("title").unwrap_or_default().to_owned(),
         absolute(link.attr("href").unwrap_or_default()),
      ))
   };
   let (cover, inner) = find(row, |tag| tag.has_class("cover-art"))?;
   let (image, _) = find(inner, |tag| tag.name.eq_ignore_ascii_case("img"))?;
   let (artist, artist_url) = link("chartlist-artist")?;
   let (name, url) = link("chartlist-name")?;
   Some(Track {
      name,
      artist,
      album: image.attr("alt").unwrap_or_default().to_owned(),
      url: Some(url),
      artist_url: Some(artist_url),
      album_url: Some(absolute(cover.attr("href").unwrap_or_default())),
      image: image.attr("src").map(medium_cover),
      service: None,
   })
}

fn absolute(href: &str) -> String {
   if href.starts_with("https://") || href.starts_with("http://") {
      tidy(href)
   } else if href.starts_with("//") {
      tidy(&format!("https:{href}"))
   } else {
      tidy(&format!("{SITE}/{}", href.trim_start_matches('/')))
   }
}

/// The 174 px copy of a cover. The full size can take Discord too long to
/// load.
fn medium_cover(src: &str) -> String {
   let resized = || {
      let (scheme, rest) = src.split_once("://")?;
      let (host, path) = rest.split_once('/')?;
      let end = path.find(['?', '#']).unwrap_or(path.len());
      let (path, query) = path.split_at(end);
      let file = path.rsplit('/').next().filter(|file| !file.is_empty())?;
      Some(format!("{scheme}://{host}/i/u/174s/{file}{query}"))
   };
   resized().unwrap_or_else(|| src.to_owned())
}
