//! Port of Equicord's PetPet by V and u32.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/petpet

mod art;
mod upload;

use std::{
   cell::RefCell,
   collections::VecDeque,
};

use art::{
   FRAMES,
   Petting,
   Picture,
   decode,
};
use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   commands::{
      Command,
      CommandOption,
      CommandShape,
      Invocation,
      OptionKind,
      OptionValue,
      Outcome,
      declare_command,
   },
   discord::get,
   files::{
      open,
      stage,
   },
   host::{
      current_user,
      defer,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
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
   stores::{
      Cell,
      sql,
   },
   types::Place,
   ui::toast,
};
use upload::Prompt;

const HAND: &str = "https://raw.githubusercontent.com/VenPlugs/petpet/main/frames/pet";
const CDN: &str = "https://cdn.discordapp.com";
const DEFAULT_DELAY: i64 = 20;
const DEFAULT_RESOLUTION: i64 = 128;
/// The largest the GIF is drawn: a plugin may not draw for much longer.
const LARGEST: u16 = 2048;
/// The largest that is drawn without pauses.
const UNBROKEN: u16 = 256;
/// The hand's own frames are 112 pixels wide.
const HAND_SIZE: usize = 512;
/// How many answers stay in the chat.
const MAX_SAID: usize = 16;
const NO_IMAGE: &str = "No Image specified!";
const NO_USER: &str = "Failed to fetch user. Check the console for more info.";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Command,
   Make,
   Dialog,
   Cancel,
   Send,
}

/// What `/petpet` was asked for.
struct Asked {
   /// The account that asked, the only one the gif is sent as.
   account:    Option<u64>,
   channel:    u64,
   guild:      Option<u64>,
   delay:      u16,
   resolution: u16,
   file:       bool,
   url:        Option<String>,
   user:       Option<u64>,
   own_avatar: bool,
}

/// A picture's bytes and what an error calls it.
struct Source {
   name:  String,
   bytes: Vec<u8>,
}

thread_local! {
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static ASKED: RefCell<VecDeque<Asked>> = const { RefCell::new(VecDeque::new()) };
   static HANDS: RefCell<Vec<Picture>> = const { RefCell::new(Vec::new()) };
   /// The answers in the chat, which go away with their handles.
   static SAID: RefCell<VecDeque<LocalMessage>> = const { RefCell::new(VecDeque::new()) };
   static PROMPT: RefCell<Option<Prompt>> = const { RefCell::new(None) };
}

fn failed(name: &str) -> String {
   format!("An error occurred while loading {name}. Check the console for more info.")
}

/// Says `text` in the chat as Discord's bot, for the user alone. False where
/// there is no chat to say it in.
fn say(place: Place, text: &str) -> bool {
   let Some(note) = show_local(place, text, "Clyde") else {
      return false;
   };
   SAID.with_borrow_mut(|said| {
      said.push_back(note);
      if said.len() > MAX_SAID {
         said.pop_front();
      }
   });
   true
}

async fn load(url: String) -> Result<Source, String> {
   let answer = fetch(Request {
      method:  Method::Get,
      url:     url.clone(),
      headers: Vec::new(),
      body:    None,
   })
   .await;
   let why = match answer {
      Ok(answer) if (200..300).contains(&answer.status) => {
         return Ok(Source {
            name:  url,
            bytes: answer.body,
         });
      },
      Ok(answer) => format!("HTTP {}", answer.status),
      // The error can quote the address, which can name a person.
      Err(_) => "no answer".to_owned(),
   };
   write(Level::Error, &format!("loading an image: {why}"));
   Err(failed(&url))
}

/// The ten frames of the hand, read once.
async fn hands() -> Result<Vec<Picture>, String> {
   let known = HANDS.with_borrow(Vec::clone);
   if !known.is_empty() {
      return Ok(known);
   }
   let mut hands = Vec::with_capacity(FRAMES);
   for at in 0..FRAMES {
      let frame = load(format!("{HAND}{at}.gif")).await?;
      let broken = || failed(&frame.name);
      let image = decode(&frame.bytes).ok_or_else(broken)?;
      let hand = Picture::of(&image, HAND_SIZE, HAND_SIZE).await;
      hands.push(hand.ok_or_else(broken)?);
   }
   HANDS.set(hands.clone());
   Ok(hands)
}

async fn cached(table: &str, key: String) -> Option<Value> {
   let found = sql(
      format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1"),
      vec![key],
   )
   .await
   .ok()?;
   match found.rows.first()?.first()? {
      Cell::Text(text) => Value::parse(text),
      _ => None,
   }
}

