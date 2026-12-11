use std::cell::RefCell;

use sunbird::plugin::{
   discord::get,
   json::Value,
   log::{
      Level,
      write,
   },
   tweaks::{
      Held,
      take,
   },
   ui::{
      Action,
      Choice,
      MediaItem,
      MediaKind,
      MenuAction,
      MenuTarget,
      UiError,
      add_menu_action,
      current_place,
      open_media,
      open_url,
      toast,
   },
};
use sunbird_sdk::Tweak;

// Like Vencord's ViewIcons. Rows in the menus on people and servers open their
// avatar, banner or icon full size in Discord's media viewer, in the format and
// size picked here. Builds without the viewer API open the picture in the
// browser instead. A profile's avatar opened in the viewer also gets the copy
// and save an attachment has, for as long as the plugin is on.

const CDN: &str = "https://cdn.discordapp.com";
const TAG_AVATAR: u32 = 0;
const TAG_BANNER: u32 = 1;
const TAG_ICON: u32 = 2;
const TAG_GUILD_BANNER: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Format {
   #[choice(value = "webp", label = "webp")]
   Webp,
   #[choice(value = "png", label = "png")]
   Png,
   #[choice(value = "jpg", label = "jpg")]
   Jpg,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Size {
   #[choice(value = "128", label = "128")]
   S128,
   #[choice(value = "256", label = "256")]
   S256,
   #[choice(value = "512", label = "512")]
   S512,
   #[choice(value = "1024", label = "1024")]
   S1024,
   #[choice(value = "2048", label = "2048")]
   S2048,
   #[choice(value = "4096", label = "4096")]
   S4096,
}

impl Size {
   const fn px(self) -> u32 {
      match self {
         Self::S128 => 128,
         Self::S256 => 256,
         Self::S512 => 512,
         Self::S1024 => 1024,
         Self::S2048 => 2048,
         Self::S4096 => 4096,
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(key = "format", title = "Format", description = "Format still images open in", default = Format::Webp)]
   format: Format,
   #[setting(key = "imgSize", title = "Image size", description = "Size images open at", default = Size::S1024)]
   size:   Size,
}

#[derive(Default)]
struct State {
   unlock: Option<Held>,
   rows:   Vec<Action>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// A CDN picture in the chosen format and size. Animated ones stay animated:
/// as webp when webp is picked, as gif otherwise.
fn url(path: &str, hash: &str, options: &Options) -> String {
   let animated = hash.starts_with("a_");
   let ext = match (options.format, animated) {
      (Format::Webp, _) => "webp",
      (_, true) => "gif",
      (Format::Png, false) => "png",
      (Format::Jpg, false) => "jpg",
   };
   let flag = if animated && ext == "webp" { "&animated=true" } else { "" };
   format!("{CDN}/{path}/{hash}.{ext}?size={}{flag}", options.size.px())
}

fn text(value: &Value, path: &[&str]) -> Option<String> {
   let (first, rest) = path.split_first()?;
   let next = value.get(first)?;
   if rest.is_empty() {
      next.text().filter(|text| !text.is_empty())
   } else {
      text(&next, rest)
   }
}

async fn fetch(path: String) -> Result<Value, String> {
   let response = get(path).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "bad reply".to_owned())
}

/// Someone's avatars, the server one first when they have one here, or their
/// banners the same way.
async fn user_urls(user: u64, guild: Option<u64>, banner: bool) -> Result<Vec<String>, String> {
   let options = Options::load();
   let path = match guild {
      Some(guild) => format!("/users/{user}/profile?with_mutual_guilds=false&guild_id={guild}"),
      None => format!("/users/{user}/profile?with_mutual_guilds=false"),
   };
   let body = fetch(path).await?;
   let mut urls = Vec::new();
   if banner {
      if let Some(guild) = guild
         && let Some(hash) = text(&body, &["guild_member_profile", "banner"])
            .or_else(|| text(&body, &["guild_member", "banner"]))
      {
         urls.push(url(&format!("guilds/{guild}/users/{user}/banners"), &hash, &options));
      }
      if let Some(hash) = text(&body, &["user_profile", "banner"]).or_else(|| text(&body, &["user", "banner"])) {
         urls.push(url(&format!("banners/{user}"), &hash, &options));
      }
   } else {
      if let Some(guild) = guild
         && let Some(hash) = text(&body, &["guild_member", "avatar"])
      {
         urls.push(url(&format!("guilds/{guild}/users/{user}/avatars"), &hash, &options));
      }
      urls.push(match text(&body, &["user", "avatar"]) {
         Some(hash) => url(&format!("avatars/{user}"), &hash, &options),
         None => format!("{CDN}/embed/avatars/{}.png", (user >> 22) % 6),
      });
   }
   Ok(urls)
}

async fn guild_urls(guild: u64, banner: bool) -> Result<Vec<String>, String> {
   let options = Options::load();
   let body = fetch(format!("/guilds/{guild}")).await?;
   let (field, path) = if banner { ("banner", "banners") } else { ("icon", "icons") };
   Ok(text(&body, &[field])
      .map(|hash| url(&format!("{path}/{guild}"), &hash, &options))
      .into_iter()
      .collect())
}

/// Opens `urls` in the media viewer, or the first in the browser where this
/// build has no viewer API.
fn view(urls: &[String]) {
   let items = urls
      .iter()
      .map(|url| {
         MediaItem {
            url:    url.clone(),
            kind:   MediaKind::Image,
            width:  None,
            height: None,
         }
      })
      .collect::<Vec<_>>();
   match open_media(&items, 0) {
      Ok(()) => {},
      Err(UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform) => {
         if open_url(&urls[0]).is_err() {
            toast("Couldn't open the browser");
         }
      },
      Err(err) => toast(&format!("Couldn't open the viewer: {}", err.name())),
   }
}

fn row(label: &str) -> MenuAction {
   MenuAction {
      row:         Choice {
         label:  label.to_owned(),
         icon:   None,
         danger: false,
      },
      priority:    0,
      conditional: false,
      children:    Vec::new(),
   }
}

struct ViewIcons;

#[sunbird_sdk::plugin(
   settings: Options,
   platform: "desktop",
   grants: [discord_read],
   description: "Open avatars, banners and server icons full size in the media viewer, and copy or save avatars there (Desktop)",
   version: "1.2.0",
   author: "acasamit",
)]
impl Plugin for ViewIcons {
   async fn init() -> Result<(), String> {
      match take(Tweak::SaveAvatars.name()) {
         Ok(held) => STATE.with_borrow_mut(|state| state.unlock = Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!(
                  "the avatar viewer is unavailable on this build of Phoenix: {}",
                  err.name()
               ),
            )
         },
      }
      let wanted = [
         (TAG_AVATAR, MenuTarget::User, "View Avatar"),
         (TAG_BANNER, MenuTarget::User, "View Banner"),
         (TAG_ICON, MenuTarget::Guild, "View Icon"),
         (TAG_GUILD_BANNER, MenuTarget::Guild, "View Banner"),
      ];
      for (tag, target, label) in wanted {
         match add_menu_action(tag, target, &row(label)) {
            Ok(action) => STATE.with_borrow_mut(|state| state.rows.push(action)),
            Err(err) => write(Level::Warn, &format!("no {label} row: {}", err.name())),
         }
      }
      Ok(())
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      let (result, what) = match tag {
         TAG_AVATAR => (user_urls(id, current_place().guild, false).await, "avatar"),
         TAG_BANNER => (user_urls(id, current_place().guild, true).await, "banner"),
         TAG_ICON => (guild_urls(id, false).await, "icon"),
         TAG_GUILD_BANNER => (guild_urls(id, true).await, "banner"),
         _ => return,
      };
      match result {
         Ok(urls) if urls.is_empty() => toast(&format!("No {what} to show")),
         Ok(urls) => view(&urls),
         Err(err) => toast(&format!("Couldn't load the {what}: {err}")),
      }
   }
}
