use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use sunbird::plugin::{
   discord::get,
   host::{
      defer,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      MediaItem,
      MediaKind,
      MenuAction,
      MenuSide,
      MenuTarget,
      UiError,
      add_menu_action,
      current_place,
      open_media,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   ProfileKind,
   Surface,
   ToJson as _,
   Tweak,
};

// Like Vencord's ViewIcons. Rows in the menus on people, servers and group DMs
// open their avatar, server avatar, avatar decoration, icon or banner full
// size in the media viewer, in the format and size picked here, and so does a
// click on a profile's avatar or banner where the host has the profile
// surface. Builds without the viewer API open the picture in the browser
// instead. A profile's avatar opened in Discord's own viewer also gets the
// copy and save an attachment has, for as long as the plugin is on.

const CDN: &str = "https://cdn.discordapp.com";

const TAG_AVATAR: u32 = 0;
const TAG_BANNER: u32 = 1;
const TAG_ICON: u32 = 2;
const TAG_GUILD_BANNER: u32 = 3;
const TAG_SERVER_AVATAR: u32 = 4;
const TAG_DECORATION: u32 = 5;
const TAG_GDM_ICON: u32 = 6;
/// `deferred`: fetch a person's profile, `id` the person.
const TAG_FETCH_USER: u32 = 10;
/// `deferred`: fetch a server, `id` the server.
const TAG_FETCH_GUILD: u32 = 11;
/// Surface listeners.
const TAG_GDM_ROWS: u32 = 20;
const TAG_GDM_PRESSED: u32 = 21;
const TAG_PROFILE_PRESSED: u32 = 22;
const TAG_USER_ROWS: u32 = 23;
const TAG_USER_PRESSED: u32 = 24;
const TAG_GUILD_ROWS: u32 = 25;
const TAG_GUILD_PRESSED: u32 = 26;

/// The rows of the menus on people, servers and group DMs by tag, with their
/// ids and labels, in the original's order.
static USER_ROWS: [(u32, &str, &str); 4] = [
   (TAG_AVATAR, "view-avatar", "View Avatar"),
   (TAG_BANNER, "view-banner", "View Banner"),
   (
      TAG_SERVER_AVATAR,
      "view-server-avatar",
      "View Server Avatar",
   ),
   (
      TAG_DECORATION,
      "view-avatar-decoration",
      "View Avatar Decoration",
   ),
];
static GUILD_ROWS: [(u32, &str, &str); 2] = [
   (TAG_ICON, "view-icon", "View Icon"),
   (TAG_GUILD_BANNER, "view-banner", "View Banner"),
];
static GDM_ROWS: [(u32, &str, &str); 1] = [(TAG_GDM_ICON, "view-group-channel-icon", "View Icon")];
const ROW_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M21,19V5c0,-1.1 -0.9,-2 -2,-2H5c-1.1,0 -2,0.9 -2,2v14c0,1.1 0.9,2 2,2h14c1.1,0 2,-0.9 2,-2zM8.5,13.5l2.5,3.01L14.5,12l4.5,6H5l3.5,-4.5z"/></svg>"#;
/// The host's name for a group of the plugins' own above a menu's last one.
const LAST_GROUP: &str = "last-group";

/// How long a fetched profile or server decides which rows show.
const FRESH_MS: u64 = 60_000;
/// Cached profiles and servers kept at most.
const CACHED_MAX: usize = 256;

/// The viewer sizes the original opens avatars and banners at.
const AVATAR_PX: u32 = 512;
const BANNER_PX: u32 = 1024;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Format {
   #[choice(value = "webp", label = "webp")]
   Webp,
   #[choice(value = "png", label = "png")]
   Png,
   #[choice(value = "jpg", label = "jpg")]
   Jpg,
}

impl Format {
   const fn ext(self) -> &'static str {
      match self {
         Self::Webp => "webp",
         Self::Png => "png",
         Self::Jpg => "jpg",
      }
   }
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
   #[setting(
      key = "format",
      title = "Format",
      description = "Choose the image format to use for non-animated images. Animated images will always use .webp",
      default = Format::Webp
   )]
   format: Format,
   #[setting(key = "imgSize", title = "Image Size", description = "The image size to use", default = Size::S1024)]
   size:   Size,
}