/// Which of Discord's own avatars `user` has without one, by the old number
/// after the name where there still is one, like on bots.
fn default_avatar(id: u64, user: &Value) -> u64 {
   user
      .get("discriminator")
      .and_then(|number| number.text()?.parse::<u64>().ok())
      .filter(|&number| number != 0)
      .map_or((id >> 22) % 6, |number| number % 5)
}

fn avatar(holder: &Value) -> Option<String> {
   holder.get("avatar")?.text().filter(|hash| !hash.is_empty())
}

async fn avatar_url(user: u64, guild: Option<u64>) -> Result<String, String> {
   let holder = match cached("users", format!("{user:020}")).await {
      Some(holder) => holder,
      None => {
         let answer = get(format!("/users/{user}"))
            .await
            .map_err(|err| err.name().to_owned())
            .and_then(|answer| {
               if answer.status == 200 {
                  Value::parse(&answer.body).ok_or_else(|| "not JSON".to_owned())
               } else {
                  Err(format!("HTTP {}", answer.status))
               }
            });
         answer.map_err(|why| {
            write(Level::Error, &format!("Failed to fetch user: {why}"));
            NO_USER.to_owned()
         })?
      },
   };
   if let Some(guild) = guild
      && let Some(member) = cached("members", format!("{guild:020}:{user:020}")).await
      && let Some(hash) = avatar(&member)
   {
      return Ok(format!(
         "{CDN}/guilds/{guild}/users/{user}/avatars/{hash}.webp?size=2048"
      ));
   }
   Ok(avatar(&holder).map_or_else(
      || format!("{CDN}/embed/avatars/{}.png", default_avatar(user, &holder)),
      |hash| format!("{CDN}/avatars/{user}/{hash}.webp?size=2048"),
   ))
}

fn is_image(name: &str) -> bool {
   let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
   [
      "png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "avif", "svg", "ico",
   ]
   .iter()
   .any(|image| extension.eq_ignore_ascii_case(image))
}

/// The first of the file, the address and the person that was given.
async fn source(asked: &Asked) -> Result<Source, String> {
   if asked.file {
      let picked = open("Image attachment to use".to_owned(), Vec::new()).await?;
      if let Some(file) = picked {
         if !is_image(&file.name) {
            return Err("Upload is not an image".to_owned());
         }
         return Ok(Source {
            name:  file.name,
            bytes: file.bytes,
         });
      }
   }
   let url = match (&asked.url, asked.user) {
      (Some(url), _) => url.clone(),
      (None, Some(user)) => {
         let guild = asked.guild.filter(|_| !asked.own_avatar);
         avatar_url(user, guild).await?
      },
      (None, None) => return Err(NO_IMAGE.to_owned()),
   };
   load(url).await
}

async fn make(asked: &Asked) -> Result<Vec<u8>, String> {
   let hands = hands().await?;
   let source = source(asked).await?;
   let size = usize::from(asked.resolution);
   let broken = || failed(&source.name);
   let image = decode(&source.bytes).ok_or_else(broken)?;
   let picture = Picture::of(&image, size, size).await.ok_or_else(broken)?;
   drop(image);
   let drawn = || "The gif could not be drawn.".to_owned();
   let mut petting = Petting::new(picture, &hands[0], asked.resolution, asked.delay)
      .await
      .ok_or_else(drawn)?;
   for (at, hand) in hands.iter().enumerate() {
      // The host stops a plugin that draws for seconds without a pause.
      if asked.resolution > UNBROKEN {
         sleep(1).await;
      }
      petting.frame(at, hand).ok_or_else(drawn)?;
   }
   petting.finish().ok_or_else(drawn)
}

fn read(invocation: Invocation, place: Place) -> Result<Asked, String> {
   let (mut delay, mut resolution) = (DEFAULT_DELAY, DEFAULT_RESOLUTION);
   let (mut file, mut url, mut user, mut own_avatar) = (false, None, None, false);
   for argument in invocation.arguments {
      match (argument.name.as_str(), argument.value) {
         ("delay", OptionValue::Integer(value)) => delay = value,
         ("resolution", OptionValue::Integer(value)) => resolution = value,
         ("image", OptionValue::Boolean(value)) => file = value,
         ("url", OptionValue::Text(value)) => {
            url = Some(value.trim().to_owned()).filter(|url| !url.is_empty());
         },
         ("user", OptionValue::User(value)) => user = Some(value),
         ("no-server-pfp", OptionValue::Boolean(value)) => own_avatar = value,
         _ => {},
      }
   }
   if !file && url.is_none() && user.is_none() {
      return Err(NO_IMAGE.to_owned());
   }
   if delay < DEFAULT_DELAY {
      return Err("Delay must be at least 20.".to_owned());
   }
   let resolution = u16::try_from(resolution)
      .ok()
      .filter(|size| (1..=LARGEST).contains(size))
      .ok_or_else(|| format!("Resolution must be between 1 and {LARGEST}."))?;
   Ok(Asked {
      account: current_user(),
      channel: place.channel.ok_or("Open a channel to send the gif in.")?,
      guild: place.guild,
      delay: u16::try_from(delay.saturating_add(5) / 10).unwrap_or(u16::MAX),
      resolution,
      file,
      url,
      user,
      own_avatar,
   })
}

