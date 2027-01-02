use std::{
   cell::RefCell,
   collections::HashMap,
};
use sunbird_sdk::{
   DecorationsKind,
   DecorationsOp,
   NoticesOp,
   Pin,
   PinLayer,
   PinPlace,
   ProfileKind,
   ProfileOp,
   Surface,
   ToastKind,
   WindowKind,
   toast_args,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   host::defer,
   json::Value,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      choose,
      Dialog,
      DialogSize,
      Image,
      MediaItem,
      MediaKind,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_menu_action,
      copy,
      current_place,
      open_dialog,
      open_media,
      open_url,
      toast,
   },
};

const CDN: &str = "https://cdn.discordapp.com";
const TAG_USER: u32 = 0;
const TAG_GUILD: u32 = 1;
const TAG_INERT: u32 = 2;
const TAG_OPEN: u32 = 100;
const TAG_COPY: u32 = 200;
const TAG_COLOR: u32 = 300;
const TAG_PROFILE: u32 = 400;
const TAG_PROBE: u32 = 401;
const TAG_PIN_ICON: u32 = 500;
const TAG_PIN_BANNER: u32 = 501;
const TAG_PLACE: u32 = 502;
/// Discord's box over the server's banner, there only for a server with one.
const GUILD_BANNER: &str = "guild-banner-hover";
const BUTTON_AVATAR: &str = "avatar";
const BUTTON_BANNER: &str = "banner";
const MAX_IMAGES: usize = 99;
/// The original's icons, 24x24 paths filled in the current colour.
const PERSON_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" fill-rule="evenodd" d="M12 23a11 11 0 1 0 0-22 11 11 0 0 0 0 22Zm0-2a8.96 8.96 0 0 0 6.36-2.63C17.08 16.33 14.73 15 12 15s-5.08 1.33-6.36 3.37A8.96 8.96 0 0 0 12 21Zm0-8a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7Z"/></svg>"##;
const PICTURE_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" fill-rule="evenodd" d="M2 6a4 4 0 0 1 4-4h12a4 4 0 0 1 4 4v12a4 4 0 0 1-4 4H6a4 4 0 0 1-4-4V6Zm4-2a2 2 0 0 0-2 2v8.59l3.3-3.3a1 1 0 0 1 1.4 0L14 16.59l2.3-2.3a1 1 0 0 1 1.4 0L20 16.6V6a2 2 0 0 0-2-2H6Zm11 4.5a1.5 1.5 0 1 1-3 0 1.5 1.5 0 0 1 3 0Z"/></svg>"##;

const SERVER_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#fff" fill-rule="evenodd" d="M12 23a11 11 0 1 0 0-22 11 11 0 0 0 0 22Zm0-2a9 9 0 1 0 0-18 9 9 0 0 0 0 18Zm-4.5-5.5 3-4 2.25 3 1.5-2 2.25 3h-9Zm7-6a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3Z"/></svg>"##;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Corner {
   #[choice(value = "right", label = "Top right")]
   Right,
   #[choice(value = "left", label = "Top left")]
   Left,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Prefer {
   #[choice(value = "server", label = "Server one")]
   Server,
   #[choice(value = "global", label = "Main one")]
   Global,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum NoBanner {
   #[choice(value = "color", label = "Show banner colour")]
   Color,
   #[choice(value = "hide", label = "Hide the button")]
   Hide,
}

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
enum AnimatedFormat {
   #[choice(value = "webp", label = "webp")]
   Webp,
   #[choice(value = "gif", label = "gif")]
   Gif,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Size {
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
      key = "avatarButton",
      title = "Avatar Button",
      description = "Show the View Avatar button",
      default = true
   )]
   avatars:         bool,
   #[setting(
      key = "bannerButton",
      title = "Banner Button",
      description = "Show the View Banner button",
      default = true
   )]
   banners:         bool,
   #[setting(
      key = "profileRow",
      title = "Profile Row",
      description = "Full profile: square buttons next to Message",
      default = true
   )]
   profile_row:     bool,
   #[setting(
      key = "pillsPopout",
      title = "Pills Popout",
      description = "Profile popout: buttons on the banner",
      default = true
   )]
   pills_popout:    bool,
   #[setting(
      key = "pillsModal",
      title = "Pills Modal",
      description = "Full profile: buttons on the banner (only Banner when the square buttons are \
                     on)",
      default = true
   )]
   pills_modal:     bool,
   #[setting(
      key = "pillsSidebar",
      title = "Pills Sidebar",
      description = "DM side panel: buttons on the banner",
      default = true
   )]
   pills_sidebar:   bool,
   #[setting(
      key = "guildHeader",
      title = "Guild Header",
      description = "Server banner: buttons for the server's icon and banner",
      default = true
   )]
   guild:           bool,
   #[setting(
      key = "pillCorner",
      title = "Pill Corner",
      description = "Which corner of the banner the buttons sit in",
      default = Corner::Right
   )]
   pill_corner:     Corner,
   #[setting(
      key = "prefer",
      title = "Prefer",
      description = "When someone has a server avatar or banner, which one opens first (use the arrows in the viewer for the other)",
      default = Prefer::Server
   )]
   prefer:          Prefer,
   #[setting(
      key = "noBanner",
      title = "No Banner",
      description = "When someone has no banner (the colour button copies the colour code)",
      default = NoBanner::Color
   )]
   no_banner:       NoBanner,
   #[setting(key = "format", title = "Format", description = "Format for still images", default = Format::Webp)]
   format:          Format,
   #[setting(
      key = "animatedFormat",
      title = "Animated Format",
      description = "Format for animated images",
      default = AnimatedFormat::Webp
   )]
   animated_format: AnimatedFormat,
   #[setting(
      key = "imgSize",
      title = "Img Size",
      description = "Image size to open (copy and open-link use the biggest, 4096)",
      default = Size::S1024
   )]
   size:            Size,
}

