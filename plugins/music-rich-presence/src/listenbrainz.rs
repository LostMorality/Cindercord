//! The song ListenBrainz, or an instance compatible with it, says is playing,
//! with links and covers from MusicBrainz and the Cover Art Archive.

use std::cell::RefCell;

use crate::{
   Track,
   backend,
   setting,
   sunbird::plugin::{
      host::{
         now,
         sunbird_version,
      },
      json::Value,
      log::{
         Level,
         write,
      },
      regex::{
         Pattern,
         PatternFlags,
      },
   },
   web::{
      encode,
      get,
      tidy,
   },
};

const CACHE_MS: u64 = 15 * 60 * 1000;
const YOUTUBE: &str = r"^((?:https?:)?\/\/)?((?:www|m)\.)?((?:youtube(?:-nocookie)?\.com|youtu.be))(\/(?:[\w-]+\?v=|embed\/|live\/|v\/)?)([\w-]+)(\S+)?$";

type Cache<T> = Vec<(String, u64, T)>;

#[derive(Clone, Default)]
struct Found {
   image:      Option<String>,
   url:        Option<String>,
   album_url:  Option<String>,
   artist_url: Option<String>,
   album:      Option<String>,
}

thread_local! {
   static COVERS: RefCell<Cache<Option<String>>> = const { RefCell::new(Vec::new()) };
   static FOUND: RefCell<Cache<Found>> = const { RefCell::new(Vec::new()) };
}

fn cached<T: Clone>(cache: &mut Cache<T>, key: &str) -> Option<T> {
   let at = now();
   cache.retain(|(_, until, _)| *until > at);
   cache
      .iter()
      .find(|(known, ..)| known == key)
      .map(|(_, _, value)| value.clone())
}

fn keep<T>(cache: &mut Cache<T>, key: &str, value: T) {
   cache.retain(|(known, ..)| known != key);
   cache.push((key.to_owned(), now() + CACHE_MS, value));
}

pub fn forget() {
   COVERS.with_borrow_mut(Vec::clear);
   FOUND.with_borrow_mut(Vec::clear);
}

fn site(path: &str) -> String {
   if backend() == "listenbrainz-compatible" {
      format!("{}{path}", setting("instanceBaseURL"))
   } else {
      format!("https://listenbrainz.org{path}")
   }
}

fn api(path: &str) -> String {
   if backend() == "listenbrainz-compatible" {
      format!("{}{path}", setting("instanceAPIBaseUrl"))
   } else {
      format!("https://api.listenbrainz.org{path}")
   }
}

pub fn profile(username: &str) -> String {
   site(&format!("/user/{username}"))
}

pub async fn now_playing(username: &str) -> Option<Track> {
   playing(username).await.unwrap_or_else(|err| {
      write(
         Level::Error,
         &format!("Failed to query ListenBrainz API: {err}"),
      );
      None
   })
}

/// The text at `key`, unless it is empty.
fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

async fn playing(username: &str) -> Result<Option<Track>, String> {
   let answer = get(
      tidy(&api(&format!("/1/user/{username}/playing-now"))),
      &[],
   )
   .await?;
   if !answer.ok() {
      return Err(answer.status.to_string());
   }
   let Some(listen) = answer
      .json()?
      .get("payload")
      .and_then(|payload| payload.get("listens"))
      .and_then(|listens| listens.items().into_iter().next())
   else {
      return Ok(None);
   };
   let playing = listen
      .get("playing_now")
      .and_then(|playing| playing.boolean())
      .unwrap_or(false);
   let Some(meta) = listen.get("track_metadata").filter(|_| playing) else {
      return Ok(None);
   };
   let info = meta.get("additional_info");
   let name = text(&meta, "track_name").unwrap_or_default();
   let artist = text(&meta, "artist_name").unwrap_or_default();
   let album = text(&meta, "release_name").unwrap_or_default();
   let found = links(info.as_ref(), &name, &artist, &album).await?;
   let or_unknown = |text: String| if text.is_empty() { "Unknown".to_owned() } else { text };
   Ok(Some(Track {
      name: or_unknown(name),
      artist,
      album: found.album.unwrap_or_else(|| or_unknown(album)),
      url: found.url,
      artist_url: found.artist_url,
      album_url: found.album_url,
      image: found.image,
      service: info.as_ref().and_then(|info| {
         text(info, "music_service_name").or_else(|| text(info, "submission_client"))
      }),
   }))
}

