//! Equicord's SteamStatusSync: sets the Steam status that goes with the Discord
//! one, through Steam's `steam://friends/status/` links.

use std::cell::RefCell;

use sunbird::plugin::{
   apps::open_app_url,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   json::Value,
   log::{
      Level,
      write,
   },
};
use sunbird_sdk::{
   Event,
   UserSettings,
};

/// The settings update that carries the account's settings, not its favorites.
const PRELOADED: u64 = 1;
const STATUS_SETTINGS: u64 = 11;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Status {
   #[choice(value = "online", label = "Online")]
   Online,
   #[choice(value = "away", label = "Away")]
   Away,
   #[choice(value = "invisible", label = "Invisible")]
   Invisible,
   #[choice(value = "offline", label = "Offline (Disconnect Steam Chat)")]
   Offline,
   #[choice(value = "none", label = "Disabled")]
   None,
}

impl Status {
   const fn link(self) -> Option<&'static str> {
      match self {
         Self::Online => Some("steam://friends/status/online"),
         Self::Away => Some("steam://friends/status/away"),
         Self::Invisible => Some("steam://friends/status/invisible"),
         Self::Offline => Some("steam://friends/status/offline"),
         Self::None => None,
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "onlineStatus",
      title = "Online Status",
      description = "Steam status when on Online",
      default = Status::Online
   )]
   online:         Status,
   #[setting(
      key = "idleStatus",
      title = "Idle Status",
      description = "Steam status when on Idle",
      default = Status::Away
   )]
   idle:           Status,
   #[setting(
      key = "dndStatus",
      title = "Dnd Status",
      description = "Steam status when on Do Not Disturb",
      default = Status::None
   )]
   dnd:            Status,
   #[setting(
      key = "invisibleStatus",
      title = "Invisible Status",
      description = "Steam status when on Invisible",
      default = Status::Invisible
   )]
   invisible:      Status,
   #[setting(
      key = "goInvisibleIfActivityIsHidden",
      title = "Go Invisible If Activity Is Hidden",
      description = "Always go invisible if hiding game activity on Discord",
      default = false
   )]
   hide_with_game: bool,
}

thread_local! {
   static HOOK: RefCell<Option<Subscription>> = const { RefCell::new(None) };
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
   let mut value = 0;
   for shift in (0..64).step_by(7) {
      let (&byte, rest) = bytes.split_first()?;
      *bytes = rest;
      value |= u64::from(byte & 0x7F) << shift;
      if byte < 0x80 {
         return Some(value);
      }
   }
   None
}

/// The last length-delimited field `number` of `proto`, none when it does not
/// decode.
fn field(mut proto: &[u8], number: u64) -> Option<&[u8]> {
   let mut found = None;
   while !proto.is_empty() {
      let key = varint(&mut proto)?;
      let width = match key & 7 {
         0 => {
            varint(&mut proto)?;
            continue;
         },
         1 => 8,
         2 => usize::try_from(varint(&mut proto)?).ok()?,
         5 => 4,
         _ => return None,
      };
      let bytes = proto.get(..width)?;
      proto = &proto[width..];
      if key & 7 == 2 && key >> 3 == number {
         found = Some(bytes);
      }
   }
   found
}

fn from_base64(text: &str) -> Option<Vec<u8>> {
   let mut out = Vec::with_capacity(text.len() / 4 * 3);
   let (mut bits, mut held) = (0_u32, 0);
   for byte in text.trim_end_matches('=').bytes() {
      let value = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'+' => 62,
         b'/' => 63,
         _ => return None,
      };
      bits = bits << 6 | u32::from(value);
      held += 6;
      if held >= 8 {
         held -= 8;
         out.push(u8::try_from(bits >> held & 0xFF).ok()?);
      }
   }
   Some(out)
}

/// The Steam link for the status in settings update `json`, none when it has no
/// status or that status is Disabled.
fn steam_link(json: &Value) -> Option<&'static str> {
   let settings = json.get("settings")?;
   if settings.get("type")?.unsigned()? != PRELOADED {
      return None;
   }
   let proto = from_base64(&settings.get("proto")?.text()?)?;
   let status = field(field(field(&proto, STATUS_SETTINGS)?, 1)?, 1)?;
   let options = Options::load();
   if options.hide_with_game && UserSettings::new(&proto).shows_current_game() == Some(false) {
      return Status::Invisible.link();
   }
   match status {
      b"online" => options.online,
      b"idle" => options.idle,
      b"dnd" => options.dnd,
      b"invisible" => options.invisible,
      _ => return None,
   }
   .link()
}

struct SteamStatusSync;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, apps],
   description: "Sync your status to Steam! (Online, Away, Invisible, or Offline.)",
   version: "1.0.0",
   author: "niko",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for SteamStatusSync {
   async fn init() -> Result<(), String> {
      let hook = subscribe(0, Event::UserSettingsProtoUpdate.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })?;
      HOOK.set(Some(hook));
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      if let Some(link) = steam_link(&payload.json())
         && let Err(err) = open_app_url(link)
      {
         write(Level::Warn, &format!("{link}: {}", err.name()));
      }
   }
}