#[derive(Clone)]
struct Picture {
   label:    String,
   url:      String,
   original: String,
   wide:     bool,
}

/// What a profile's buttons need to know: whether there's a banner to show,
/// for the place it was looked up in.
#[derive(Clone, Copy)]
struct Probe {
   guild:      Option<u64>,
   has_banner: bool,
   /// Whether the server profile has its own avatar beside the main one.
   avatars:    bool,
   /// Whether it has both a server and a main banner.
   banners:    bool,
   /// The colour shown in place of a missing banner, 0xRRGGBB.
   color:      Option<u32>,
}

#[derive(Default)]
struct State {
   /// The `profile` surface's buttons and pressed hooks, where the host has
   /// them.
   profile:   Vec<Listener>,
   probes:    HashMap<u64, Option<Probe>>,
   /// The colours Discord filled banners with, 0xRRGGBB, by user.
   painted:   HashMap<u64, u32>,
   /// What the open right-click menu is about.
   menu:      Option<(Vec<Picture>, Option<String>)>,
   /// The buttons on the server's banner, and whether the icon's is one.
   pins:      Option<(bool, Vec<Listener>)>,
   place:     Option<Listener>,
   guild:     Option<u64>,
   /// Whether that server has a banner to have buttons on.
   banner:    bool,
   user_row:  Option<Action>,
   guild_row: Option<Action>,
   pictures:  Vec<Picture>,
   color:     Option<String>,
   dialog:    Option<(Mounted, Node)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// A CDN path in the chosen format and size, and the same at 4096 for copying and the browser.
fn sized(path: &str, hash: &str, label: &str, wide: bool, options: &Options) -> Picture {
   let animated = hash.starts_with("a_");
   let ext = if animated {
      match options.animated_format {
         AnimatedFormat::Webp => "webp",
         AnimatedFormat::Gif => "gif",
      }
   } else {
      match options.format {
         Format::Webp => "webp",
         Format::Png => "png",
         Format::Jpg => "jpg",
      }
   };
   let flag = if animated && ext == "webp" { "&animated=true" } else { "" };
   let base = format!("{CDN}/{path}/{hash}.{ext}");
   Picture {
      label: label.to_owned(),
      url: format!("{base}?size={}{flag}", options.size.px()),
      original: format!("{base}?size=4096{flag}"),
      wide,
   }
}

/// Discord's toast in the colours of `kind`, else the host's plain one.
fn say(text: &str, kind: ToastKind) {
   let shown = call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   );
   if shown.is_err() {
      toast(text);
   }
}

