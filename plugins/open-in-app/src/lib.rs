use std::cell::RefCell;

use sunbird::plugin::{
   apps::open_app_url,
   commands::{
      Argument,
      Command,
      DeclareError,
      Outcome,
      Parameter,
      ParameterKind,
      Value as CommandValue,
      declare,
   },
   entities::Message,
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
      choose,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "spotify",
      title = "Spotify",
      description = "Open Spotify links in the Spotify app",
      default = true
   )]
   spotify:  bool,
   #[setting(
      key = "steam",
      title = "Steam",
      description = "Open Steam store and community links in Steam",
      default = true
   )]
   steam:    bool,
   #[setting(
      key = "epic",
      title = "Epic Games",
      description = "Open Epic Games Store links in the Epic Games Launcher",
      default = true
   )]
   epic:     bool,
   #[setting(
      key = "tidal",
      title = "Tidal",
      description = "Open Tidal links in the Tidal app",
      default = true
   )]
   tidal:    bool,
   #[setting(
      key = "itunes",
      title = "iTunes",
      description = "Open Apple Music links in the iTunes app",
      default = true
   )]
   itunes:   bool,
   #[setting(
      key = "vrcx",
      title = "VRCX",
      description = "Open VRChat links in the VRCX app",
      default = true
   )]
   vrcx:     bool,
   #[setting(
      key = "telegram",
      title = "Telegram",
      description = "Open Telegram links in the Telegram app",
      default = true
   )]
   telegram: bool,
}

const LINK: &str = "link";

/// The link menu row's id.
const OPEN_ROW: &str = "open-in-app";

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

/// One web link an app opens, with the app link it becomes.
struct AppLink {
   app:  &'static str,
   link: String,
}

/// `url` without its `#fragment` and `?query`.
fn bare(url: &str) -> &str {
   url.split(['#', '?']).next().unwrap_or(url)
}

/// The path segments of `url` after `https://host/` when the host is one of `hosts`.
fn segments<'url>(url: &'url str, hosts: &[&str]) -> Option<Vec<&'url str>> {
   let rest = url.strip_prefix("https://")?;
   let (host, path) = rest.split_once('/')?;
   if !hosts.iter().any(|known| host.eq_ignore_ascii_case(known)) {
      return None;
   }
   Some(
      bare(path)
         .split('/')
         .filter(|part| !part.is_empty())
         .collect(),
   )
}

fn spotify(url: &str) -> Option<String> {
   let mut parts = segments(url, &["open.spotify.com"])?;
   if parts
      .first()
      .is_some_and(|first| first.starts_with("intl-") && first.len() == 7)
   {
      parts.remove(0);
   }
   let [kind, id, ..] = parts.as_slice() else {
      return None;
   };
   [
      "track",
      "album",
      "artist",
      "playlist",
      "user",
      "episode",
      "prerelease",
   ]
   .contains(kind)
   .then(|| format!("spotify://{kind}/{id}"))
}

fn steam(url: &str) -> Option<String> {
   let parts = segments(url, &[
      "steamcommunity.com",
      "store.steampowered.com",
      "help.steampowered.com",
   ])?;
   if parts.is_empty() {
      return None;
   }
   let page = url.split('#').next().unwrap_or(url);
   Some(format!("steam://openurl/{page}"))
}

fn epic(url: &str) -> Option<String> {
   let rest = url.strip_prefix("https://store.epicgames.com/")?;
   let rest = bare(rest);
   (!rest.is_empty()).then(|| format!("com.epicgames.launcher://store/{rest}"))
}

fn tidal(url: &str) -> Option<String> {
   let mut parts = segments(url, &["tidal.com", "listen.tidal.com"])?;
   if parts.first() == Some(&"browse") {
      parts.remove(0);
   }
   let [kind, id, ..] = parts.as_slice() else {
      return None;
   };
   let known = [
      "track", "album", "artist", "playlist", "user", "video", "mix",
   ]
   .contains(kind);
   let hex = id
      .chars()
      .take_while(|ch| ch.is_ascii_hexdigit() || *ch == '-')
      .collect::<String>();
   (known && !hex.is_empty()).then(|| format!("tidal://{kind}/{hex}"))
}

