use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   json::Value,
   types::Place,
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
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
const MAX_IMAGES: usize = 99;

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
   #[choice(value = "hide", label = "Hide it")]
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
   #[setting(key = "avatarButton", title = "Avatars", description = "Show avatars", default = true)]
   avatars:         bool,
   #[setting(key = "bannerButton", title = "Banners", description = "Show banners", default = true)]
   banners:         bool,
   #[setting(
      key = "decoration",
      title = "Decoration",
      description = "Show the avatar decoration",
      default = true
   )]
   decoration:      bool,
   #[setting(
      key = "guildHeader",
      title = "Server menu row",
      description = "View a server's icon and banner from the menu on it",
      default = true
   )]
   guild:           bool,
   #[setting(
      key = "prefer",
      title = "Show first",
      description = "When someone has a server avatar or banner, which one comes first",
      default = Prefer::Server
   )]
   prefer:          Prefer,
   #[setting(
      key = "noBanner",
      title = "No banner",
      description = "When someone has no banner",
      default = NoBanner::Color
   )]
   no_banner:       NoBanner,
   #[setting(key = "format", title = "Still format", description = "Format for still images", default = Format::Webp)]
   format:          Format,
   #[setting(
      key = "animatedFormat",
      title = "Animated format",
      description = "Format for animated images",
      default = AnimatedFormat::Webp
   )]
   animated_format: AnimatedFormat,
   #[setting(
      key = "imgSize",
      title = "Image size",
      description = "Size to open (copied links use the biggest, 4096)",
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

#[derive(Default)]
struct State {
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

async fn user_pictures(user: u64, guild: Option<u64>) -> Result<(Vec<Picture>, Option<String>), String> {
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
            let url = format!("{CDN}/embed/avatars/{}.png", (user >> 22) % 6);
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
      let none = member.is_none() && main.is_none();
      pictures.extend(ordered(member, main, options.prefer));
      if none && options.no_banner == NoBanner::Color {
         color = ["user_profile", "user"]
            .iter()
            .find_map(|scope| body.get(scope)?.get("accent_color")?.unsigned())
            .map(|rgb| format!("#{rgb:06x}"));
      }
   }

   if options.decoration
      && let Some(asset) = text(&body, &["user", "avatar_decoration_data", "asset"])
   {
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
            width:  None,
            height: None,
         }
      })
      .collect::<Vec<_>>();
   let index = u32::try_from(index).unwrap_or(0);
   match open_media(&items, index) {
      Ok(()) => true,
      Err(UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform) => false,
      Err(err) => {
         toast(&format!("Couldn't open the viewer: {}", err.name()));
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

/// Puts up or takes down the server menu row to match its setting.
fn sync_guild_row(on: bool) {
   let present = STATE.with_borrow(|state| state.guild_row.is_some());
   if on == present {
      return;
   }
   let action = if on {
      match add_menu_action(TAG_GUILD, MenuTarget::Guild, &row("View Icon & Banner")) {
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
   grants: [discord_read],
   platform: "desktop",
   description: "View someone's avatar, banner and decoration, or a server's icon and banner, full size from the menu on them",
   version: "1.1.0",
   author: "Cindercord",
)]
impl Plugin for ProfileImages {
   async fn init() -> Result<(), String> {
      let user_row = add_menu_action(TAG_USER, MenuTarget::User, &row("View Profile Images"))
         .map_err(|err| format!("no row in the menu on people: {}", err.name()))?;
      STATE.with_borrow_mut(|state| state.user_row = Some(user_row));
      sync_guild_row(Options::load().guild);
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, settings: Options) {
      if matches!(key, OptionsKey::Guild) {
         sync_guild_row(settings.guild);
      }
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      let result = match tag {
         TAG_USER => {
            let guild = current_place().guild;
            user_pictures(id, guild).await.map(|(pictures, color)| ("Profile Images", pictures, color))
         },
         TAG_GUILD => guild_pictures(id).await.map(|pictures| ("Server Images", pictures, None)),
         _ => return,
      };
      match result {
         Ok((_, pictures, None)) if pictures.is_empty() => toast("Nothing to show"),
         Ok((_, pictures, None)) if view(&pictures, 0) => {},
         Ok((title, pictures, color)) => {
            if let Err(err) = show(title, pictures, color) {
               toast(&format!("Couldn't open the viewer: {}", err.name()));
            }
         },
         Err(err) => toast(&format!("Couldn't load the images: {err}")),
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
            toast("Copied the colour");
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
         toast("Copied the link");
      } else if !view(&pictures, index) && open_url(&picture.original).is_err() {
         toast("Couldn't open the browser");
      }
   }
}
