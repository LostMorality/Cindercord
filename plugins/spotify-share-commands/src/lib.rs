//! Port of Vencord's SpotifyShareCommands by katlyn.
//! https://github.com/Vendicated/Vencord/tree/main/src/plugins/spotifyShareCommands

mod player;

use std::cell::RefCell;

use exports::sunbird::plugin::gateway_send_handler::Verdict;
use sunbird::plugin::{
   commands::{
      Argument,
      Command,
      Outcome,
      Parameter,
      ParameterKind,
      Value as CommandValue,
      declare,
   },
   gateway_send::{
      SendHook,
      intercept,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   messages::{
      LocalMessage,
      show_local,
   },
   types::Place,
};
use sunbird_sdk::SendOp;

const FRAMES: u32 = 0;
const MESSAGE: &str = "message";
/// How many answers stay in the chat before the oldest goes.
const MAX_SAID: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Share {
   Track,
   Album,
   Artist,
}

impl Share {
   const ALL: [Self; 3] = [Self::Track, Self::Album, Self::Artist];

   const fn name(self) -> &'static str {
      match self {
         Self::Track => "track",
         Self::Album => "album",
         Self::Artist => "artist",
      }
   }
}

/// The song Spotify plays. A local file has no ids.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Track {
   id:     Option<String>,
   album:  Option<String>,
   artist: Option<String>,
}

impl Track {
   fn id_of(&self, share: Share) -> Option<&str> {
      self.id.as_deref()?;
      match share {
         Share::Track => self.id.as_deref(),
         Share::Album => self.album.as_deref(),
         Share::Artist => self.artist.as_deref(),
      }
   }
}

thread_local! {
   static COMMANDS: RefCell<Vec<Command>> = const { RefCell::new(Vec::new()) };
   static HOOK: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   /// The song Discord last sent as the account's status, for when Spotify
   /// can't be asked.
   static PLAYING: RefCell<Option<Track>> = const { RefCell::new(None) };
   static SAID: RefCell<Vec<LocalMessage>> = const { RefCell::new(Vec::new()) };
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

/// Whether Discord made `activity` from the linked Spotify account.
fn from_spotify(activity: &Value) -> bool {
   let party = activity.get("party").and_then(|party| text(&party, "id"));
   [text(activity, "id"), party]
      .iter()
      .flatten()
      .any(|id| id.starts_with("spotify:"))
}

fn track(activity: &Value) -> Track {
   let metadata = activity.get("metadata");
   Track {
      id:     text(activity, "sync_id"),
      album:  metadata.as_ref().and_then(|data| text(data, "album_id")),
      artist: metadata
         .as_ref()
         .and_then(|data| data.get("artist_ids"))
         .and_then(|ids| ids.items().first().and_then(Value::text))
         .filter(|id| !id.is_empty()),
   }
}

/// Answers in the chat as Discord's bot, for the user alone.
fn say(place: Place, answer: &str) -> Outcome {
   let Some(note) = show_local(place, answer, "Clyde") else {
      return Outcome::Reply(answer.to_owned());
   };
   SAID.with_borrow_mut(|said| {
      if said.len() == MAX_SAID {
         said.remove(0);
      }
      said.push(note);
   });
   Outcome::None
}

struct SpotifyShareCommands;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_read, gateway_send, http, messages],
   description: "Share your current Spotify track, album or artist via slash command (/track, /album, /artist)",
   version: "1.0.0",
   author: "katlyn",
   min_sunbird: "2026.12.24.1700",
   tags: Share,
)]
impl Plugin for SpotifyShareCommands {
   async fn init() -> Result<(), String> {
      let hook = intercept(FRAMES, SendOp::PresenceUpdate.op())
         .map_err(|err| format!("can't see what Spotify plays: {err:?}"))?;
      HOOK.set(Some(hook));
      for share in Share::ALL {
         let name = share.name();
         let command = declare(
            share.into(),
            name,
            &format!("Share your current Spotify {name} in chat"),
            None,
            &[Parameter {
               name:        MESSAGE.to_owned(),
               description: "Your message".to_owned(),
               kind:        ParameterKind::Text,
               required:    false,
            }],
         );
         match command {
            Ok(command) => COMMANDS.with_borrow_mut(|commands| commands.push(command)),
            Err(err) => write(Level::Warn, &format!("no /{name}: {err:?}")),
         }
      }
      Ok(())
   }

   fn gateway_send(_tag: Share, _op: u32, data: String) -> Verdict {
      if let Some(activities) = Value::parse(&data).and_then(|frame| frame.get("activities")) {
         PLAYING.set(
            activities
               .items()
               .iter()
               .find(|one| from_spotify(one))
               .map(track),
         );
      }
      Verdict::Keep
   }

   async fn command_with(share: Share, arguments: Vec<Argument>, place: Place) -> Outcome {
      let playing = match player::track().await {
         Ok(playing) => playing,
         Err(err) => {
            write(Level::Warn, &format!("can't ask Spotify what plays: {err}"));
            PLAYING.with_borrow(Clone::clone)
         },
      };
      let link = playing
         .ok_or("You're not listening to any music.")
         .and_then(|track| {
            let id = track
               .id_of(share)
               .ok_or("Failed to find the track on spotify.")?;
            Ok(format!("https://open.spotify.com/{}/{id}", share.name()))
         });
      let link = match link {
         Ok(link) => link,
         Err(answer) => return say(place, answer),
      };
      let message = arguments.into_iter().find_map(|argument| {
         match argument.value {
            CommandValue::Text(text) if argument.name == MESSAGE && !text.is_empty() => Some(text),
            _ => None,
         }
      });
      Outcome::Send(match message {
         Some(message) => format!("{message} {link}"),
         None => link,
      })
   }
}