/// Which of Discord's default avatars `user` has: by the tag where there still
/// is one, as bots have, else by the id.
fn default_avatar(user: u64, tag: Option<&str>) -> u64 {
   match tag.and_then(|tag| tag.parse::<u64>().ok()) {
      Some(tag) if tag > 0 => tag % 5,
      _ => (user >> 22) % 6,
   }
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

fn ordered(server: Option<Picture>, main: Option<Picture>, prefer: Prefer) -> Vec<Picture> {
   let mut list = server.into_iter().chain(main).collect::<Vec<_>>();
   if prefer == Prefer::Global {
      list.reverse();
   }
   list
}

/// The profile's own colour: its theme's first, the server profile's before the
/// main one's, else its accent.
fn profile_color(body: &Value) -> Option<u64> {
   ["guild_member_profile", "user_profile"]
      .iter()
      .find_map(|scope| {
         body
            .get(scope)?
            .get("theme_colors")?
            .items()
            .first()?
            .unsigned()
      })
      .or_else(|| {
         ["guild_member_profile", "user_profile", "user"]
            .iter()
            .find_map(|scope| body.get(scope)?.get("accent_color")?.unsigned())
      })
}

/// What a button's tooltip says, like "View server avatar (arrows: main
/// avatar)" for two images, the preferred one first.
fn tooltip(kind: &str, both: bool, prefer: Prefer) -> String {
   if !both {
      return format!("View {kind}");
   }
   let (first, second) = match prefer {
      Prefer::Server => ("server", "main"),
      Prefer::Global => ("main", "server"),
   };
   format!("View {first} {kind} (arrows: {second} {kind})")
}

async fn user_pictures(
   user: u64,
   guild: Option<u64>,
) -> Result<(Vec<Picture>, Option<String>), String> {
   let options = Options::load();
   let path = match guild {
      Some(guild) => format!("/users/{user}/profile?with_mutual_guilds=false&guild_id={guild}"),
      None => format!("/users/{user}/profile?with_mutual_guilds=false"),
   };
   let response = get(path).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   let body = Value::parse(&response.body).ok_or("bad reply")?;
   let mut pictures = Vec::new();

   if options.avatars {
      let member = guild.zip(text(&body, &["guild_member", "avatar"])).map(|(guild, hash)| {
         sized(&format!("guilds/{guild}/users/{user}/avatars"), &hash, "Server Avatar", false, &options)
      });
      let label = if member.is_some() { "Main Avatar" } else { "Avatar" };
      let main = match text(&body, &["user", "avatar"]) {
         Some(hash) => sized(&format!("avatars/{user}"), &hash, label, false, &options),
         None => {
            let url = format!(
               "{CDN}/embed/avatars/{}.png",
               default_avatar(user, text(&body, &["user", "discriminator"]).as_deref())
            );
            Picture {
               label:    label.to_owned(),
               url:      url.clone(),
               original: url,
               wide:     false,
            }
         },
      };
      pictures.extend(ordered(member, Some(main), options.prefer));
   }

   let mut color = None;
   if options.banners {
      let member = guild
         .zip(
            text(&body, &["guild_member_profile", "banner"])
               .or_else(|| text(&body, &["guild_member", "banner"])),
         )
         .map(|(guild, hash)| {
            sized(&format!("guilds/{guild}/users/{user}/banners"), &hash, "Server Banner", true, &options)
         });
      let label = if member.is_some() { "Main Banner" } else { "Banner" };
      let main = text(&body, &["user_profile", "banner"])
         .or_else(|| text(&body, &["user", "banner"]))
         .map(|hash| sized(&format!("banners/{user}"), &hash, label, true, &options));
      pictures.extend(ordered(member, main, options.prefer));
      color = profile_color(&body)
         .or_else(|| STATE.with_borrow(|state| state.painted.get(&user).copied().map(u64::from)))
         .map(|rgb| format!("#{rgb:06x}"));
   }

   if let Some(asset) = text(&body, &["user", "avatar_decoration_data", "asset"]) {
      let url = format!("{CDN}/avatar-decoration-presets/{asset}.png?size=1024&passthrough=true");
      pictures.push(Picture {
         label:    "Decoration".to_owned(),
         url:      url.clone(),
         original: url,
         wide:     false,
      });
   }
   Ok((pictures, color))
}

async fn guild_pictures(guild: u64) -> Result<Vec<Picture>, String> {
   let options = Options::load();
   let response = get(format!("/guilds/{guild}")).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   let body = Value::parse(&response.body).ok_or("bad reply")?;
   let icon = text(&body, &["icon"])
      .map(|hash| sized(&format!("icons/{guild}"), &hash, "Server Icon", false, &options));
   let banner = text(&body, &["banner"])
      .map(|hash| sized(&format!("banners/{guild}"), &hash, "Server Banner", true, &options));
   Ok(icon.into_iter().chain(banner).collect())
}

/// One button of the `profile` surface: a pill over the banner or a square
/// in the action row.
#[derive(sunbird_sdk::ToJson)]
struct ProfileButton {
   id:     String,
   label:  String,
   place:  String,
   icon:   Option<String>,
   swatch: Option<u32>,
   corner: String,
   tooltip: String,
   /// The cards a pill shows on: `popout`, `modal`, `sidebar`.
   surfaces: Vec<String>,
}

fn payload_user(payload: &Value) -> Option<u64> {
   payload.get("user")?.text()?.parse().ok()
}

/// The `buttons` answer for the profile in `payload`: View Avatar and View
/// Banner, like the original's. Without a banner, the banner button follows
/// the "No banner" setting once the profile was looked up.
fn profile_buttons(payload: &str) -> Option<String> {
   let payload = Value::parse(payload)?;
   let user = payload_user(&payload)?;
   let painted = payload
      .get("banner_color")
      .and_then(|rgb| rgb.unsigned())
      .and_then(|rgb| u32::try_from(rgb).ok());
   if let Some(rgb) = painted {
      STATE.with_borrow_mut(|state| {
         if state.painted.len() > 200 {
            state.painted.clear();
         }
         state.painted.insert(user, rgb);
      });
   }
   let options = Options::load();
   let guild = current_place().guild;
   let probe = STATE.with_borrow_mut(|state| {
      match state.probes.get(&user) {
         Some(Some(probe)) if probe.guild == guild => Some(Some(*probe)),
         Some(None) => Some(None),
         _ => {
            if state.probes.len() > 128 {
               state.probes.clear();
            }
            state.probes.insert(user, None);
            None
         },
      }
   });
   if probe.is_none() && (options.avatars || options.banners) {
      defer(TAG_PROBE, user);
   }
   let cards = [
      ("popout", options.pills_popout),
      ("modal", options.pills_modal),
      ("sidebar", options.pills_sidebar),
   ]
   .into_iter()
   .filter(|&(_, on)| on)
   .map(|(card, _)| card.to_owned())
   .collect::<Vec<_>>();
   let pills = !cards.is_empty();
   let corner = match options.pill_corner {
      Corner::Right => "right",
      Corner::Left => "left",
   };
   // The banner's look: its picture, its colour, or nothing. Until the
   // profile is looked up it is taken to have one, like the original.
   let known = probe.flatten();
   let banner = if !options.banners {
      None
   } else if known.is_none_or(|probe| probe.has_banner) {
      Some((None, "BANNER".to_owned()))
   } else {
      match (options.no_banner, known.and_then(|probe| probe.color).or(painted)) {
         (NoBanner::Color, Some(rgb)) => Some((Some(rgb), format!("#{rgb:06x}"))),
         _ => None,
      }
   };
   let mut buttons = Vec::new();
   let mut add = |place: &str, id: &str, label: &str, icon: &str, swatch: Option<u32>| {
      // The full profile already has the row's Avatar square, like the
      // original, which drops that pill there.
      let surfaces = if place == "actions" {
         vec!["modal".to_owned()]
      } else if id == BUTTON_AVATAR && options.profile_row {
         cards.iter().filter(|card| *card != "modal").cloned().collect()
      } else {
         cards.clone()
      };
      if surfaces.is_empty() {
         return;
      }
      let tooltip = match (id, swatch) {
         (BUTTON_AVATAR, _) => {
            tooltip("avatar", known.is_some_and(|probe| probe.avatars), options.prefer)
         },
         (_, Some(rgb)) => format!("No banner. Colour #{rgb:06x}, click to copy"),
         _ => tooltip("banner", known.is_some_and(|probe| probe.banners), options.prefer),
      };
      buttons.push(ProfileButton {
         id: id.to_owned(),
         label: label.to_owned(),
         place: place.to_owned(),
         icon: swatch.is_none().then(|| icon.to_owned()),
         swatch,
         corner: corner.to_owned(),
         tooltip,
         surfaces,
      });
   };
   for (place, on) in [("banner", pills), ("actions", options.profile_row)] {
      if !on {
         continue;
      }
      if options.avatars {
         let label = if place == "banner" { "AVATAR" } else { "Avatar" };
         add(place, BUTTON_AVATAR, label, PERSON_ICON, None);
      }
      if let Some((swatch, label)) = &banner {
         let label = if place == "banner" || swatch.is_some() { label.as_str() } else { "Banner" };
         add(place, BUTTON_BANNER, label, PICTURE_ICON, *swatch);
      }
   }
   (!buttons.is_empty()).then(|| buttons.to_json())
}

/// Looks up which images `user` has where the profile is open, then
/// redraws that profile's buttons.
async fn probe(user: u64) {
   let guild = current_place().guild;
   let probe = match user_pictures(user, guild).await {
      Ok((pictures, color)) => {
         let has = |label: &str| pictures.iter().any(|picture| picture.label == label);
         Probe {
            guild,
            has_banner: pictures.iter().any(|picture| picture.wide),
            avatars: has("Server Avatar"),
            banners: has("Server Banner") && has("Main Banner"),
            color: color.and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok()),
         }
      },
      // A deleted account has no banner, and asking again only gets the same 404.
      Err(err) if err == "HTTP 404" => {
         Probe {
            guild,
            has_banner: false,
            avatars: false,
            banners: false,
            color: None,
         }
      },
      Err(_) => {
         STATE.with_borrow_mut(|state| state.probes.remove(&user));
         return;
      },
   };
   STATE.with_borrow_mut(|state| state.probes.insert(user, Some(probe)));
   let _ = call(
      Surface::Profile.name(),
      ProfileOp::Refresh.name(),
      &format!("{{\"user\":\"{user}\"}}"),
   );
}

