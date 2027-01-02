//! The palette's commands, its pages and what each row does.

use crate::{
   calc::Answer,
   data::{
      self,
      Channel,
      Person,
   },
   icons::Glyph,
   store::{
      Custom,
      Kind,
      Store,
   },
   sunbird::plugin::{
      plugins::all,
      ui::current_place,
   },
};

#[derive(Clone)]
pub enum Picture {
   Glyph(Glyph),
   Url(String),
}

impl From<Glyph> for Picture {
   fn from(glyph: Glyph) -> Self {
      Self::Glyph(glyph)
   }
}

#[derive(Clone)]
pub enum Page {
   Servers,
   Channels,
   Friends,
   Settings,
   Statuses,
   Plugins,
   SendDm,
   /// The form for a command of the user's, or a new one.
   Custom(Option<Custom>),
   Alias {
      command: String,
      title:   String,
   },
   Sum {
      heading:    String,
      expression: String,
      result:     String,
   },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shape {
   List,
   Form,
   Detail,
}

impl Page {
   pub const fn shape(&self) -> Shape {
      match self {
         Self::SendDm | Self::Custom(_) | Self::Alias { .. } => Shape::Form,
         Self::Sum { .. } => Shape::Detail,
         _ => Shape::List,
      }
   }

   pub const fn title(&self) -> &'static str {
      match self {
         Self::Servers => "Go to Server",
         Self::Channels => "Go to Channel",
         Self::Friends => "Open DM",
         Self::Settings => "Open Settings Page",
         Self::Statuses => "Set Status",
         Self::Plugins => "Manage Plugins",
         Self::SendDm => "Send DM",
         Self::Custom(None) => "Create Custom Command",
         Self::Custom(Some(_)) => "Edit Custom Command",
         Self::Alias { .. } => "Set Alias",
         Self::Sum { .. } => "Calculator",
      }
   }

   pub const fn glyph(&self) -> Glyph {
      match self {
         Self::Servers => Glyph::Server,
         Self::Channels => Glyph::Hash,
         Self::Friends => Glyph::User,
         Self::Settings => Glyph::Gear,
         Self::Statuses => Glyph::Circle,
         Self::Plugins => Glyph::Plug,
         Self::SendDm => Glyph::Send,
         Self::Custom(None) => Glyph::Plus,
         Self::Custom(Some(_)) | Self::Alias { .. } => Glyph::Pencil,
         Self::Sum { .. } => Glyph::Calculator,
      }
   }

   pub const fn placeholder(&self) -> &'static str {
      match self {
         Self::Servers => "Search servers...",
         Self::Channels => "Search channels...",
         Self::Friends => "Search friends...",
         Self::Settings => "Search settings pages...",
         Self::Statuses => "Search statuses...",
         Self::Plugins => "Search plugins...",
         _ => "",
      }
   }
}

/// What a row does.
#[derive(Clone)]
pub enum Act {
   Open(Page),
   Server(u64),
   Channel(u64),
   Dm(u64),
   Route(usize),
   Mute,
   Deafen,
   Status(usize),
   Home,
   Theme,
   QuickCss,
   Restart,
   TogglePlugin(String),
   PluginSettings(String),
   Run(Custom),
   Delete(String),
   Copy(String, &'static str),
   Pin(String),
   Record(String),
}

#[derive(Clone)]
pub struct Action {
   pub label: String,
   pub icon:  Option<Picture>,
   pub act:   Act,
   /// Leaves the palette open.
   pub keep:  bool,
}

impl Action {
   pub fn new(label: impl Into<String>, icon: Option<Glyph>, act: Act) -> Self {
      Self {
         label: label.into(),
         icon: icon.map(Picture::Glyph),
         keep: matches!(
            act,
            Act::Open(_) | Act::Delete(_) | Act::Pin(_) | Act::Record(_) | Act::TogglePlugin(_)
         ),
         act,
      }
   }
}

/// What a row says at its end.
#[derive(Clone, PartialEq, Eq)]
pub enum Tail {
   None,
   Calculator,
   /// A command's alias and hotkey.
   Command(Option<String>, Option<Vec<String>>),
}

#[derive(Clone)]
pub struct Row {
   pub label:   String,
   pub detail:  Option<String>,
   pub icon:    Picture,
   pub actions: Vec<Action>,
   pub tail:    Tail,
   /// The command it stands for.
   pub command: Option<String>,
   words:       &'static [&'static str],
}

impl Row {
   fn item(label: String, detail: Option<String>, icon: Picture, actions: Vec<Action>) -> Self {
      Self {
         label,
         detail,
         icon,
         actions,
         tail: Tail::None,
         command: None,
         words: &[],
      }
   }