/// What a profile fetch found, hashes as Discord sends them.
#[derive(Clone, Default)]
struct Profile {
   avatar:        Option<String>,
   banner:        Option<String>,
   member_avatar: Option<String>,
   member_banner: Option<String>,
   decoration:    Option<String>,
   at:            u64,
   /// A fetch that failed, kept only so the menu does not retry every frame.
   failed:        bool,
}

#[derive(Clone, Default)]
struct GuildPictures {
   icon:   Option<String>,
   banner: Option<String>,
   at:     u64,
   failed: bool,
}

#[derive(Default)]
struct State {
   unlock:         Option<Held>,
   rows:           Vec<Action>,
   listeners:      Vec<Listener>,
   /// Whether a click on a profile's banner opens it, so the person menu
   /// needs no View Banner row.
   profile_clicks: bool,
   profiles:       HashMap<(u64, Option<u64>), Profile>,
   guilds:         HashMap<u64, GuildPictures>,
   /// Profile fetches asked for, with the server each is for.
   wanted_users:   HashMap<u64, Option<u64>>,
   wanted_guilds:  HashSet<u64>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// A CDN picture in the chosen format and size, as the original rewrites it:
/// animated ones stay animated as webp.
fn url(path: &str, hash: &str, options: &Options) -> String {
   if hash.starts_with("a_") {
      format!(
         "{CDN}/{path}/{hash}.webp?size={}&animated=true",
         options.size.px()
      )
   } else {
      format!(
         "{CDN}/{path}/{hash}.{}?size={}",
         options.format.ext(),
         options.size.px()
      )
   }
}

/// A decoration keeps its animation through `passthrough`, as the original
/// asks for it.
fn decoration_url(asset: &str, options: &Options) -> String {
   format!(
      "{CDN}/avatar-decoration-presets/{asset}.{}?size={}&passthrough=true",
      options.format.ext(),
      options.size.px()
   )
}

/// Discord's default avatar for someone without one, a png like the original
/// opens local assets.
fn default_avatar(user: u64) -> String {
   format!("{CDN}/embed/avatars/{}.png", (user >> 22) % 6)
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

fn fresh(at: u64) -> bool {
   now().saturating_sub(at) < FRESH_MS
}

/// Drops stale entries, then the oldest, so the caches stay small.
fn trim<K: Copy + Eq + std::hash::Hash, V>(map: &mut HashMap<K, V>, at: impl Fn(&V) -> u64) {
   map.retain(|_, value| fresh(at(value)));
   while map.len() > CACHED_MAX {
      let Some(oldest) = map
         .iter()
         .min_by_key(|(_, value)| at(value))
         .map(|(key, _)| *key)
      else {
         break;
      };
      map.remove(&oldest);
   }
}

/// Someone's profile, in `guild` when given, from the cache or Discord.
async fn profile(user: u64, guild: Option<u64>) -> Result<Profile, String> {
   if let Some(cached) = STATE.with_borrow(|state| {
      state
         .profiles
         .get(&(user, guild))
         .filter(|profile| !profile.failed && fresh(profile.at))
         .cloned()
   }) {
      return Ok(cached);
   }
   let path = match guild {
      Some(guild) => format!("/users/{user}/profile?with_mutual_guilds=false&guild_id={guild}"),
      None => format!("/users/{user}/profile?with_mutual_guilds=false"),
   };
   let body = fetch(path).await?;
   let found = Profile {
      avatar:        text(&body, &["user", "avatar"]),
      banner:        text(&body, &["user_profile", "banner"])
         .or_else(|| text(&body, &["user", "banner"])),
      member_avatar: guild.and_then(|_| text(&body, &["guild_member", "avatar"])),
      member_banner: guild.and_then(|_| {
         text(&body, &["guild_member_profile", "banner"])
            .or_else(|| text(&body, &["guild_member", "banner"]))
      }),
      decoration:    text(&body, &["user", "avatar_decoration_data", "asset"]),
      at:            now(),
      failed:        false,
   };
   STATE.with_borrow_mut(|state| {
      state.profiles.insert((user, guild), found.clone());
      trim(&mut state.profiles, |profile| profile.at);
   });
   Ok(found)
}

async fn guild_pictures(guild: u64) -> Result<GuildPictures, String> {
   if let Some(cached) = STATE.with_borrow(|state| {
      state
         .guilds
         .get(&guild)
         .filter(|found| !found.failed && fresh(found.at))
         .cloned()
   }) {
      return Ok(cached);
   }
   let body = fetch(format!("/guilds/{guild}")).await?;
   let found = GuildPictures {
      icon:   text(&body, &["icon"]),
      banner: text(&body, &["banner"]),
      at:     now(),
      failed: false,
   };
   STATE.with_borrow_mut(|state| {
      state.guilds.insert(guild, found.clone());
      trim(&mut state.guilds, |found| found.at);
   });
   Ok(found)
}

/// A cached answer for a person's conditional row, or a fetch started for the
/// next time the menu asks.
fn cached_profile(user: u64, guild: Option<u64>) -> Option<Profile> {
   STATE.with_borrow_mut(|state| {
      if let Some(found) = state
         .profiles
         .get(&(user, guild))
         .filter(|found| fresh(found.at))
      {
         return Some(found.clone());
      }
      if state.wanted_users.insert(user, guild).is_none() {
         defer(TAG_FETCH_USER, user);
      }
      None
   })
}

fn cached_guild(guild: u64) -> Option<GuildPictures> {
   STATE.with_borrow_mut(|state| {
      if let Some(found) = state.guilds.get(&guild).filter(|found| fresh(found.at)) {
         return Some(found.clone());
      }
      if state.wanted_guilds.insert(guild) {
         defer(TAG_FETCH_GUILD, guild);
      }
      None
   })
}

/// Opens `url` in the media viewer at the original's size, or in the browser
/// where this build has no viewer API.
fn view(url: String, width: u32, height: Option<u32>) {
   let item = MediaItem {
      url: url.clone(),
      kind: MediaKind::Image,
      width: Some(width),
      height,
   };
   match open_media(&[item], 0) {
      Ok(()) => {},
      Err(UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform) => {
         if open_url(&url).is_err() {
            toast("Couldn't open the browser");
         }
      },
      Err(err) => toast(&format!("Couldn't open the viewer: {}", err.name())),
   }
}

fn view_avatar(url: String) {
   view(url, AVATAR_PX, Some(AVATAR_PX));
}

fn view_banner(url: String) {
   view(url, BANNER_PX, None);
}

/// Opens what `pick` takes from someone's profile, or says there is none.
async fn open_from_profile(
   user: u64,
   guild: Option<u64>,
   what: &str,
   pick: impl FnOnce(&Profile, &Options) -> Option<(String, bool)>,
) {
   match profile(user, guild).await {
      Ok(found) => {
         match pick(&found, &Options::load()) {
            Some((url, true)) => view_banner(url),
            Some((url, false)) => view_avatar(url),
            None => toast(&format!("No {what} to show")),
         }
      },
      Err(err) => toast(&format!("Couldn't load the {what}: {err}")),
   }
}

fn avatar_of(user: u64, found: &Profile, options: &Options) -> String {
   found.avatar.as_deref().map_or_else(
      || default_avatar(user),
      |hash| url(&format!("avatars/{user}"), hash, options),
   )
}

fn row(label: &str, conditional: bool) -> MenuAction {
   MenuAction {
      row: Choice {
         label:  label.to_owned(),
         icon:   Some(Icon::Svg(ROW_ICON.to_owned())),
         danger: false,
      },
      priority: 0,
      conditional,
      children: Vec::new(),
   }
}

/// Listens for the rows and presses of the menu on `target`. `false` where the
/// host has no such menu.
fn listen_menu(target: &str, rows: u32, pressed: u32) -> bool {
   let options = format!(r#"{{"target":"{target}"}}"#);
   let area = Surface::Menus.name();
   let pair = listen(rows, area, MenusKind::Rows.name(), &options).and_then(|rows| {
      listen(pressed, area, MenusKind::Pressed.name(), &options).map(|pressed| [rows, pressed])
   });
   match pair {
      Ok(pair) => {
         STATE.with_borrow_mut(|state| state.listeners.extend(pair));
         true
      },
      Err(err) => {
         write(
            Level::Info,
            &format!("no {target} menu rows here: {}", err.name()),
         );
         false
      },
   }
}

/// Profile clicks, where the host has the profile surface.
fn listen_profile() {
   match listen(
      TAG_PROFILE_PRESSED,
      Surface::Profile.name(),
      ProfileKind::Pressed.name(),
      "null",
   ) {
      Ok(listener) => {
         STATE.with_borrow_mut(|state| {
            state.listeners.push(listener);
            state.profile_clicks = true;
         });
      },
      Err(err) => {
         write(
            Level::Info,
            &format!("no profile clicks here: {}", err.name()),
         );
      },
   }
}

/// Rows for a menu the `menus` surface lacks, in a group above its last one
/// where the host can place them.
fn add_rows(target: MenuTarget, rows: &[(u32, &str, &str)]) {
   for &(tag, _, label) in rows {
      if tag == TAG_BANNER && STATE.with_borrow(|state| state.profile_clicks) {
         continue;
      }
      match add_menu_action(tag, target, &row(label, tag != TAG_AVATAR)) {
         Ok(action) => {
            let _ = action.place(MenuSide::Before, LAST_GROUP);
            STATE.with_borrow_mut(|state| state.rows.push(action));
         },
         Err(err) => write(Level::Warn, &format!("no {label} row: {}", err.name())),
      }
   }
}

/// The rows of the menu listener `tag` is for, and the key of the id its
/// context has.
fn menu_of(tag: u32) -> Option<(&'static [(u32, &'static str, &'static str)], &'static str)> {
   match tag {
      TAG_USER_ROWS | TAG_USER_PRESSED => Some((&USER_ROWS[..], "user_id")),
      TAG_GUILD_ROWS | TAG_GUILD_PRESSED => Some((&GUILD_ROWS[..], "guild_id")),
      TAG_GDM_ROWS | TAG_GDM_PRESSED => Some((&GDM_ROWS[..], "channel_id")),
      _ => None,
   }
}

fn json_id(value: &Value, key: &str) -> Option<u64> {
   let field = value.get(key)?;
   field
      .unsigned()
      .or_else(|| field.text().and_then(|text| text.parse().ok()))
      .filter(|&id| id != 0)
}

async fn view_gdm_icon(channel: u64) {
   match fetch(format!("/channels/{channel}")).await {
      Ok(body) => {
         match text(&body, &["icon"]) {
            Some(hash) => {
               view_avatar(url(
                  &format!("channel-icons/{channel}"),
                  &hash,
                  &Options::load(),
               ))
            },
            None => toast("This group has no icon"),
         }
      },
      Err(err) => toast(&format!("Couldn't load the icon: {err}")),
   }
}

/// Whether row `tag` has a picture to open for the person or server `id`.
fn shows(tag: u32, id: u64) -> bool {
   match tag {
      TAG_AVATAR | TAG_GDM_ICON => true,
      TAG_SERVER_AVATAR => {
         current_place().guild.is_some_and(|guild| {
            cached_profile(id, Some(guild)).is_some_and(|found| found.member_avatar.is_some())
         })
      },
      TAG_DECORATION => {
         cached_profile(id, current_place().guild).is_some_and(|found| found.decoration.is_some())
      },
      // Where a profile's banner can't be clicked, the person menu opens it.
      TAG_BANNER => {
         !STATE.with_borrow(|state| state.profile_clicks)
            && cached_profile(id, current_place().guild)
               .is_some_and(|found| found.banner.is_some() || found.member_banner.is_some())
      },
      TAG_ICON => cached_guild(id).is_some_and(|found| found.icon.is_some()),
      TAG_GUILD_BANNER => cached_guild(id).is_some_and(|found| found.banner.is_some()),
      _ => false,
   }
}

/// Opens what row `tag` is for on the person, server or group `id`.
async fn open_row(tag: u32, id: u64) {
   let guild = current_place().guild;
   match tag {
      TAG_AVATAR => {
         open_from_profile(id, guild, "avatar", |found, options| {
            Some((avatar_of(id, found, options), false))
         })
         .await;
      },
      TAG_SERVER_AVATAR => {
         let Some(guild) = guild else {
            return;
         };
         open_from_profile(id, Some(guild), "server avatar", |found, options| {
            let hash = found.member_avatar.as_deref()?;
            Some((
               url(&format!("guilds/{guild}/users/{id}/avatars"), hash, options),
               false,
            ))
         })
         .await;
      },
      TAG_DECORATION => {
         open_from_profile(id, guild, "avatar decoration", |found, options| {
            Some((decoration_url(found.decoration.as_deref()?, options), false))
         })
         .await;
      },
      TAG_BANNER => {
         open_from_profile(id, guild, "banner", |found, options| {
            let member = guild
               .zip(found.member_banner.as_deref())
               .map(|(guild, hash)| {
                  url(&format!("guilds/{guild}/users/{id}/banners"), hash, options)
               });
            let main = || {
               found
                  .banner
                  .as_deref()
                  .map(|hash| url(&format!("banners/{id}"), hash, options))
            };
            Some((member.or_else(main)?, true))
         })
         .await;
      },
      TAG_GDM_ICON => view_gdm_icon(id).await,
      TAG_ICON | TAG_GUILD_BANNER => {
         let banner = tag == TAG_GUILD_BANNER;
         let what = if banner { "banner" } else { "icon" };
         match guild_pictures(id).await {
            Ok(found) => {
               let options = Options::load();
               let hash = if banner { found.banner } else { found.icon };
               match hash {
                  Some(hash) if banner => {
                     view_banner(url(&format!("banners/{id}"), &hash, &options))
                  },
                  Some(hash) => view_avatar(url(&format!("icons/{id}"), &hash, &options)),
                  None => toast(&format!("No {what} to show")),
               }
            },
            Err(err) => toast(&format!("Couldn't load the {what}: {err}")),
         }
      },
      _ => {},
   }
}

struct ViewIcons;

#[sunbird_sdk::plugin(
   settings: Options,
   platform: "desktop",
   grants: [discord_read, surfaces],
   description: "Makes avatars and banners in user profiles clickable, adds View Icon/Banner/Avatar Decoration entries in the user, server and group channel context menu.",
   version: "1.3.4",
   min_sunbird: "2026.12.25.1200",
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
      listen_profile();
      if !listen_menu("user", TAG_USER_ROWS, TAG_USER_PRESSED) {
         add_rows(MenuTarget::User, &USER_ROWS);
      }
      if !listen_menu("guild", TAG_GUILD_ROWS, TAG_GUILD_PRESSED) {
         add_rows(MenuTarget::Guild, &GUILD_ROWS);
      }
      listen_menu("gdm", TAG_GDM_ROWS, TAG_GDM_PRESSED);
      Ok(())
   }

   fn menu_action_visible(tag: u32, _target: MenuTarget, id: u64) -> bool {
      shows(tag, id)
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         TAG_FETCH_USER => {
            let Some(guild) = STATE.with_borrow(|state| state.wanted_users.get(&id).copied())
            else {
               return;
            };
            if let Err(err) = profile(id, guild).await {
               write(Level::Debug, &format!("profile {id}: {err}"));
               // Remember the miss so the menu does not ask again every frame.
               // A 404 is a deleted account: it stays missing, so it is never
               // asked for again this run.
               let at = if err == "HTTP 404" { u64::MAX } else { now() };
               STATE.with_borrow_mut(|state| {
                  state.profiles.insert((id, guild), Profile {
                     at,
                     failed: true,
                     ..Profile::default()
                  });
               });
            }
            STATE.with_borrow_mut(|state| state.wanted_users.remove(&id));
         },
         TAG_FETCH_GUILD => {
            if let Err(err) = guild_pictures(id).await {
               write(Level::Debug, &format!("server {id}: {err}"));
               STATE.with_borrow_mut(|state| {
                  state.guilds.insert(id, GuildPictures {
                     at: now(),
                     failed: true,
                     ..GuildPictures::default()
                  });
               });
            }
            STATE.with_borrow_mut(|state| state.wanted_guilds.remove(&id));
         },
         _ => {},
      }
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      open_row(tag, id).await;
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let (rows, key) = menu_of(tag)?;
      let id = json_id(&Value::parse(&payload)?.get("context")?, key)?;
      let rows = rows
         .iter()
         .filter(|(row, ..)| shows(*row, id))
         .map(|(_, id, label)| {
            format!(
               r#"{{"id":"{id}","label":"{label}","icon":{},"alone":true}}"#,
               ROW_ICON.to_json()
            )
         })
         .collect::<Vec<_>>()
         .join(",");
      Some(format!("[{rows}]"))
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      if let Some((rows, key)) = menu_of(tag) {
         let pressed = json.get("id").and_then(|id| id.text());
         let row = rows
            .iter()
            .find(|(_, id, _)| pressed.as_deref() == Some(*id));
         let id = json
            .get("context")
            .and_then(|context| json_id(&context, key));
         if let Some((row, ..)) = row
            && let Some(id) = id
         {
            open_row(*row, id).await;
         }
         return;
      }
      match tag {
         TAG_PROFILE_PRESSED => {
            let what = json.get("what").and_then(|what| what.text());
            let Some(user) = json_id(&json, "user") else {
               return;
            };
            let guild = json_id(&json, "guild");
            match what.as_deref() {
               // The profile shows the server avatar when there is one, so
               // that is the one a click opens.
               Some("avatar") => {
                  open_from_profile(user, guild, "avatar", |found, options| {
                     let member = guild
                        .zip(found.member_avatar.as_deref())
                        .map(|(guild, hash)| {
                           url(
                              &format!("guilds/{guild}/users/{user}/avatars"),
                              hash,
                              options,
                           )
                        });
                     Some((
                        member.unwrap_or_else(|| avatar_of(user, found, options)),
                        false,
                     ))
                  })
                  .await;
               },
               Some("banner") => {
                  open_from_profile(user, guild, "banner", |found, options| {
                     let member = guild
                        .zip(found.member_banner.as_deref())
                        .map(|(guild, hash)| {
                           url(
                              &format!("guilds/{guild}/users/{user}/banners"),
                              hash,
                              options,
                           )
                        });
                     let main = || {
                        found
                           .banner
                           .as_deref()
                           .map(|hash| url(&format!("banners/{user}"), hash, options))
                     };
                     Some((member.or_else(main)?, true))
                  })
                  .await;
               },
               _ => {},
            }
         },
         _ => {},
      }
   }
}