/// A press on one of the profile buttons: the avatars (and decoration) or the
/// banners in the media viewer, or the banner colour copied.
async fn pressed(payload: &str) {
   let Some(payload) = Value::parse(payload) else { return };
   if payload.get("what").and_then(|what| what.text()).as_deref() == Some("menu") {
      if let Some(row) = payload.get("row").and_then(|row| row.text()) {
         menu_pressed(&row);
      }
      return;
   }
   if payload.get("what").and_then(|what| what.text()).as_deref() != Some("button") {
      return;
   }
   let Some(user) = payload_user(&payload) else { return };
   let banner = match payload.get("id").and_then(|id| id.text()).as_deref() {
      Some(BUTTON_AVATAR) => false,
      Some(BUTTON_BANNER) => true,
      _ => return,
   };
   let right = payload.get("mouse").and_then(|mouse| mouse.text()).as_deref() == Some("right");
   let (pictures, color) = match user_pictures(user, current_place().guild).await {
      Ok(loaded) => loaded,
      Err(err) => {
         say(&format!("Couldn't load the images: {err}"), ToastKind::Critical);
         return;
      },
   };
   let pictures = pictures
      .into_iter()
      .filter(|picture| picture.wide == banner)
      .collect::<Vec<_>>();
   if right {
      let color = color.filter(|_| banner);
      if !open_menu(Surface::Profile.name(), ProfileOp::Menu.name(), &pictures, color.as_ref()) {
         menu(pictures, color).await;
      }
      return;
   }
   // Left click views the avatars without the decoration, as the original's
   // gallery does; the decoration is in the right-click menu.
   let pictures = if banner {
      pictures
   } else {
      pictures.into_iter().filter(|picture| picture.label != "Decoration").collect()
   };
   if pictures.is_empty() {
      match color.filter(|_| banner) {
         Some(hex) => {
            copy(&hex);
            say("Copied banner colour", ToastKind::Success);
         },
         None => toast("Nothing to show"),
      }
      return;
   }
   if !view(&pictures, 0) {
      let title = if banner { "Banner" } else { "Avatar" };
      if let Err(err) = show(title, pictures, None) {
         say(&format!("Couldn't open the viewer: {}", err.name()), ToastKind::Critical);
      }
   }
}

