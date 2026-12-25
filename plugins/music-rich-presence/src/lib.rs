//! Vencord's MusicRichPresence: shows the song a scrobbler says is playing as
//! an activity.
//!
//! The activity rides on the presence updates (op 3) the client sends, which
//! `gateway_send` rewrites, and `publish_presence` has the client send one when
//! the song changes.

mod html;
mod lastfm;
mod listenbrainz;
mod page;
mod web;

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::gateway_send_handler::Verdict;
use sunbird::plugin::{
   discord::get as discord_get,
   discord_write::{
      Write,
      WriteMethod,
      command,
      send,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   gateway_send::{
      SendHook,
      intercept,
   },
   host::{
      defer,
      now,
      sleep,
   },
   http::open_url,
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      Value as Setting,
      get,
   },
};
use sunbird_sdk::Event;

const APP_ID: &str = "1108588077900898414";
const LASTFM_PLACEHOLDER_IMAGE_HASH: &str = "2a96cbd8b46e442fc41c2b86b821562f";
const CREATE_KEY_URL: &str = "https://www.last.fm/api/account/create";
/// The details of the status `publish_presence` sets for a moment to have the
/// presence sent again, which nobody is to see.
const REFRESH: &str = "presence-refresh";
const SESSIONS_REPLACE: &str = "SESSIONS_REPLACE";
const INTERVAL_MS: u64 = 16_000;
const MAX_ASSETS: usize = 100;

const PRESENCE_OP: u32 = 3;
const PLAYING: u64 = 0;
const LISTENING: u64 = 2;
const CUSTOM_STATUS: u64 = 4;

const TAG_FRAME: u32 = 0;
const TAG_SESSIONS: u32 = 1;
const TAG_LOOP: u32 = 2;

/// The song that is playing. An empty `album` is none.
struct Track {
   name:       String,
   album:      String,
   artist:     String,
   url:        Option<String>,
   artist_url: Option<String>,
   album_url:  Option<String>,
   image:      Option<String>,
   service:    Option<String>,
}

#[derive(Default)]
struct State {
   hooks:   Option<(SendHook, Vec<Subscription>)>,
   /// The activity to show, as JSON.
   wanted:  Option<String>,
   /// The activity the last presence update carried.
   sent:    Option<String>,
   /// How many presence updates went out.
   frames:  u64,
   /// `wanted` and `frames` when the client was last asked to send its presence.
   asked:   Option<(Option<String>, u64)>,
   /// The types of the account's other activities, on this device and on all.
   here:    Vec<u64>,
   devices: Vec<u64>,
   /// Discord's asset for each image already looked up.
   assets:  Vec<(String, String)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static INVALID_SHOWN: Cell<bool> = const { Cell::new(false) };
   static WARNED: Cell<bool> = const { Cell::new(false) };
}

fn setting(key: &str) -> String {
   match get(key) {
      Setting::Text(text) => text,
      _ => String::new(),
   }
}

fn on(key: &str) -> bool {
   matches!(get(key), Setting::Switch(true))
}

fn backend() -> String {
   let backend = setting("scrobblerBackend");
   if backend.is_empty() { "lastfm".to_owned() } else { backend }
}

/// Whether a self-hosted instance is picked without both of its addresses.
fn lacks_instance() -> bool {
   backend() == "listenbrainz-compatible"
      && (setting("instanceAPIBaseUrl").is_empty() || setting("instanceBaseURL").is_empty())
}

/// What decides which fields the page has.
fn page_state() -> (String, bool) {
   (backend(), lacks_instance())
}

fn show_page() {
   // Settings read as empty until the page has their fields, so drawing it can
   // change what belongs on it.
   for _ in 0..3 {
      let drawn = page_state();
      page::show();
      let now = page_state();
      if now == drawn {
         break;
      }
   }
   INVALID_SHOWN.set(lacks_instance());
}

fn text_at(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text()
}

fn other_kinds(activities: &[Value]) -> impl Iterator<Item = u64> {
   activities
      .iter()
      .filter(|activity| {
         text_at(activity, "application_id").as_deref() != Some(APP_ID)
            && text_at(activity, "details").as_deref() != Some(REFRESH)
      })
      .map(|activity| {
         activity
            .get("type")
            .and_then(|kind| kind.unsigned())
            .unwrap_or(PLAYING)
      })
}

/// Whether another activity of the account keeps the song off.
fn hidden() -> bool {
   let (any, music) = (on("hideWithActivity"), on("hideWithSpotify"));
   STATE.with_borrow(|state| {
      state
         .here
         .iter()
         .chain(&state.devices)
         .any(|&kind| (any && kind != CUSTOM_STATUS) || (music && kind == LISTENING))
   })
}