   pub fn score(&self, query: &str) -> f64 {
      let fuzzy = crate::rank::fuzzy;
      let mut score = fuzzy(query, &self.label);
      for word in self.words {
         score = score.max(fuzzy(query, word) * 0.7);
      }
      if let Some(detail) = &self.detail {
         score = score.max(fuzzy(query, detail) * 0.5);
      }
      score
   }
}

pub struct Command {
   pub id:       String,
   pub title:    String,
   pub subtitle: Option<String>,
   pub section:  &'static str,
   pub keywords: &'static [&'static str],
   icon:         Glyph,
   actions:      Vec<Action>,
}

impl Command {
   fn page(
      id: &str,
      title: &str,
      section: &'static str,
      keywords: &'static [&'static str],
      page: Page,
   ) -> Self {
      let icon = page.glyph();
      Self {
         id: id.to_owned(),
         title: title.to_owned(),
         subtitle: None,
         section,
         keywords,
         icon,
         actions: vec![Action::new("Open Command", Some(icon), Act::Open(page))],
      }
   }

   fn run(
      id: &str,
      title: &str,
      section: &'static str,
      keywords: &'static [&'static str],
      icon: Glyph,
      act: Act,
   ) -> Self {
      Self {
         id: id.to_owned(),
         title: title.to_owned(),
         subtitle: None,
         section,
         keywords,
         icon,
         actions: vec![Action::new(title, None, act)],
      }
   }

   fn custom(custom: &Custom) -> Self {
      let (_, subtitle, icon) = KINDS
         .into_iter()
         .find(|(kind, ..)| *kind == custom.kind)
         .unwrap_or(KINDS[0]);
      Self {
         id: format!("custom.{}", custom.id),
         title: custom.name.clone(),
         subtitle: Some(subtitle.to_owned()),
         section: "Custom",
         keywords: &[],
         icon,
         actions: vec![
            Action::new("Run Command", Some(Glyph::Bolt), Act::Run(custom.clone())),
            Action::new(
               "Edit Command",
               Some(Glyph::Pencil),
               Act::Open(Page::Custom(Some(custom.clone()))),
            ),
            Action::new(
               "Delete Command",
               Some(Glyph::Trash),
               Act::Delete(custom.id.clone()),
            ),
         ],
      }
   }

   /// What its first action does.
   pub fn act(&self) -> Option<&Act> {
      self.actions.first().map(|action| &action.act)
   }

   pub fn row(self, store: &Store) -> Row {
      Row {
         tail:    Tail::Command(
            store.aliases.get(&self.id).cloned(),
            store.hotkeys.get(&self.id).cloned(),
         ),
         label:   self.title,
         detail:  self.subtitle,
         icon:    self.icon.into(),
         actions: self.actions,
         command: Some(self.id),
         words:   &[],
      }
   }
}

pub const KINDS: [(Kind, &str, Glyph); 3] = [
   (Kind::Url, "Open URL", Glyph::Link),
   (Kind::Settings, "Open Settings Page", Glyph::Gear),
   (Kind::Message, "Insert Text in Chat", Glyph::Text),
];

/// A settings page the host can open.
pub struct Route {
   pub route: &'static str,
   pub label: &'static str,
   /// The tab of Cindercord's settings it is, or `None` for a page of
   /// Discord's own.
   pub tab:   Option<&'static str>,
   words:     &'static [&'static str],
}

const fn discord(
   route: &'static str,
   label: &'static str,
   words: &'static [&'static str],
) -> Route {
   Route {
      route,
      label,
      tab: None,
      words,
   }
}

/// Discord's own pages, then the ones the client mod adds.
pub const ROUTES: [Route; 20] = [
   discord("my_account", "My Account", &["account", "profile"]),
   discord("profiles", "Profiles", &["profile", "avatar", "bio"]),
   discord("data_and_privacy", "Data & Privacy", &["privacy", "safety"]),
   discord("devices", "Devices", &["sessions"]),
   discord("connections", "Connections", &["integrations"]),
   discord("appearance", "Appearance", &["theme", "dark", "light"]),
   discord("accessibility", "Accessibility", &[]),
   discord("voice_and_video", "Voice & Video", &[
      "audio", "mic", "camera",
   ]),
   discord("chat", "Chat", &["messages"]),
   discord("text_and_images", "Text & Images", &["text", "images"]),
   discord("notifications", "Notifications", &[]),
   discord("keybinds", "Keybinds", &["shortcuts"]),
   discord("authorized_apps", "Authorized Apps", &["oauth", "apps"]),
   discord("family_center", "Family Center", &["family", "safety"]),
   discord("advanced", "Advanced", &["developer"]),
   Route {
      route: "equicord_main",
      label: "Equicord",
      tab:   Some("settings"),
      words: &["vencord"],
   },
   Route {
      route: "equicord_plugins",
      label: "Equicord Plugins",
      tab:   Some("plugins"),
      words: &["plugins"],
   },
   Route {
      route: "equicord_themes",
      label: "Equicord Themes",
      tab:   Some("themes"),
      words: &["themes", "css"],
   },
   Route {
      route: "equicord_updater",
      label: "Equicord Updater",
      tab:   Some("updater"),
      words: &["update"],
   },
   Route {
      route: "equicord_changelog",
      label: "Equicord Changelog",
      tab:   Some("changelog"),
      words: &["changelog", "news"],
   },
];