/// A row of a right-click menu.
#[derive(sunbird_sdk::ToJson)]
struct MenuRow {
   id:       String,
   label:    String,
   children: Vec<MenuRow>,
}

impl MenuRow {
   fn new(id: String, label: &str) -> Self {
      Self {
         id,
         label: label.to_owned(),
         children: Vec::new(),
      }
   }
}

/// The original's right-click menu: a View row for each image with Copy Link
/// and Open in Browser in its submenu, and Copy Colour on the banner's. False
/// where this client cannot open it.
fn open_menu(area: &str, op: &str, pictures: &[Picture], color: Option<&String>) -> bool {
   let mut rows = pictures
      .iter()
      .enumerate()
      .map(|(at, picture)| {
         MenuRow {
            children: vec![
               MenuRow::new(format!("copy-{at}"), "Copy Link"),
               MenuRow::new(format!("open-{at}"), "Open in Browser"),
            ],
            ..MenuRow::new(format!("view-{at}"), &format!("View {}", picture.label))
         }
      })
      .collect::<Vec<_>>();
   if let Some(hex) = color {
      rows.push(MenuRow::new("color".to_owned(), &format!("Copy Colour {hex}")));
   }
   if rows.is_empty() {
      return true;
   }
   STATE.with_borrow_mut(|state| state.menu = Some((pictures.to_vec(), color.cloned())));
   call(area, op, &format!("{{\"rows\":{}}}", rows.to_json())).is_ok()
}

/// Does what row `id` of the open menu says.
fn menu_pressed(id: &str) {
   let Some((pictures, color)) = STATE.with_borrow(|state| state.menu.clone()) else {
      return;
   };
   if id == "color" {
      if let Some(hex) = color {
         copy(&hex);
         say("Copied banner colour", ToastKind::Success);
      }
      return;
   }
   let Some((what, picture)) = id
      .split_once('-')
      .and_then(|(what, at)| Some((what, pictures.get(at.parse::<usize>().ok()?)?)))
   else {
      return;
   };
   match what {
      "view" => view_among(&pictures, picture),
      "copy" => copy_link(picture),
      "open" => open_link(picture),
      _ => {},
   }
}

/// Opens `picture` in the viewer, with those of `pictures` it goes with: the
/// decoration is on its own, as in the original.
fn view_among(pictures: &[Picture], picture: &Picture) {
   let viewed = pictures
      .iter()
      .filter(|other| (other.label == "Decoration") == (picture.label == "Decoration"))
      .cloned()
      .collect::<Vec<_>>();
   let at = viewed.iter().position(|other| other.label == picture.label).unwrap_or(0);
   if !view(&viewed, at) {
      open_link(picture);
   }
}

fn copy_link(picture: &Picture) {
   copy(&picture.original);
   say("Copied link", ToastKind::Success);
}

fn open_link(picture: &Picture) {
   if open_url(&picture.original).is_err() {
      say("Couldn't open the browser", ToastKind::Critical);
   }
}