async fn asset(key: &str) -> Option<String> {
   let known = |key: &str| {
      STATE.with_borrow(|state| {
         state
            .assets
            .iter()
            .find(|(known, _)| known == key)
            .map(|(_, id)| id.clone())
      })
   };
   if let Some(id) = known(key) {
      return Some(id);
   }
   let found = if key.starts_with("https://") || key.starts_with("http://") {
      let response = send(Write {
         method: WriteMethod::Post,
         path:   format!("/applications/{APP_ID}/external-assets"),
         body:   Some(format!("{{\"urls\":[{}]}}", key.to_json())),
      })
      .await
      .ok()
      .filter(|response| response.status == 200)?;
      let path = Value::parse(&response.body)?
         .items()
         .into_iter()
         .next()
         .and_then(|asset| text_at(&asset, "external_asset_path"))?;
      vec![(key.to_owned(), format!("mp:{path}"))]
   } else {
      let response = discord_get(format!("/oauth2/applications/{APP_ID}/assets"))
         .await
         .ok()
         .filter(|response| response.status == 200)?;
      Value::parse(&response.body)?
         .items()
         .into_iter()
         .filter_map(|asset| Some((text_at(&asset, "name")?, text_at(&asset, "id")?)))
         .collect()
   };
   STATE.with_borrow_mut(|state| {
      if state.assets.len() + found.len() > MAX_ASSETS {
         state.assets.clear();
      }
      state.assets.extend(found);
   });
   known(key)
}

fn large_image(track: &Track) -> Option<String> {
   if on("showAlbumCover")
      && let Some(image) = &track.image
      && !image.is_empty()
      && !image.contains(LASTFM_PLACEHOLDER_IMAGE_HASH)
   {
      return Some(image.clone());
   }
   (setting("missingArt") == "placeholder").then(|| "placeholder".to_owned())
}

fn status_name(track: &Track) -> String {
   let custom = || {
      setting("statusName")
         .replace("{artist}", &track.artist)
         .replace("{album}", &track.album)
         .replace("{title}", &track.name)
   };
   match setting("nameFormat").as_str() {
      "artist-first" => format!("{} - {}", track.artist, track.name),
      "song-first" => format!("{} - {}", track.name, track.artist),
      "artist" => track.artist.clone(),
      "song" => track.name.clone(),
      "album" if !track.album.is_empty() => track.album.clone(),
      "service-name" => track.service.clone().unwrap_or_else(custom),
      _ => custom(),
   }
}

/// Collects the fields of a JSON object.
#[derive(Default)]
struct Object(Vec<String>);

impl Object {
   fn text(&mut self, key: &str, value: Option<&str>) {
      if let Some(value) = value {
         self.raw(key, &value.to_json());
      }
   }

   fn raw(&mut self, key: &str, json: &str) {
      self.0.push(format!("\"{key}\":{json}"));
   }

   fn done(self) -> String {
      format!("{{{}}}", self.0.join(","))
   }
}

async fn activity(username: &str) -> Result<Option<String>, String> {
   if hidden() {
      return Ok(None);
   }
   let lastfm = backend() == "lastfm";
   let playing = if lastfm {
      lastfm::now_playing(username).await?
   } else {
      listenbrainz::now_playing(username).await
   };
   let Some(track) = playing else {
      return Ok(None);
   };
   let (id, name, profile) = if lastfm {
      ("lastfm", "Last.FM", lastfm::profile(username))
   } else {
      ("listenbrainz", "ListenBrainz", listenbrainz::profile(username))
   };
   let links = on("clickableLinks");
   let album = (!track.album.is_empty()).then_some(track.album.as_str());

   let mut assets = Object::default();
   if let Some(large) = large_image(&track) {
      assets.text("large_image", asset(&large).await.as_deref());
      assets.text("large_text", album);
      if on("showLogo") {
         assets.text("small_image", asset(&format!("{id}-small")).await.as_deref());
         assets.text("small_text", Some(id));
      }
   } else {
      assets.text("large_image", asset(&format!("{id}-large")).await.as_deref());
      assets.text("large_text", album);
   }
   if links && album.is_some() {
      assets.text("large_url", track.album_url.as_deref());
   }

   let mut activity = Object::default();
   activity.text("application_id", Some(APP_ID));
   activity.text("name", Some(&status_name(&track)));
   activity.text("details", Some(&track.name));
   activity.text("state", (!track.artist.is_empty()).then_some(&track.artist));
   activity.raw("status_display_type", match setting("statusDisplayType").as_str() {
      "off" => "0",
      "track" => "2",
      _ => "1",
   });
   activity.raw("assets", &assets.done());
   if on("shareUsername") {
      let label = format!("{name} Profile");
      activity.raw("buttons", &format!("[{}]", label.to_json()));
      activity.raw("metadata", &format!("{{\"button_urls\":[{}]}}", profile.to_json()));
   } else {
      activity.raw("metadata", "{\"button_urls\":[]}");
   }
   let kind = if on("useListeningStatus") { LISTENING } else { PLAYING };
   activity.raw("type", &kind.to_string());
   activity.raw("flags", "1");
   if links {
      activity.text("details_url", track.url.as_deref());
      activity.text("state_url", track.artist_url.as_deref());
   }
   Ok(Some(activity.done()))
}