const MAIN: usize = 15;
const UPDATER: usize = 18;
const CHANGELOG: usize = 19;

pub const STATUSES: [(&str, &str); 4] = [
   ("online", "Online"),
   ("idle", "Idle"),
   ("dnd", "Do Not Disturb"),
   ("invisible", "Invisible"),
];

/// Discord's themes in the order Toggle Theme goes through them, by the name
/// the host has for each.
pub const THEMES: [(&str, &str); 4] = [
   ("light", "Light"),
   ("darker", "Ash"),
   ("dark", "Dark"),
   ("midnight", "Onyx"),
];

/// Every command that can run now, in the order of the original's sections.
pub fn commands(store: &Store) -> Vec<Command> {
   const NAVIGATION: &str = "Navigation";
   const DISCORD: &str = "Discord";
   const EQUICORD: &str = "Equicord";
   let mut all = vec![
      Command::run(
         "navigation.home",
         "Go Home",
         NAVIGATION,
         &["friends", "dms", "home"],
         Glyph::Home,
         Act::Home,
      ),
      Command::page(
         "navigation.server",
         "Go to Server",
         NAVIGATION,
         &["guild", "server", "jump"],
         Page::Servers,
      ),
   ];
   if current_place().guild.is_some() {
      all.push(Command::page(
         "navigation.channel",
         "Go to Channel",
         NAVIGATION,
         &["channel", "jump"],
         Page::Channels,
      ));
   }
   all.extend([
      Command::page(
         "navigation.dm",
         "Open DM",
         NAVIGATION,
         &["dm", "message", "friend"],
         Page::Friends,
      ),
      Command::page(
         "navigation.settings",
         "Open Settings Page",
         NAVIGATION,
         &["settings", "preferences", "options"],
         Page::Settings,
      ),
      Command::run(
         "discord.toggleMute",
         "Toggle Mute",
         DISCORD,
         &["mute", "microphone", "voice"],
         Glyph::Mic,
         Act::Mute,
      ),
      Command::run(
         "discord.toggleDeafen",
         "Toggle Deafen",
         DISCORD,
         &["deafen", "audio", "voice"],
         Glyph::Headphones,
         Act::Deafen,
      ),
      Command::page(
         "discord.setStatus",
         "Set Status",
         DISCORD,
         &["status", "online", "idle", "dnd", "invisible", "presence"],
         Page::Statuses,
      ),
      Command::run(
         "discord.toggleTheme",
         "Toggle Theme",
         DISCORD,
         &["theme", "light", "ash", "dark", "onyx", "appearance"],
         Glyph::Moon,
         Act::Theme,
      ),
      Command::page(
         "plugins.manage",
         "Manage Plugins",
         "Plugins",
         &["plugins", "enable", "disable", "toggle"],
         Page::Plugins,
      ),
      Command::run(
         "equicord.settings",
         "Open Equicord Settings",
         EQUICORD,
         &["equicord", "vencord", "settings"],
         Glyph::Gear,
         Act::Route(MAIN),
      ),
      Command::run(
         "equicord.quickCss",
         "Open QuickCSS",
         EQUICORD,
         &["css", "quickcss", "editor", "style"],
         Glyph::Paint,
         Act::QuickCss,
      ),
      Command::run(
         "equicord.updater",
         "Open Updater",
         EQUICORD,
         &["update", "updater", "version"],
         Glyph::Bolt,
         Act::Route(UPDATER),
      ),
      Command::run(
         "equicord.changelog",
         "Open Changelog",
         EQUICORD,
         &["changelog", "news", "whats new"],
         Glyph::Bolt,
         Act::Route(CHANGELOG),
      ),
      Command::run(
         "equicord.restart",
         "Restart Discord",
         EQUICORD,
         &["restart", "reload", "refresh"],
         Glyph::Restart,
         Act::Restart,
      ),
      Command::page(
         "messaging.sendDm",
         "Send DM",
         "Messaging",
         &["dm", "message", "send", "direct message"],
         Page::SendDm,
      ),
      Command::page(
         "custom.create",
         "Create Custom Command",
         "Custom",
         &["custom", "create", "new", "command"],
         Page::Custom(None),
      ),
   ]);
   all.extend(store.custom.iter().map(Command::custom));
   all
}