/// [`open_menu`] as two lists, where the client has no such menu.
async fn menu(pictures: Vec<Picture>, color: Option<String>) {
   let mut rows = pictures
      .iter()
      .map(|picture| {
         Choice {
            label:  format!("View {}", picture.label),
            icon:   None,
            danger: false,
         }
      })
      .collect::<Vec<_>>();
   if let Some(hex) = &color {
      rows.push(Choice {
         label:  format!("Copy Colour {hex}"),
         icon:   None,
         danger: false,
      });
   }
   if rows.is_empty() {
      toast("Nothing to show");
      return;
   }
   let Some(index) = choose(None, None, rows).await.map(|index| index as usize) else {
      return;
   };
   let Some(picture) = pictures.get(index) else {
      if let Some(hex) = color {
         copy(&hex);
         say("Copied banner colour", ToastKind::Success);
      }
      return;
   };
   let choices = ["View", "Copy Link", "Open in Browser"]
      .iter()
      .map(|label| {
         Choice {
            label:  (*label).to_owned(),
            icon:   None,
            danger: false,
         }
      })
      .collect();
   match choose(Some(picture.label.clone()), None, choices).await {
      Some(0) => view_among(&pictures, picture),
      Some(1) => copy_link(picture),
      Some(2) => open_link(picture),
      _ => {},
   }
}

/// One of the server banner's two buttons, like the original's pills.
fn pin(tag: u32, text: &str, icon: &str, tooltip: &str) -> Option<Listener> {
   let pin = Pin {
      on: GUILD_BANNER,
      place: PinPlace::Over,
      inset: [None, Some(10.0), Some(10.0), None],
      row: Some(6.0),
      size: Some(12.0),
      padding: [0.0, 9.0],
      height: Some(22.0),
      radius: 11.0,
      gap: 5.0,
      icon: &[PinLayer { svg: icon, color: None }],
      text: Some(text),
      text_size: Some(10.0),
      weight: Some(700.0),
      color: Some("#ffffff"),
      background: Some("#000000"),
      alpha: Some(0.45),
      hover: Some(0.65),
      border: Some(("#ffffff", 0.15)),
      tooltip: Some(tooltip),
      press: true,
      right: true,
      ..Pin::default()
   };
   listen(tag, Surface::Decorations.name(), DecorationsKind::Pin.name(), &pin.json()).ok()
}

/// Puts the buttons on the server's banner. False where the client cannot.
fn put_pins(icon: bool) -> bool {
   if STATE.with_borrow(|state| state.pins.as_ref().is_some_and(|(with, _)| *with == icon)) {
      return true;
   }
   STATE.with_borrow_mut(|state| state.pins = None);
   let mut pins = Vec::new();
   if icon {
      pins.extend(pin(TAG_PIN_ICON, "ICON", SERVER_ICON, "View server icon"));
   }
   let Some(banner) = pin(TAG_PIN_BANNER, "BANNER", PICTURE_ICON, "View server banner") else {
      return false;
   };
   pins.push(banner);
   STATE.with_borrow_mut(|state| state.pins = Some((icon, pins)));
   true
}

/// Whether `guild` has an icon and a banner, by what Discord keeps of it. One
/// it does not know is taken to have only the icon.
async fn has_pictures(guild: u64) -> (bool, bool) {
   let query = "SELECT coalesce(json_extract(CAST(v AS TEXT), '$.properties.icon'), \
                json_extract(CAST(v AS TEXT), '$.icon'), ''), coalesce(json_extract(CAST(v AS \
                TEXT), '$.properties.banner'), json_extract(CAST(v AS TEXT), '$.banner'), '') \
                FROM guilds WHERE k = ? LIMIT 1";
   let found = sql(query.to_owned(), vec![format!("{guild:020}")]).await;
   match found
      .ok()
      .and_then(|found| found.rows.into_iter().next())
      .as_deref()
   {
      Some([Cell::Text(icon), Cell::Text(banner)]) => (!icon.is_empty(), !banner.is_empty()),
      _ => (true, false),
   }
}

/// Has the server banner's buttons go with the server on screen.
async fn follow_guild(guild: Option<u64>) {
   let Some(guild) = guild else {
      return;
   };
   if STATE.with_borrow_mut(|state| state.guild.replace(guild)) == Some(guild) {
      return;
   }
   let (icon, banner) = has_pictures(guild).await;
   let still = STATE.with_borrow_mut(|state| {
      let still = state.guild == Some(guild) && state.pins.is_some();
      if still {
         state.banner = banner;
      }
      still
   });
   if still {
      put_pins(icon);
   }
}

/// A press on one of the server banner's buttons, or a row of its menu.
async fn pin_pressed(banner: bool, payload: &str) {
   let Some(payload) = Value::parse(payload) else { return };
   if let Some(row) = payload.get("row").and_then(|row| row.text()) {
      menu_pressed(&row);
      return;
   }
   let Some(guild) = current_place().guild else { return };
   let right = payload.get("menu").and_then(|menu| menu.boolean()) == Some(true);
   let pictures = match guild_pictures(guild).await {
      Ok(pictures) => pictures,
      Err(err) => {
         say(&format!("Couldn't load the images: {err}"), ToastKind::Critical);
         return;
      },
   };
   let pictures = pictures
      .into_iter()
      .filter(|picture| picture.wide == banner)
      .collect::<Vec<_>>();
   let Some(picture) = pictures.first() else {
      toast("Nothing to show");
      return;
   };
   if !right {
      view_among(&pictures, picture);
   } else if !open_menu(
      Surface::Decorations.name(),
      DecorationsOp::PinMenu.name(),
      &pictures,
      None,
   ) {
      menu(pictures, None).await;
   }
}