async fn update() {
   let username = setting("username");
   // Without these there is nobody to ask about, which ends the song shown.
   let wanted = if username.is_empty() || lacks_instance() {
      None
   } else {
      match activity(&username).await {
         Ok(wanted) => wanted,
         Err(err) => {
            write(Level::Error, &format!("the song stays as it was: {err}"));
            return;
         },
      }
   };
   let ask = STATE.with_borrow_mut(|state| {
      state.wanted = wanted;
      let now = (state.wanted.clone(), state.frames);
      let ask = state.wanted != state.sent && state.asked.as_ref() != Some(&now);
      ask.then(|| {
         state.asked = Some(now.clone());
         now
      })
   });
   let Some(ask) = ask else {
      return;
   };
   let args = format!("{{\"application_id\":\"{APP_ID}\"}}");
   if let Err(err) = command("publish_presence".to_owned(), args).await {
      // The next round asks again, unless something newer was asked meanwhile.
      STATE.with_borrow_mut(|state| {
         if state.asked.as_ref() == Some(&ask) {
            state.asked = None;
         }
      });
      if !WARNED.replace(true) {
         write(
            Level::Info,
            &format!("shows with the next presence update: {err}"),
         );
      }
   }
}

/// Presence update `data` with the song's activity added.
fn with_activity(data: &str) -> Option<String> {
   let value = Value::parse(data)?;
   let mut items = value
      .get("activities")
      .map(|list| list.items())
      .unwrap_or_default();
   let all = items.len();
   items.retain(|item| text_at(item, "details").as_deref() != Some(REFRESH));
   let refresh = items.len() != all;
   STATE.with_borrow_mut(|state| state.here = other_kinds(&items).collect());
   let hide = hidden();
   let ours = STATE.with_borrow_mut(|state| {
      state.frames += 1;
      state.sent = state.wanted.clone().filter(|_| !hide);
      state.sent.clone()
   });
   if ours.is_none() && !refresh {
      return None;
   }
   let list = items
      .iter()
      .map(Value::to_text)
      .chain(ours)
      .collect::<Vec<_>>()
      .join(",");
   value
      .set("activities", &format!("[{list}]"))
      .then(|| value.to_text())
}

struct MusicRichPresence;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, gateway_send, discord_write, http],
   description: "Rich Presence for Last.FM/Listenbrainz",
   version: "1.0.1",
   author: "rini, V, angelcube, RuiNtD, blahaj.zip, archer_uwu",
   min_sunbird: "2026.12.19.2012",
)]
impl Plugin for MusicRichPresence {
   async fn init() -> Result<(), String> {
      show_page();
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't add to presence updates: {err:?}"))?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let events = [Event::Ready.name(), SESSIONS_REPLACE]
         .into_iter()
         .filter_map(|event| {
            subscribe(TAG_SESSIONS, event, all)
               .map_err(|err| write(Level::Info, &format!("no {event}: {}", err.name())))
               .ok()
         })
         .collect();
      STATE.with_borrow_mut(|state| state.hooks = Some((frames, events)));
      defer(TAG_LOOP, 0);
      Ok(())
   }

   async fn setting_changed(key: String, _value: Setting) {
      match key.as_str() {
         "scrobblerBackend" => {
            // What was found links to the site of the one before.
            listenbrainz::forget();
            show_page();
         },
         "instanceBaseURL" | "instanceAPIBaseUrl" => {
            listenbrainz::forget();
            if INVALID_SHOWN.get() != lacks_instance() {
               show_page();
            }
         },
         _ => {},
      }
   }

   async fn setting_pressed(key: String) {
      if key == page::CREATE_KEY
         && let Err(err) = open_url(CREATE_KEY_URL)
      {
         write(Level::Warn, &format!("{CREATE_KEY_URL}: {}", err.name()));
      }
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let json = payload.json();
      let replaced = payload.event() == SESSIONS_REPLACE;
      let sessions = if replaced {
         json.items()
      } else {
         json
            .get("sessions")
            .map(|sessions| sessions.items())
            .unwrap_or_default()
      };
      let kinds = sessions
         .iter()
         .filter_map(|session| session.get("activities"))
         .flat_map(|activities| other_kinds(&activities.items()).collect::<Vec<_>>())
         .collect();
      STATE.with_borrow_mut(|state| {
         state.devices = kinds;
         // READY starts a new session, which has the presence identify carried,
         // without the song.
         if !replaced {
            state.sent = None;
            state.asked = None;
         }
      });
   }

   fn gateway_send(tag: u32, op: u32, data: String) -> Verdict {
      if tag != TAG_FRAME || op != PRESENCE_OP {
         return Verdict::Keep;
      }
      with_activity(&data).map_or(Verdict::Keep, Verdict::Replace)
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag != TAG_LOOP {
         return;
      }
      loop {
         let started = now();
         update().await;
         let left = INTERVAL_MS.saturating_sub(now().saturating_sub(started));
         sleep(u32::try_from(left).unwrap_or(1000).max(1000)).await;
      }
   }
}