async fn links(
   info: Option<&Value>,
   name: &str,
   artist: &str,
   album: &str,
) -> Result<Found, String> {
   let said = |key| info.and_then(|info| text(info, key));
   let origin = said("origin_url");

   // Well tagged music carries its MusicBrainz ids.
   if let Some(recording) = said("recording_mbid") {
      let release = said("release_mbid");
      let group = said("release_group_mbid");
      return Ok(Found {
         image: cover(release.as_deref(), group.as_deref(), origin.as_deref()).await,
         url: Some(site(&format!("/track/{recording}"))),
         album_url: release
            .map(|id| site(&format!("/release/{id}")))
            .or_else(|| group.map(|id| site(&format!("/release-group/{id}")))),
         artist_url: info
            .and_then(|info| info.get("artist_mbids"))
            .and_then(|ids| ids.items().into_iter().next())
            .and_then(|id| id.text())
            .map(|id| site(&format!("/artist/{id}"))),
         album: None,
      });
   }

   let mut query = format!("artist:\"{artist}\" AND recording:\"{name}\"");
   if !album.is_empty() {
      query.push_str(&format!(" AND release:\"{album}\""));
   }
   let by_name = lucene(&query);
   let queries = said("isrc")
      .map(|isrc| encode(&format!("isrc:{isrc}")))
      .into_iter()
      .chain([by_name.clone()]);
   for query in queries {
      if let Some(found) = FOUND.with_borrow_mut(|cache| cached(cache, &query)) {
         return Ok(found);
      }
      let Some(recording) = look_up(&query).await? else {
         continue;
      };
      let id = |value: Option<Value>| value.and_then(|value| text(&value, "id"));
      let mut releases = recording
         .get("releases")
         .map(|releases| releases.items())
         .unwrap_or_default();
      let at = releases
         .iter()
         .position(|release| text(release, "title").as_deref() == Some(album))
         .unwrap_or(0);
      let release = (at < releases.len()).then(|| releases.swap_remove(at));
      let title = release.as_ref().and_then(|release| text(release, "title"));
      let group = id(release.as_ref().and_then(|release| release.get("release-group")));
      let release = id(release);
      let artist = recording
         .get("artist-credit")
         .and_then(|credit| credit.items().into_iter().next())
         .and_then(|credit| credit.get("artist"));
      let found = Found {
         image:      cover(release.as_deref(), group.as_deref(), origin.as_deref()).await,
         url:        text(&recording, "id").map(|id| site(&format!("/track/{id}/"))),
         album_url:  release
            .map(|id| site(&format!("/release/{id}/")))
            .or_else(|| group.map(|id| site(&format!("/release-group/{id}/")))),
         artist_url: id(artist).map(|id| site(&format!("/artist/{id}/"))),
         album:      Some(
            info
               .and_then(|info| info.get("release_name"))
               .and_then(|name| name.text())
               .or(title)
               .unwrap_or_else(|| "Unknown".to_owned()),
         ),
      };
      FOUND.with_borrow_mut(|cache| keep(cache, &query, found.clone()));
      return Ok(found);
   }

   let found = Found {
      image: origin.as_deref().and_then(thumbnail),
      ..Found::default()
   };
   FOUND.with_borrow_mut(|cache| keep(cache, &by_name, found.clone()));
   Ok(found)
}

/// `query` percent-encoded, with a backslash before the characters MusicBrainz
/// searches read as operators.
fn lucene(query: &str) -> String {
   let mut out = String::new();
   for ch in encode(query).chars() {
      if "!()*-~".contains(ch) {
         out.push_str("%5C");
      }
      out.push(ch);
   }
   out
}

async fn look_up(query: &str) -> Result<Option<Value>, String> {
   let answer = get(
      format!("https://musicbrainz.org/ws/2/recording/?fmt=json&limit=1&query={query}"),
      &[("User-Agent", &format!("Cindercord/{}", sunbird_version()))],
   )
   .await?;
   if !answer.ok() {
      return Err(answer.status.to_string());
   }
   Ok(answer
      .json()?
      .get("recordings")
      .and_then(|recordings| recordings.items().into_iter().next()))
}

async fn cover(release: Option<&str>, group: Option<&str>, origin: Option<&str>) -> Option<String> {
   for (kind, id) in [("release", release), ("release-group", group)] {
      let Some(id) = id else { continue };
      let known = COVERS.with_borrow_mut(|cache| cached(cache, id));
      let image = match known {
         Some(image) => image,
         None => {
            match archived(kind, id).await {
               Ok(image) => {
                  COVERS.with_borrow_mut(|cache| keep(cache, id, image.clone()));
                  image
               },
               Err(_) => None,
            }
         },
      };
      if image.is_some() {
         return image;
      }
   }
   origin.and_then(thumbnail)
}

async fn archived(kind: &str, id: &str) -> Result<Option<String>, String> {
   let answer = get(tidy(&format!("https://coverartarchive.org/{kind}/{id}")), &[]).await?;
   if !answer.ok() {
      return Err(answer.status.to_string());
   }
   answer
      .json()?
      .get("images")
      .and_then(|images| images.items().into_iter().next())
      .and_then(|image| image.get("thumbnails"))
      .map(|thumbnails| text(&thumbnails, "large"))
      .ok_or_else(|| "no images".to_owned())
}

fn thumbnail(origin: &str) -> Option<String> {
   let id = Pattern::parse(YOUTUBE, PatternFlags::empty())
      .ok()?
      .find(origin)
      .into_iter()
      .next()?
      .groups
      .into_iter()
      .nth(4)??;
   let id = origin.get(usize::try_from(id.start).ok()?..usize::try_from(id.end).ok()?)?;
   Some(format!("https://i.ytimg.com/vi/{id}/maxresdefault.jpg"))
}