/// Listens for the profile's buttons and their presses. Empty where the host
/// has no profile surface.
fn listen_profile() -> Vec<Listener> {
   let buttons = listen(
      TAG_PROFILE,
      Surface::Profile.name(),
      ProfileKind::Buttons.name(),
      r#"{"banner_color":true}"#,
   );
   let pressed = listen(TAG_PROFILE, Surface::Profile.name(), ProfileKind::Pressed.name(), "null");
   match (buttons, pressed) {
      (Ok(buttons), Ok(pressed)) => vec![buttons, pressed],
      (Err(err), _) | (_, Err(err)) => {
         sunbird::plugin::log::write(
            sunbird::plugin::log::Level::Info,
            &format!("no profile buttons, using the menu row: {}", err.name()),
         );
         Vec::new()
      },
   }
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack { gap, align, wrap: false }
}

fn label(value: String, style: TextStyle) -> Component {
   Component::Text(Text { value, style, color: None })
}

fn button(label: &str, style: ButtonStyle) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled: false,
   })
}

fn show(title: &str, pictures: Vec<Picture>, color: Option<String>) -> Result<(), UiError> {
   let root = Node::create(TAG_INERT, &Component::Scroll(Scroll {
      max_height: Some(640),
      columns:    1,
   }))?;
   let column = Node::create(TAG_INERT, &Component::Column(stack(Space::Lg, Align::Stretch)))?;
   root.insert(&column, None);
   for (index, picture) in pictures.iter().take(MAX_IMAGES).enumerate() {
      let index = u32::try_from(index).unwrap_or(0);
      let block = Node::create(TAG_INERT, &Component::Column(stack(Space::Sm, Align::Start)))?;
      block.insert(&Node::create(TAG_INERT, &label(picture.label.clone(), TextStyle::Label))?, None);
      let (width, height) = if picture.wide { (480, 192) } else { (256, 256) };
      block.insert(
         &Node::create(TAG_INERT, &Component::Image(Image {
            url: picture.url.clone(),
            width,
            height,
         }))?,
         None,
      );
      let actions = Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))?;
      actions.insert(&Node::create(TAG_OPEN + index, &button("Open full size", ButtonStyle::Secondary))?, None);
      actions.insert(&Node::create(TAG_COPY + index, &button("Copy link", ButtonStyle::Secondary))?, None);
      block.insert(&actions, None);
      column.insert(&block, None);
   }
   if let Some(hex) = &color {
      let block = Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))?;
      block.insert(&Node::create(TAG_INERT, &label(format!("No banner, colour {hex}"), TextStyle::Muted))?, None);
      block.insert(&Node::create(TAG_COLOR, &button("Copy colour", ButtonStyle::Secondary))?, None);
      column.insert(&block, None);
   }
   let mounted = open_dialog(
      &Dialog {
         title:    title.to_owned(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      None,
   )?;
   STATE.with_borrow_mut(|state| {
      state.pictures = pictures;
      state.color = color;
      state.dialog = Some((mounted, root));
   });
   Ok(())
}

/// Opens `pictures` in Discord's media viewer at `index`. False where this build
/// has no viewer API, so the caller falls back to the dialog or the browser.
fn view(pictures: &[Picture], index: usize) -> bool {
   let items = pictures
      .iter()
      .map(|picture| {
         MediaItem {
            url:    picture.url.clone(),
            kind:   MediaKind::Image,
            width:  Some(if picture.wide { 1024 } else { 512 }),
            height: (!picture.wide).then_some(512),
         }
      })
      .collect::<Vec<_>>();
   let index = u32::try_from(index).unwrap_or(0);
   match open_media(&items, index) {
      Ok(()) => true,
      Err(UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform) => false,
      Err(err) => {
         say(&format!("Couldn't open the viewer: {}", err.name()), ToastKind::Critical);
         true
      },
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

/// Puts up or takes down the buttons on the server's banner to match their
/// setting, and the row in the server menu for where there are none.
async fn sync_guild(on: bool) {
   if !on {
      STATE.with_borrow_mut(|state| {
         state.pins = None;
         state.place = None;
         state.guild = None;
      });
      sync_guild_row(false);
      return;
   }
   let pinned = put_pins(true);
   sync_guild_row(true);
   if !pinned {
      return;
   }
   let place = listen(
      TAG_PLACE,
      Surface::Window.name(),
      WindowKind::ChannelChanged.name(),
      "null",
   );
   STATE.with_borrow_mut(|state| state.place = place.ok());
   follow_guild(current_place().guild).await;
}

/// Puts up or takes down the server menu row.
fn sync_guild_row(on: bool) {
   let present = STATE.with_borrow(|state| state.guild_row.is_some());
   if on == present {
      return;
   }
   let action = if on {
      match add_menu_action(TAG_GUILD, MenuTarget::Guild, &MenuAction {
         conditional: true,
         ..row("View Icon & Banner")
      }) {
         Ok(action) => Some(action),
         Err(err) => {
            sunbird::plugin::log::write(
               sunbird::plugin::log::Level::Warn,
               &format!("no row in the server menu: {}", err.name()),
            );
            None
         },
      }
   } else {
      None
   };
   STATE.with_borrow_mut(|state| state.guild_row = action);
}

struct ProfileImages;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, discord_read, surfaces],
   platform: "desktop",
   description: "Adds View Avatar and View Banner buttons right on profiles (popout, full profile, DM side panel) and Icon and Banner buttons on a server's banner. Opens the full-size or animated image in Discord's viewer; right-click a button for server/main versions, the avatar decoration, copy link and open in browser.",
   version: "1.5.0",
   min_sunbird: "2027.01.02.0130",
   author: "Cindercord",
)]
impl Plugin for ProfileImages {
   async fn init() -> Result<(), String> {
      // View Avatar and View Banner on profiles, like the original; where the
      // host has no profile buttons, a row in the menu on people instead.
      let profile = listen_profile();
      let user_row = if profile.is_empty() {
         Some(
            add_menu_action(TAG_USER, MenuTarget::User, &row("View Profile Images"))
               .map_err(|err| format!("no row in the menu on people: {}", err.name()))?,
         )
      } else {
         None
      };
      STATE.with_borrow_mut(|state| {
         state.profile = profile;
         state.user_row = user_row;
      });
      sync_guild(Options::load().guild).await;
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, settings: Options) {
      if matches!(key, OptionsKey::Guild) {
         sync_guild(settings.guild).await;
         return;
      }
      if STATE.with_borrow(|state| !state.profile.is_empty()) {
         let _ = call(Surface::Profile.name(), ProfileOp::Refresh.name(), "null");
      }
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == TAG_PROBE {
         probe(id).await;
      }
   }