fn itunes(url: &str) -> Option<String> {
   let mut parts = segments(url, &["music.apple.com", "geo.music.apple.com"])?;
   if parts
      .first()
      .is_some_and(|first| first.len() == 2 && first.chars().all(|ch| ch.is_ascii_lowercase()))
   {
      parts.remove(0);
   }
   let kind = *parts.first()?;
   if !["album", "artist", "playlist", "song", "curator"].contains(&kind) {
      return None;
   }
   match parts.get(1..) {
      Some([name]) => Some(format!("itunes://music.apple.com/us/{kind}/{name}")),
      Some([name, id, ..]) => Some(format!("itunes://music.apple.com/us/{kind}/{name}/{id}")),
      _ => None,
   }
}

fn vrcx(url: &str) -> Option<String> {
   let rest = url.strip_prefix("https://vrchat.com/home/")?;
   let rest = rest.split('#').next().unwrap_or(rest);
   let (kind, id) = rest.split_once('/')?;
   (["user", "avatar", "world", "group"].contains(&kind) && !id.is_empty())
      .then(|| format!("vrcx://{kind}/{id}"))
}

fn telegram(url: &str) -> Option<String> {
   let name = url.strip_prefix("https://t.me/")?;
   (!name.is_empty()
      && name
         .chars()
         .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
   .then(|| format!("tg://resolve?domain={name}"))
}

/// Whether `url` is a shortlink of an app the settings let through, which
/// the host follows to where it lands before asking again, as Equicord's
/// `shortlinkMatch`.
fn shortlink(url: &str, options: &Options) -> bool {
   let rules: [(bool, &str); 2] = [
      (options.spotify, "spotify.link"),
      (options.steam, "s.team"),
   ];
   rules.iter().any(|(on, host)| {
      *on && segments(url, &[host]).is_some_and(|parts| !parts.is_empty())
   })
}

/// The app link for a web link the settings let through.
fn convert(url: &str, options: &Options) -> Option<AppLink> {
   let rules: [(&'static str, bool, fn(&str) -> Option<String>); 7] = [
      ("Spotify", options.spotify, spotify),
      ("Steam", options.steam, steam),
      ("Epic Games", options.epic, epic),
      ("Tidal", options.tidal, tidal),
      ("iTunes", options.itunes, itunes),
      ("VRCX", options.vrcx, vrcx),
      ("Telegram", options.telegram, telegram),
   ];
   rules
      .iter()
      .filter(|(_, on, _)| *on)
      .find_map(|(app, _, rule)| rule(url).map(|link| AppLink { app, link }))
}

/// Every `https://` link in `text`, as Discord would cut it.
fn links(text: &str) -> impl Iterator<Item = &str> {
   text
      .split(|ch: char| ch.is_whitespace() || matches!(ch, '<' | '>' | '(' | ')' | '"' | '|'))
      .filter_map(|word| word.find("https://").map(|at| &word[at..]))
      .map(|link| link.trim_end_matches(['.', ',', '!', '*', '_', '~', '`']))
}

fn app_links(message: &Message) -> Vec<AppLink> {
   let options = Options::load();
   let content = message.content().unwrap_or_default();
   let embedded = message
      .embeds()
      .into_iter()
      .filter_map(|embed| embed.url())
      .collect::<Vec<_>>();
   let mut found: Vec<AppLink> = Vec::new();
   for url in links(&content).chain(embedded.iter().map(String::as_str)) {
      if let Some(link) = convert(url, &options)
         && !found.iter().any(|seen| seen.link == link.link)
      {
         found.push(link);
      }
   }
   found
}

fn open(link: &AppLink) -> Result<(), String> {
   open_app_url(&link.link).map_err(|err| format!("Couldn't open {}: {}", link.app, err.name()))?;
   toast("Opened link in native app");
   Ok(())
}

/// The app link for the link a link menu was opened on.
fn menu_link(payload: &str) -> Option<AppLink> {
   let url = Value::parse(payload)?.get("context")?.get("url")?.text()?;
   convert(url.trim(), &Options::load())
}

fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

/// Adds the rows on messages and links, for hosts that don't tell of clicked
/// links.
fn add_rows() -> Result<(), String> {
   let action = add_message_action(0, &MessageAction {
      row:         Choice {
         label:  "Open in app".to_owned(),
         icon:   None,
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   })?;
   ACTION.set(Some(action));
   let menus = Surface::Menus.name();
   let options = r#"{"target":"link"}"#;
   let link_menu = listen(0, menus, MenusKind::Rows.name(), options).and_then(|rows| {
      listen(1, menus, MenusKind::Pressed.name(), options).map(|pressed| vec![rows, pressed])
   });
   match link_menu {
      Ok(listeners) => LISTENERS.set(listeners),
      Err(err) => {
         write(
            Level::Info,
            &format!("no row on the link menu: {}", err.name()),
         )
      },
   }
   Ok(())
}

struct OpenInApp;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [apps, surfaces],
   description: "Opens Spotify, Steam, Epic Games, Tidal, Apple Music, VRChat (VRCX) and Telegram links in their apps when you click them, or with /openinapp. Where clicks can't be caught, Open in app in the message menu does it",
   version: "0.5.1",
   author: "Cindercord",
)]
impl Plugin for OpenInApp {
   async fn init() -> Result<(), String> {
      match listen(2, Surface::Menus.name(), MenusKind::OpenLink.name(), "null") {
         Ok(clicks) => LISTENERS.set(vec![clicks]),
         Err(err) => {
            write(
               Level::Info,
               &format!("clicked links open in the browser: {}", err.name()),
            );
            add_rows()?;
         },
      }
      let parameters = [Parameter {
         name:        LINK.to_owned(),
         description: "A Spotify, Steam, Epic Games, Tidal, Apple Music, VRChat or Telegram link"
            .to_owned(),
         kind:        ParameterKind::Text,
         required:    true,
      }];
      match declare(
         1,
         "openinapp",
         "Opens a music, game store, VRChat or Telegram link in its app",
         None,
         &parameters,
      ) {
         Ok(command) => COMMAND.set(Some(command)),
         Err(DeclareError::NotOnThisPlatform) => {},
         Err(DeclareError::Taken) => return Err("/openinapp is taken".to_owned()),
         Err(DeclareError::InvalidParameter(why)) => return Err(why),
      }
      Ok(())
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      !app_links(message).is_empty()
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      let found = app_links(message);
      let index = if found.len() > 1 {
         let options = found
            .iter()
            .map(|link| {
               Choice {
                  label:  format!("{}: {}", link.app, link.link),
                  icon:   None,
                  danger: false,
               }
            })
            .collect();
         let Some(index) = choose(Some("Which link?".to_owned()), None, options).await else {
            return;
         };
         index as usize
      } else {
         0
      };
      let Some(link) = found.get(index) else {
         toast("No link an app opens");
         return;
      };
      if let Err(err) = open(link) {
         toast(&err);
      }
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag == 2 {
         let url = Value::parse(&payload)?.get("url")?.text()?;
         let url = url.trim();
         let options = Options::load();
         if shortlink(url, &options) {
            return Some(r#"{"resolve":true}"#.to_owned());
         }
         let link = convert(url, &options)?;
         return Some(format!(r#"{{"url":{}}}"#, quote(&link.link)));
      }
      Some(match menu_link(&payload) {
         Some(link) => {
            format!(
               r#"[{{"id":"{OPEN_ROW}","label":{}}}]"#,
               quote(&format!("Open in {}", link.app))
            )
         },
         None => "[]".to_owned(),
      })
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let id = Value::parse(&payload)
         .and_then(|pressed| pressed.get("id"))
         .and_then(|id| id.text());
      if id.as_deref() != Some(OPEN_ROW) {
         return;
      }
      match menu_link(&payload) {
         Some(link) => {
            if let Err(err) = open(&link) {
               toast(&err);
            }
         },
         None => toast("No link an app opens"),
      }
   }

   async fn command_with(_tag: u32, arguments: Vec<Argument>, _place: Place) -> Outcome {
      let typed = arguments
         .iter()
         .find(|argument| argument.name == LINK)
         .and_then(|argument| {
            match &argument.value {
               CommandValue::Text(text) => Some(text.trim().to_owned()),
               _ => None,
            }
         })
         .unwrap_or_default();
      let typed = typed.trim_matches(['<', '>']);
      match convert(typed, &Options::load()) {
         Some(link) => {
            match open(&link) {
               Ok(()) => Outcome::None,
               Err(err) => Outcome::Reply(err),
            }
         },
         None => {
            Outcome::Reply(
               "That isn't a Spotify, Steam, Epic Games, Tidal, Apple Music, VRChat or Telegram \
                link, or its app is off in settings"
                  .to_owned(),
            )
         },
      }
   }
}