fn option(name: &str, description: &str, kind: OptionKind) -> CommandOption {
   CommandOption {
      name: name.to_owned(),
      description: description.to_owned(),
      kind,
      required: false,
      ..Default::default()
   }
}

struct PetPet;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_write, files, gateway, http, messages],
   tags: Hook,
   description: "Adds a /petpet slash command to create headpet gifs from any image",
   version: "1.0.1",
   min_sunbird: "2026.12.25.1200",
   author: "V, u32",
)]
impl Plugin for PetPet {
   async fn init() -> Result<(), String> {
      let command = declare_command(
         Hook::Command.into(),
         "petpet",
         "Create a petpet gif. You can only specify one of the image options",
         None,
         &CommandShape::Options(vec![
            option(
               "delay",
               "The delay between each frame in ms. Rounded to nearest 10ms. Defaults to the \
                minimum value of 20.",
               OptionKind::Integer,
            ),
            option(
               "resolution",
               "Resolution for the gif. Defaults to 120. If you enter an insane number and it \
                freezes Discord that's your fault.",
               OptionKind::Integer,
            ),
            // A file option would ask for a file however the command is run, so
            // this one asks for it only when it is on.
            option("image", "Image attachment to use", OptionKind::Boolean),
            option("url", "URL to fetch image from", OptionKind::Text),
            option(
               "user",
               "User whose avatar to use as image",
               OptionKind::User,
            ),
            option(
               "no-server-pfp",
               "Use the normal avatar instead of the server specific one when using the 'user' \
                option",
               OptionKind::Boolean,
            ),
         ]),
      )
      .map_err(|err| format!("no /petpet: {err:?}"))?;
      COMMAND.set(Some(command));
      Ok(())
   }

   async fn invoked(_tag: Hook, invocation: Invocation, place: Place) -> Outcome {
      match read(invocation, place) {
         Ok(asked) => {
            ASKED.with_borrow_mut(|waiting| waiting.push_back(asked));
            // JavaScript plugins stand still until a command returns.
            defer(Hook::Make.into(), 0);
            Outcome::None
         },
         Err(why) if say(place, &why) => Outcome::None,
         Err(why) => Outcome::Reply(why),
      }
   }

   async fn deferred(_tag: Hook, _id: u64) {
      let Some(asked) = ASKED.with_borrow_mut(VecDeque::pop_front) else {
         return;
      };
      match make(&asked).await {
         Ok(_) if current_user() != asked.account => {
            write(Level::Warn, "gif not staged: another account is signed in");
            toast(upload::SWITCHED);
         },
         // The message box of the channel takes it, as the original has it.
         Ok(gif) if stage(asked.channel, upload::NAME.to_owned(), gif.clone()).await.is_ok() => {},
         Ok(gif) => {
            PROMPT.set(None);
            match Prompt::open(gif, asked.account, asked.channel, asked.resolution) {
               Ok(prompt) => PROMPT.set(Some(prompt)),
               Err(err) => {
                  write(Level::Warn, &format!("no upload prompt: {}", err.name()));
                  toast("The gif could not be shown.");
               },
            }
         },
         Err(why) => {
            let place = Place {
               channel: Some(asked.channel),
               guild:   asked.guild,
            };
            // Another account may not have the chat.
            if current_user() != asked.account || !say(place, &why) {
               toast(&why);
            }
         },
      }
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      match (tag, event) {
         (Hook::Dialog, Event::Dismissed) | (Hook::Cancel, Event::Press) => PROMPT.set(None),
         (Hook::Send, Event::Press) => {
            if let Some(prompt) = PROMPT.take() {
               let (account, channel, gif) = prompt.close();
               if let Err(why) = upload::send(account, channel, gif).await {
                  write(Level::Warn, &format!("gif not sent: {why}"));
                  toast(&why);
               }
            }
         },
         _ => {},
      }
   }
}