   fn surface_filter(tag: u32, _area: String, kind: String, payload: String) -> Option<String> {
      (tag == TAG_PROFILE && kind == ProfileKind::Buttons.name()).then(|| profile_buttons(&payload))?
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      match tag {
         TAG_PROFILE if kind == ProfileKind::Pressed.name() => pressed(&payload).await,
         TAG_PIN_ICON | TAG_PIN_BANNER => pin_pressed(tag == TAG_PIN_BANNER, &payload).await,
         TAG_PLACE => follow_guild(current_place().guild).await,
         _ => {},
      }
   }

   /// The server's row shows where the client has no buttons on a banner, and
   /// for the open server when it has an icon and no banner.
   fn menu_action_visible(tag: u32, _target: MenuTarget, id: u64) -> bool {
      tag != TAG_GUILD
         || STATE.with_borrow(|state| {
            state
               .pins
               .as_ref()
               .is_none_or(|(icon, _)| *icon && !state.banner && state.guild == Some(id))
         })
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      let result = match tag {
         TAG_USER => {
            let guild = current_place().guild;
            user_pictures(id, guild).await.map(|(pictures, color)| {
               let color = color.filter(|_| {
                  Options::load().no_banner == NoBanner::Color
                     && !pictures.iter().any(|picture| picture.wide)
               });
               ("Profile Images", pictures, color)
            })
         },
         TAG_GUILD => guild_pictures(id).await.map(|pictures| ("Server Images", pictures, None)),
         _ => return,
      };
      match result {
         Ok((_, pictures, None)) if pictures.is_empty() => toast("Nothing to show"),
         Ok((_, pictures, None)) if view(&pictures, 0) => {},
         Ok((title, pictures, color)) => {
            if let Err(err) = show(title, pictures, color) {
               say(&format!("Couldn't open the viewer: {}", err.name()), ToastKind::Critical);
            }
         },
         Err(err) => say(&format!("Couldn't load the images: {err}"), ToastKind::Critical),
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      if matches!(event, Event::Dismissed) {
         STATE.with_borrow_mut(|state| state.dialog = None);
         return;
      }
      if !matches!(event, Event::Press) {
         return;
      }
      if tag == TAG_COLOR {
         if let Some(hex) = STATE.with_borrow(|state| state.color.clone()) {
            copy(&hex);
            say("Copied banner colour", ToastKind::Success);
         }
         return;
      }
      let (base, copying) = match tag {
         TAG_OPEN..TAG_COPY => (TAG_OPEN, false),
         TAG_COPY..TAG_COLOR => (TAG_COPY, true),
         _ => return,
      };
      let index = (tag - base) as usize;
      let pictures = STATE.with_borrow(|state| state.pictures.clone());
      let Some(picture) = pictures.get(index) else { return };
      if copying {
         copy(&picture.original);
         say("Copied link", ToastKind::Success);
      } else if !view(&pictures, index) && open_url(&picture.original).is_err() {
         say("Couldn't open the browser", ToastKind::Critical);
      }
   }
}