pub fn sum_row(query: &str, answer: Answer) -> Row {
   let expression = query.trim().to_owned();
   let copy = Action::new(
      "Copy Answer",
      Some(Glyph::Copy),
      Act::Copy(answer.plain.clone(), "Answer copied to clipboard."),
   );
   let details = Action::new(
      "Open Details",
      Some(Glyph::Calculator),
      Act::Open(Page::Sum {
         heading:    answer.formatted.clone(),
         expression: expression.clone(),
         result:     answer.plain,
      }),
   );
   Row {
      tail: Tail::Calculator,
      ..Row::item(
         answer.formatted,
         Some(format!("{expression} =")),
         Glyph::Calculator.into(),
         vec![copy, details],
      )
   }
}

/// The actions of a detail page.
pub fn page_actions(page: &Page) -> Vec<Action> {
   let Page::Sum {
      expression, result, ..
   } = page
   else {
      return Vec::new();
   };
   vec![
      Action::new(
         "Copy Answer",
         Some(Glyph::Copy),
         Act::Copy(result.clone(), "Answer copied to clipboard."),
      ),
      Action::new(
         "Copy Expression",
         Some(Glyph::Copy),
         Act::Copy(
            format!("{expression} = {result}"),
            "Calculation copied to clipboard.",
         ),
      ),
   ]
}

/// The rows of a list page.
pub async fn rows(page: &Page) -> Vec<Row> {
   match page {
      Page::Servers => {
         data::servers()
            .await
            .into_iter()
            .map(|server| {
               Row::item(
                  server.name,
                  None,
                  server
                     .picture
                     .map_or(Picture::Glyph(Glyph::Server), Picture::Url),
                  vec![Action::new("Open Server", None, Act::Server(server.id))],
               )
            })
            .collect()
      },
      Page::Channels => {
         let Some(guild) = current_place().guild else {
            return Vec::new();
         };
         data::channels(guild)
            .await
            .into_iter()
            .map(|Channel { id, name }| {
               Row::item(format!("#{name}"), None, Glyph::Hash.into(), vec![
                  Action::new("Open Channel", None, Act::Channel(id)),
               ])
            })
            .collect()
      },
      Page::Friends => {
         data::friends()
            .await
            .into_iter()
            .map(
               |Person {
                   id,
                   name,
                   username,
                   picture,
                }| {
                  Row::item(name, Some(username), Picture::Url(picture), vec![
                     Action::new("Open DM", None, Act::Dm(id)),
                  ])
               },
            )
            .collect()
      },
      Page::Settings => {
         ROUTES
            .iter()
            .enumerate()
            .map(|(index, route)| {
               Row {
                  words: route.words,
                  ..Row::item(route.label.to_owned(), None, Glyph::Compass.into(), vec![
                     Action::new("Open Settings Page", None, Act::Route(index)),
                  ])
               }
            })
            .collect()
      },
      Page::Statuses => {
         let current = data::status().await;
         STATUSES
            .iter()
            .enumerate()
            .map(|(index, (value, label))| {
               Row::item(
                  (*label).to_owned(),
                  (current.as_deref() == Some(value)).then(|| "Current".to_owned()),
                  Glyph::Circle.into(),
                  vec![Action::new(
                     format!("Set {label}"),
                     None,
                     Act::Status(index),
                  )],
               )
            })
            .collect()
      },
      Page::Plugins => {
         let mut plugins = all()
            .into_iter()
            .filter(|plugin| plugin.supported)
            .map(|plugin| {
               let shown = plugin.display_name.unwrap_or_else(|| plugin.name.clone());
               (shown, plugin.name, plugin.enabled)
            })
            .collect::<Vec<_>>();
         plugins.sort_by_key(|(shown, ..)| shown.to_lowercase());
         plugins
            .into_iter()
            .map(|(shown, name, enabled)| {
               let (state, toggle) = if enabled {
                  ("Enabled", "Disable Plugin")
               } else {
                  ("Disabled", "Enable Plugin")
               };
               Row::item(shown, Some(state.to_owned()), Glyph::Plug.into(), vec![
                  Action::new(toggle, None, Act::TogglePlugin(name.clone())),
                  Action::new(
                     "Open Plugin Settings",
                     Some(Glyph::Gear),
                     Act::PluginSettings(name),
                  ),
               ])
            })
            .collect()
      },
      _ => Vec::new(),
   }
}
