//! Equicord's toolbox: a button in the channel header that opens its quick
//! menu. The menu has the same entries in the same order as Equicord's:
//! Themes (Enable QuickCSS, Edit QuickCSS, Manage Themes and a checkbox per
//! theme), Plugins (unless turned off: a search, then each plugin that is on
//! with its on/off, pick-one and slider settings and Open Settings), then the
//! quick actions other plugins add. Where the host can't open a menu under the
//! button, it is a dialog whose submenus open in place with a Back row.

mod log;

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   json::Value,
   plugins::open_settings,
   settings::{
      self,
      Kind,
      Spec,
      SwitchSpec,
   },
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Align,
      Button,
      ButtonStyle,
      Checkbox,
      Component,
      Input,
      InputStyle,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Slider,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      mount,
      open_button_menu,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   NoticesOp,
   PluginStoreOp,
   SettingsPagesOp,
   Slot,
   Surface,
   ToastKind,
   toast_args,
};

const TAG_INERT: u32 = 0;
const TAG_HEADER: u32 = 1;
const TAG_SEARCH: u32 = 3;
const TAG_CSS: u32 = 4;
/// Each page gets a fresh tag from here on, so the dismissal of a replaced
/// page is told apart from the one showing.
const TAG_PAGES: u32 = 500;
const PAGE_SPAN: u32 = 400;
/// Row `i` of the view showing is `TAG_ACTIONS + i`.
const TAG_ACTIONS: u32 = 10_000;
const TITLE: &str = "Equicord Toolbox";

/// Equicord's toolbox icon.
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 443 443"><path d="M221.5.6C99.2.6,0,99.7,0,222.1s99.2,221.5,221.5,221.5,221.5-99.2,221.5-221.5S343.8.6,221.5.6ZM221.5,363.3c-78.3,0-141.8-63.5-141.8-141.8s63.5-141.8,141.8-141.8,141.8,63.5,141.8,141.8-63.5,141.8-141.8,141.8Z"/><path d="M438.3,175C421,90.1,354.7,23.1,269.9,5.1,145-21.3,33.1,57.6,6.2,169.5c-3.4,14.1,4.6,28.5,18.4,33.1l2.7.9c24.7,8.2,51.8-4.7,60.4-29.3,19.4-55.6,72.5-95.4,134.9-95,44.3.3,84.1,21.2,109.9,53.7l-63.3,29.5c-7.9-7-17.5-12.5-28.5-15.7-35.6-10.3-73.8,7.7-88.5,41.7-17.2,39.8,3.3,85.4,43.9,99.4,37.9,13,79.7-6.9,93.5-44.5,2.6-7.2,4.1-14.5,4.4-21.8l66-30.8c1.8,8.2,2.9,16.6,3.2,25.2,1.2,34-9.6,65.5-28.5,90.5-17.8,23.6-10.5,57.4,15.7,71.1l1.3.7c10.4,5.5,23.3,3.4,31.4-5.2,46.8-49.9,70.8-121.4,55.2-198Z"/><path transform="translate(319.7 -16.5) rotate(65)" d="M172.8,152.7h0c17.7,0,32,14.3,32,32v148h-64v-148c0-17.7,14.3-32,32-32Z"/></svg>"#;

/// What a quick action of another plugin does.
#[derive(Clone, Copy)]
enum Quick {
   /// Presses the plugin's button setting `key`.
   Press(&'static str),
   /// Presses the button the plugin has in the app header.
   Header,
   /// A checkbox on the plugin's switch setting `key`.
   Switch(&'static str),
   /// A row that turns the plugin's switch setting `key` over, called this
   /// instead of its label while that is on.
   Flip(&'static str, &'static str),
}

type QuickActions = (&'static str, &'static str, &'static [(&'static str, Quick)]);

/// The quick actions Equicord's plugins add to the toolbox: the plugin here
/// (lowercase, letters and digits only), the one of Equicord's that adds them,
/// and each as `(label, what it does)`.
const QUICK: [QuickActions; 9] = [
   ("globalbadges", "BadgeAPI", &[(
      "Refetch Badges",
      Quick::Press("refetch"),
   )]),
   ("globalbadges", "GlobalBadges", &[(
      "Refetch Global Badges",
      Quick::Press("refetch"),
   )]),
   ("idleautorestart", "IdleAutoRestart", &[(
      "Enable Auto Idle Restart",
      Quick::Flip("isEnabled", "Disable Auto Idle Restart"),
   )]),
   ("savefavoritegifs", "SaveFavoriteGIFs", &[(
      "Save Favorite GIFs",
      Quick::Press("save"),
   )]),
   ("timezones", "Timezones", &[
      (
         "Set Database Timezone",
         Quick::Press("setDatabaseTimezone"),
      ),
      (
         "Refresh Database Timezones",
         Quick::Press("refreshDatabaseTimezones"),
      ),
   ]),
   ("voicechannellog", "VoiceChannelLog", &[(
      "Voice Channel Logs",
      Quick::Header,
   )]),
   ("messagelogger", "MessageLoggerEnhanced", &[(
      "Message Logger",
      Quick::Press("openLogs"),
   )]),
   ("profilesets", "ProfileSets", &[(
      "Open Profile Sets",
      Quick::Press("open"),
   )]),
   ("customrpc", "CustomRPC", &[(
      "Show Custom RPC",
      Quick::Switch("enablePresence"),
   )]),
];

/// The most plugins whose quick actions show in the menu itself. More of them
/// get a submenu each.
const QUICK_INLINE: usize = 5;

#[derive(Clone, PartialEq, Eq)]
enum View {
   Root,
   Themes,
   QuickCss,
   Plugins,
   Plugin(usize),
   /// The quick actions of the plugin with this name.
   Quick(String),
}

/// What a row of the view showing does.
#[derive(Clone)]
enum Action {
   Go(View),
   NotificationLog,
   ManagePlugins,
   QuickCssOn,
   SaveQuickCss,
   ManageThemes,
   Theme(usize),
   /// Switch setting `key` of plugin `plugin`.
   Switch {
      plugin: String,
      key:    String,
   },
   /// Turns switch setting `key` of plugin `plugin` to `on`.
   Flip {
      plugin: String,
      key:    String,
      on:     bool,
   },
   /// Option `choice` of pick setting `option` of plugin entry `entry`, as
   /// a checkbox where radio rows can't be drawn.
   Pick {
      entry:  usize,
      option: usize,
      choice: usize,
   },
   /// The radio rows of pick setting `option` of plugin entry `entry`.
   Radio {
      entry:  usize,
      option: usize,
   },
   /// The slider of setting `key` of plugin `plugin`.
   Slide {
      plugin: String,
      key:    String,
   },
   OpenSettings(String),
   Press {
      plugin: String,
      key:    String,
   },
   /// Presses the button of plugin `plugin` in the app header.
   PressHeader(String),
   /// Presses row `id` that plugin `plugin` brought.
   Row {
      plugin: String,
      id:     String,
   },
   /// The radio rows of plugin `plugin`, each with its id as its value.
   Rows(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
   Button,
   Check,
   Radio,
}

/// A row a plugin brought to the toolbox. One with `children` holds them in a
/// submenu.
struct Row {
   id:       String,
   label:    String,
   kind:     RowKind,
   on:       bool,
   children: Vec<Self>,
}

impl Row {
   fn all(list: Option<Value>) -> Vec<Self> {
      list
         .map(|list| list.items())
         .unwrap_or_default()
         .into_iter()
         .filter_map(|item| {
            Some(Self {
               id:       item.get("id")?.text()?,
               label:    item.get("label")?.text()?,
               kind:     match item.get("kind").and_then(|kind| kind.text()).as_deref() {
                  Some("check") => RowKind::Check,
                  Some("radio") => RowKind::Radio,
                  _ => RowKind::Button,
               },
               on:       item.get("checked").and_then(|on| on.boolean()) == Some(true),
               children: Self::all(item.get("children")),
            })
         })
         .collect()
   }
}

#[derive(Clone)]
enum OptionKind {
   Switch(bool),
   Select {
      choices: Vec<(String, String)>,
      chosen:  String,
   },
   Slider {
      min:   f64,
      max:   f64,
      step:  f64,
      value: f64,
   },
}

#[derive(Clone)]
struct PluginOption {
   key:     String,
   kind:    OptionKind,
   /// A change only counts from the next start on.
   restart: bool,
}

/// A plugin that is on, with the settings the menu shows.
#[derive(Clone)]
struct Entry {
   name:    String,
   /// The name as Equicord's menu shows it.
   shown:   String,
   options: Vec<PluginOption>,
}

#[derive(Clone)]
struct Theme {
   file: String,
   on:   bool,
}

struct Page {
   tag:      u32,
   root:     Node,
   body:     Node,
   _mounted: Mounted,
}

/// The menu under the button.
struct Menu {
   tag:      u32,
   _root:    Node,
   _mounted: Mounted,
}

#[derive(Default)]
struct State {
   menu:    Option<Menu>,
   header:  Option<Node>,
   mounted: Option<Mounted>,
   page:    Option<Page>,
   opened:  u32,
   view:    Option<View>,
   actions: Vec<Action>,
   /// The checkboxes of the view showing by action index, with their labels.
   checks:  Vec<(usize, Node, String)>,
   themes:  Vec<Theme>,
   /// `None` until the Plugins view first loads them for this page.
   entries: Option<Vec<Entry>>,
   search:  String,
   /// The plugin rows under the search box, rebuilt as it is typed in.
   list:    Option<(Node, Node)>,
   css:     String,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn json_string(value: &str) -> String {
   let mut out = String::with_capacity(value.len() + 2);
   out.push('"');
   for c in value.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn surface_error(err: UiError) -> String {
   match err {
      UiError::NotFoundInThisBuild | UiError::NotOnThisPlatform => {
         "this build doesn't have it".to_owned()
      },
      UiError::Refused => "the plugin store refused it".to_owned(),
      UiError::Invalid => "the plugin store didn't take it".to_owned(),
      UiError::WrongKind | UiError::Failed => "it didn't work, see the log".to_owned(),
   }
}

fn store(op: PluginStoreOp, args: &str) -> Result<Value, String> {
   let answer = call(Surface::PluginStore.name(), op.name(), args).map_err(surface_error)?;
   Value::parse(&answer).ok_or_else(|| "the plugin store gave an answer that isn't JSON".to_owned())
}

fn show_plugins() -> bool {
   !matches!(
      settings::get("showPluginMenu"),
      settings::Value::Switch(false)
   )
}

/// A setting key as Equicord's toolbox labels it: `showPluginMenu` is
/// "Show Plugin Menu".
fn label(key: &str) -> String {
   let mut out = String::with_capacity(key.len() + 4);
   let mut previous: Option<char> = None;
   for c in key.chars() {
      if c == '_' || c == '-' {
         out.push(' ');
         previous = Some(' ');
         continue;
      }
      if c.is_uppercase() && previous.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()) {
         out.push(' ');
      }
      if previous.is_none_or(|p| p == ' ') {
         out.extend(c.to_uppercase());
      } else {
         out.push(c);
      }
      previous = Some(c);
   }
   out
}

/// `name` lowercase, letters and digits only.
fn squash(name: &str) -> String {
   name
      .chars()
      .filter(char::is_ascii_alphanumeric)
      .map(|c| c.to_ascii_lowercase())
      .collect()
}

/// A plugin's name as Equicord writes it: the store's title for a translated
/// Equicord plugin, else its id in one word, `custom-rpc` as `CustomRPC`.
fn shown_name(item: &Value, name: &str) -> String {
   if let Some(title) = item
      .get("title")
      .and_then(|title| title.text())
      .filter(|title| !title.is_empty() && title != name)
   {
      return title;
   }
   name
      .split(['-', '_', ' '])
      .filter(|word| !word.is_empty())
      .map(|word| match word {
         "rpc" | "nsfw" | "url" | "api" | "css" => word.to_ascii_uppercase(),
         "urls" => "URLs".to_owned(),
         "dms" => "DMs".to_owned(),
         "dm" => "DM".to_owned(),
         _ => {
            let mut chars = word.chars();
            chars
               .next()
               .map(|first| first.to_uppercase().chain(chars).collect())
               .unwrap_or_default()
         },
      })
      .collect()
}

fn text(value: impl Into<String>, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      TAG_INERT,
      &Component::Text(Text {
         value: value.into(),
         style,
         color: None,
      }),
   )
}

fn column(tag: u32, gap: Space) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Column(Stack {
         gap,
         align: Align::Stretch,
         wrap: false,
      }),
   )
}

fn divider() -> Result<Node, UiError> {
   Node::create(TAG_INERT, &Component::Divider)
}

fn button_component(label: &str, style: ButtonStyle) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled: false,
   })
}

fn header_component(active: bool) -> Component {
   Component::Button(Button {
      label: TITLE.to_owned(),
      icon: Some(Icon::Svg(ICON.to_owned())),
      style: ButtonStyle::Icon,
      active,
      disabled: false,
   })
}

/// A view being built: its rows' actions and checkboxes.
#[derive(Default)]
struct Built {
   actions: Vec<Action>,
   checks:  Vec<(usize, Node, String)>,
   list:    Option<(Node, Node)>,
}

impl Built {
   fn tag(&mut self, action: Action) -> (u32, usize) {
      let index = self.actions.len();
      self.actions.push(action);
      (TAG_ACTIONS + u32::try_from(index).unwrap_or(0), index)
   }

   fn row(&mut self, parent: &Node, label: &str, action: Action) -> Result<(), UiError> {
      let (tag, _) = self.tag(action);
      parent.insert(&Node::create(tag, &button_component(label, ButtonStyle::Ghost))?, None);
      Ok(())
   }

   /// A row that opens a submenu.
   fn submenu(&mut self, parent: &Node, label: &str, view: View) -> Result<(), UiError> {
      self.row(parent, &format!("{label}  \u{203a}"), Action::Go(view))
   }

   fn check(&mut self, parent: &Node, label: &str, on: bool, action: Action) -> Result<(), UiError> {
      let (tag, index) = self.tag(action);
      let node = Node::create_checkbox(tag, &Checkbox {
         label:   label.to_owned(),
         checked: on,
      })?;
      parent.insert(&node, None);
      self.checks.push((index, node, label.to_owned()));
      Ok(())
   }

   fn back(&mut self, parent: &Node, to: View) -> Result<(), UiError> {
      self.row(parent, "\u{2039}  Back", Action::Go(to))
   }
}

/// The quick actions of a plugin that is on.
struct QuickGroup {
   /// The plugin's name here.
   plugin: String,
   shown:  String,
   rows:   QuickRows,
}

enum QuickRows {
   Known(&'static [(&'static str, Quick)]),
   Brought(Vec<Row>),
}

/// The rows plugins bring themselves, which a host before them has none of.
fn brought_groups() -> Vec<QuickGroup> {
   let Ok(answer) = call(
      Surface::PluginStore.name(),
      PluginStoreOp::Toolbox.name(),
      "{}",
   ) else {
      return Vec::new();
   };
   Value::parse(&answer)
      .map(|list| list.items())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|item| {
         let plugin = item.get("plugin")?.text()?;
         let rows = Row::all(item.get("items"));
         (!rows.is_empty()).then(|| {
            QuickGroup {
               shown: shown_name(&item, &plugin),
               plugin,
               rows: QuickRows::Brought(rows),
            }
         })
      })
      .collect()
}

fn quick_groups() -> Vec<QuickGroup> {
   let Ok(list) = store(PluginStoreOp::List, "{}") else {
      return Vec::new();
   };
   let mut groups = brought_groups();
   for item in list.items() {
      let Some(name) = item.get("name").and_then(|name| name.text()) else {
         continue;
      };
      if !item
         .get("enabled")
         .and_then(|on| on.boolean())
         .unwrap_or(false)
      {
         continue;
      }
      if groups
         .iter()
         .any(|group| group.plugin == name && matches!(group.rows, QuickRows::Brought(_)))
      {
         continue;
      }
      let squashed = squash(&name);
      for (_, shown, rows) in QUICK
         .iter()
         .filter(|(plugin, ..)| *plugin == squashed)
      {
         if *shown == "SaveFavoriteGIFs" && hides_row(&name) {
            continue;
         }
         groups.push(QuickGroup {
            plugin: name.clone(),
            shown: (*shown).to_owned(),
            rows: QuickRows::Known(rows),
         });
      }
   }
   groups.sort_by_key(|group| group.shown.to_lowercase());
   groups
}

/// Whether plugin `name` has a switch for its row here, and it is off.
fn hides_row(name: &str) -> bool {
   load_options(name).iter().any(|option| {
      option.key == "showToolboxButton" && matches!(option.kind, OptionKind::Switch(false))
   })
}

/// Whether switch setting `key` of plugin `name` is on.
fn switched_on(name: &str, key: &str) -> bool {
   load_options(name)
      .iter()
      .any(|option| option.key == key && matches!(option.kind, OptionKind::Switch(true)))
}

fn build_root(body: &Node, built: &mut Built) -> Result<(), UiError> {
   built.row(body, "Open Notification Log", Action::NotificationLog)?;
   built.submenu(body, "Themes", View::Themes)?;
   if show_plugins() {
      built.submenu(body, "Plugins", View::Plugins)?;
   }
   build_quick(body, built, false)
}

/// The other plugins' quick actions, each plugin's under its name, or in a
/// submenu when many have some. The submenus of a `menu` show beside it.
fn build_quick(body: &Node, built: &mut Built, menu: bool) -> Result<(), UiError> {
   let groups = quick_groups();
   if groups.len() <= QUICK_INLINE {
      for group in &groups {
         body.insert(&divider()?, None);
         build_quick_group(body, built, group, menu)?;
      }
      return Ok(());
   }
   body.insert(&divider()?, None);
   for group in &groups {
      if menu {
         let (tag, _) = built.tag(Action::OpenSettings(group.plugin.clone()));
         let held = submenu(tag, &group.shown)?;
         build_quick_group(&held, built, group, menu)?;
         body.insert(&held, None);
      } else {
         built.submenu(body, &group.shown, View::Quick(group.plugin.clone()))?;
      }
   }
   Ok(())
}

/// `rows` that `plugin` brought. A submenu of a `menu` shows beside it, one of
/// a page below its name.
fn build_rows(
   body: &Node,
   built: &mut Built,
   plugin: &str,
   rows: &[Row],
   menu: bool,
) -> Result<(), UiError> {
   let mut rest = rows;
   while let Some((row, after)) = rest.split_first() {
      let radios = rest
         .iter()
         .take_while(|row| row.kind == RowKind::Radio && row.children.is_empty())
         .count();
      if radios > 0 {
         let (group, after) = rest.split_at(radios);
         build_radio_rows(body, built, plugin, group)?;
         rest = after;
         continue;
      }
      rest = after;
      let press = Action::Row {
         plugin: plugin.to_owned(),
         id:     row.id.clone(),
      };
      if row.children.is_empty() {
         if row.kind == RowKind::Check {
            built.check(body, &row.label, row.on, press)?;
         } else {
            built.row(body, &row.label, press)?;
         }
      } else if menu {
         let held = submenu(TAG_INERT, &row.label)?;
         build_rows(&held, built, plugin, &row.children, menu)?;
         body.insert(&held, None);
      } else {
         body.insert(&text(row.label.clone(), TextStyle::Muted)?, None);
         build_rows(body, built, plugin, &row.children, menu)?;
      }
   }
   Ok(())
}

fn build_radio_rows(
   body: &Node,
   built: &mut Built,
   plugin: &str,
   rows: &[Row],
) -> Result<(), UiError> {
   let (tag, _) = built.tag(Action::Rows(plugin.to_owned()));
   let radio = Node::create_radio(tag, &Select {
      entries:  rows
         .iter()
         .map(|row| {
            SelectEntry {
               value: row.id.clone(),
               label: row.label.clone(),
            }
         })
         .collect(),
      selected: rows.iter().find(|row| row.on).map(|row| row.id.clone()),
   });
   if let Ok(radio) = radio {
      body.insert(&radio, None);
      return Ok(());
   }
   for row in rows {
      built.check(body, &row.label, row.on, Action::Row {
         plugin: plugin.to_owned(),
         id:     row.id.clone(),
      })?;
   }
   Ok(())
}

fn build_quick_group(
   body: &Node,
   built: &mut Built,
   group: &QuickGroup,
   menu: bool,
) -> Result<(), UiError> {
   body.insert(&text(group.shown.clone(), TextStyle::Muted)?, None);
   let rows = match &group.rows {
      QuickRows::Known(rows) => *rows,
      QuickRows::Brought(rows) => return build_rows(body, built, &group.plugin, rows, menu),
   };
   for (label, quick) in rows {
      let plugin = group.plugin.clone();
      match *quick {
         Quick::Press(key) => {
            built.row(body, label, Action::Press {
               plugin,
               key: key.to_owned(),
            })?;
         },
         Quick::Header => built.row(body, label, Action::PressHeader(plugin))?,
         Quick::Switch(key) => {
            let on = switched_on(&plugin, key);
            built.check(body, label, on, Action::Switch {
               plugin,
               key: key.to_owned(),
            })?;
         },
         Quick::Flip(key, while_on) => {
            let on = switched_on(&plugin, key);
            built.row(body, if on { while_on } else { label }, Action::Flip {
               plugin,
               key: key.to_owned(),
               on: !on,
            })?;
         },
      }
   }
   Ok(())
}

fn load_themes() -> Vec<Theme> {
   store(PluginStoreOp::Themes, "{}")
      .map(|list| {
         list
            .items()
            .into_iter()
            .filter_map(|item| {
               Some(Theme {
                  file: item.get("name")?.text()?,
                  on:   item
                     .get("enabled")
                     .and_then(|on| on.boolean())
                     .unwrap_or(false),
               })
            })
            .collect()
      })
      .unwrap_or_default()
}

fn build_themes(body: &Node, built: &mut Built) -> Result<Vec<Theme>, UiError> {
   built.back(body, View::Root)?;
   build_theme_rows(body, built)
}

fn build_theme_rows(body: &Node, built: &mut Built) -> Result<Vec<Theme>, UiError> {
   let css_on = store(PluginStoreOp::QuickCss, "{}")
      .ok()
      .and_then(|answer| answer.get("enabled")?.boolean())
      .unwrap_or(true);
   built.check(body, "Enable QuickCSS", css_on, Action::QuickCssOn)?;
   built.row(body, "Edit QuickCSS", Action::Go(View::QuickCss))?;
   built.row(body, "Manage Themes", Action::ManageThemes)?;
   let themes = load_themes();
   if !themes.is_empty() {
      body.insert(&divider()?, None);
   }
   for (index, theme) in themes.iter().enumerate() {
      built.check(body, &theme.file, theme.on, Action::Theme(index))?;
   }
   Ok(themes)
}

fn build_quick_css(body: &Node, built: &mut Built) -> Result<String, UiError> {
   built.back(body, View::Themes)?;
   let css = store(PluginStoreOp::QuickCss, "{}")
      .ok()
      .and_then(|answer| answer.get("css")?.text())
      .unwrap_or_default();
   body.insert(
      &Node::create(
         TAG_CSS,
         &Component::Input(Input {
            initial:     css.clone(),
            placeholder: "QuickCSS".to_owned(),
            style:       InputStyle::Plain,
            multiline:   true,
         }),
      )?,
      None,
   );
   let (tag, _) = built.tag(Action::SaveQuickCss);
   body.insert(
      &Node::create(tag, &button_component("Save", ButtonStyle::Primary))?,
      None,
   );
   Ok(css)
}

fn option_of(item: &Value) -> Option<PluginOption> {
   let key = item.get("key")?.text()?;
   let choices = || {
      item
         .get("options")
         .map(|options| {
            options
               .items()
               .into_iter()
               .filter_map(|choice| {
                  let value = choice.get("value")?.text()?;
                  let label = choice
                     .get("label")
                     .and_then(|label| label.text())
                     .filter(|label| !label.is_empty())
                     .unwrap_or_else(|| value.clone());
                  Some((value, label))
               })
               .collect::<Vec<_>>()
         })
         .unwrap_or_default()
   };
   let value = item.get("value");
   let kind = match item.get("kind")?.text()?.as_str() {
      "switch" => OptionKind::Switch(value?.boolean()?),
      "select" => OptionKind::Select {
         choices: choices(),
         chosen:  value.and_then(|value| value.text()).unwrap_or_default(),
      },
      "slider" => {
         let side = |key: &str| item.get(key)?.number();
         OptionKind::Slider {
            min:   side("min")?,
            max:   side("max")?,
            step:  side("step")?,
            value: value?.number()?,
         }
      },
      // Equicord's menu has no multi-pick settings, so they stay out.
      _ => return None,
   };
   if let OptionKind::Select { choices, .. } = &kind
      && choices.is_empty()
   {
      return None;
   }
   let restart = item
      .get("restart")
      .and_then(|restart| restart.boolean())
      .unwrap_or(false);
   Some(PluginOption { key, kind, restart })
}

fn load_options(name: &str) -> Vec<PluginOption> {
   store(
      PluginStoreOp::Options,
      &format!("{{\"plugin\":{}}}", json_string(name)),
   )
   .map(|list| list.items().iter().filter_map(option_of).collect())
   .unwrap_or_default()
}

/// The plugins that are on, past the APIs, with the settings the menu shows,
/// by name, as Equicord lists them.
fn load_entries() -> Result<Vec<Entry>, String> {
   let list = store(PluginStoreOp::List, "{}")?;
   let mut entries = Vec::new();
   for item in list.items() {
      let Some(name) = item.get("name").and_then(|name| name.text()) else {
         continue;
      };
      let on = item
         .get("enabled")
         .and_then(|on| on.boolean())
         .unwrap_or(false);
      let shown = shown_name(&item, &name);
      if !on || shown.ends_with("API") {
         continue;
      }
      let options = load_options(&name);
      if options.is_empty() {
         continue;
      }
      entries.push(Entry {
         name,
         shown,
         options,
      });
   }
   entries.sort_by_cached_key(|entry| entry.shown.to_lowercase());
   Ok(entries)
}

fn build_plugin_list(entries: &[Entry], query: &str, built: &mut Built) -> Result<Node, UiError> {
   let query = query.to_lowercase();
   let list = column(TAG_INERT, Space::None)?;
   let mut count = 0;
   for (index, entry) in entries.iter().enumerate() {
      if !entry.shown.to_lowercase().contains(&query) {
         continue;
      }
      count += 1;
      built.submenu(&list, &entry.shown, View::Plugin(index))?;
   }
   if count == 0 {
      list.insert(&text("No plugin matches that.", TextStyle::Muted)?, None);
   }
   Ok(list)
}

fn build_plugins(
   body: &Node,
   built: &mut Built,
   entries: &[Entry],
   query: &str,
) -> Result<(), UiError> {
   built.back(body, View::Root)?;
   body.insert(
      &Node::create(
         TAG_SEARCH,
         &Component::Input(Input {
            initial:     query.to_owned(),
            placeholder: "Search".to_owned(),
            style:       InputStyle::Search,
            multiline:   false,
         }),
      )?,
      None,
   );
   body.insert(&divider()?, None);
   let holder = column(TAG_INERT, Space::None)?;
   let list = build_plugin_list(entries, query, built)?;
   holder.insert(&list, None);
   body.insert(&holder, None);
   built.list = Some((holder, list));
   Ok(())
}

fn build_plugin(
   body: &Node,
   built: &mut Built,
   entry: &Entry,
   index: usize,
) -> Result<(), UiError> {
   built.back(body, View::Plugins)?;
   build_options(body, built, entry, index, false)
}

/// The settings of `entry`, which is plugin `index`. In a `menu` a pick-one
/// setting is a row that shows its choices.
fn build_options(
   body: &Node,
   built: &mut Built,
   entry: &Entry,
   index: usize,
   menu: bool,
) -> Result<(), UiError> {
   body.insert(&text(entry.shown.clone(), TextStyle::Label)?, None);
   for (slot, option) in entry.options.iter().enumerate() {
      match &option.kind {
         OptionKind::Switch(on) => {
            built.check(body, &label(&option.key), *on, Action::Switch {
               plugin: entry.name.clone(),
               key:    option.key.clone(),
            })?;
         },
         OptionKind::Select { choices, chosen } => {
            let held;
            let body = if menu {
               held = Node::create_context_menu(TAG_INERT)?;
               let name = button_component(&label(&option.key), ButtonStyle::Ghost);
               held.insert(&Node::create(TAG_INERT, &name)?, None);
               body.insert(&held, None);
               &held
            } else {
               body.insert(&text(label(&option.key), TextStyle::Muted)?, None);
               body
            };
            // Equicord's menu draws a pick-one setting as radio rows.
            let (tag, _) = built.tag(Action::Radio {
               entry:  index,
               option: slot,
            });
            let radio = Node::create_radio(tag, &Select {
               entries:  choices
                  .iter()
                  .map(|(value, name)| {
                     SelectEntry {
                        value: value.clone(),
                        label: name.clone(),
                     }
                  })
                  .collect(),
               // A saved value the plugin no longer offers chooses none.
               selected: choices
                  .iter()
                  .any(|(value, _)| value == chosen)
                  .then(|| chosen.clone()),
            });
            if let Ok(radio) = radio {
               body.insert(&radio, None);
               continue;
            }
            for (choice, (value, name)) in choices.iter().enumerate() {
               built.check(body, name, value == chosen, Action::Pick {
                  entry: index,
                  option: slot,
                  choice,
               })?;
            }
         },
         OptionKind::Slider {
            min,
            max,
            step,
            value,
         } => {
            let (tag, _) = built.tag(Action::Slide {
               plugin: entry.name.clone(),
               key:    option.key.clone(),
            });
            let slider = Node::create_slider(tag, &Slider {
               min:   *min as f32,
               max:   *max as f32,
               step:  *step as f32,
               value: *value as f32,
               marks: Vec::new(),
            });
            // Refused for a range that has none.
            if let Ok(slider) = slider {
               body.insert(&text(label(&option.key), TextStyle::Muted)?, None);
               body.insert(&slider, None);
            }
         },
      }
   }
   body.insert(&divider()?, None);
   built.row(
      body,
      "Open Settings",
      Action::OpenSettings(entry.name.clone()),
   )
}

/// Shows `view` in the open page.
fn show(view: View) -> Result<(), String> {
   if STATE.with_borrow(|state| state.page.is_none()) {
      return Ok(());
   }
   if matches!(view, View::Plugins | View::Plugin(_))
      && STATE.with_borrow(|state| state.entries.is_none())
   {
      let entries = load_entries()?;
      STATE.with_borrow_mut(|state| state.entries = Some(entries));
   }
   let (entries, query) = STATE.with_borrow(|state| {
      (
         state.entries.clone().unwrap_or_default(),
         state.search.clone(),
      )
   });
   let body = column(TAG_INERT, Space::Xs)?;
   let mut built = Built::default();
   let mut themes = None;
   let mut css = None;
   match view {
      View::Root => build_root(&body, &mut built)?,
      View::Themes => themes = Some(build_themes(&body, &mut built)?),
      View::QuickCss => css = Some(build_quick_css(&body, &mut built)?),
      View::Quick(ref plugin) => {
         built.back(&body, View::Root)?;
         if let Some(group) = quick_groups().iter().find(|group| group.plugin == *plugin) {
            build_quick_group(&body, &mut built, group, false)?;
         }
      },
      View::Plugins => build_plugins(&body, &mut built, &entries, &query)?,
      View::Plugin(index) => {
         let Some(entry) = entries.get(index) else {
            return show(View::Plugins);
         };
         build_plugin(&body, &mut built, entry, index)?;
      },
   }
   STATE.with_borrow_mut(|state| {
      let Some(page) = state.page.as_mut() else {
         return;
      };
      page.root.remove(&page.body);
      page.root.insert(&body, None);
      page.body = body;
      state.view = Some(view);
      state.actions = built.actions;
      state.checks = built.checks;
      state.list = built.list;
      if let Some(themes) = themes {
         state.themes = themes;
      }
      if let Some(css) = css {
         state.css = css;
      }
   });
   Ok(())
}

/// A row of the menu that shows others beside it, once they are put in it.
fn submenu(tag: u32, label: &str) -> Result<Node, UiError> {
   let menu = Node::create_context_menu(TAG_INERT)?;
   menu.insert(
      &Node::create(tag, &button_component(label, ButtonStyle::Ghost))?,
      None,
   );
   Ok(menu)
}

/// The plugins' part of the menu: a search, then each with its settings.
fn build_plugin_menus(built: &mut Built, entries: &[Entry]) -> Result<Node, UiError> {
   let (tag, _) = built.tag(Action::ManagePlugins);
   let plugins = submenu(tag, "Plugins")?;
   let search = Component::Input(Input {
      initial:     String::new(),
      placeholder: "Search".to_owned(),
      style:       InputStyle::Search,
      multiline:   false,
   });
   plugins.insert(&Node::create(TAG_INERT, &search)?, None);
   plugins.insert(&divider()?, None);
   for (index, entry) in entries.iter().enumerate() {
      let (tag, _) = built.tag(Action::OpenSettings(entry.name.clone()));
      let plugin = submenu(tag, &entry.shown)?;
      build_options(&plugin, built, entry, index, true)?;
      plugins.insert(&plugin, None);
   }
   Ok(plugins)
}

/// Opens Discord's own menu under the button.
fn open_menu() -> Result<(), String> {
   let entries = if show_plugins() {
      load_entries()?
   } else {
      Vec::new()
   };
   let tag = next_tag();
   let root = column(tag, Space::None)?;
   let mut built = Built::default();
   built.row(&root, "Open Notification Log", Action::NotificationLog)?;
   let (themes_tag, _) = built.tag(Action::ManageThemes);
   let menu = submenu(themes_tag, "Themes")?;
   let themes = build_theme_rows(&menu, &mut built)?;
   root.insert(&menu, None);
   if show_plugins() {
      root.insert(&build_plugin_menus(&mut built, &entries)?, None);
   }
   build_quick(&root, &mut built, true)?;
   let mounted = STATE.with_borrow(|state| {
      let button = state.mounted.as_ref().ok_or(UiError::Failed)?;
      open_button_menu(button, &root)
   })?;
   STATE.with_borrow_mut(|state| {
      state.menu = Some(Menu {
         tag,
         _root: root,
         _mounted: mounted,
      });
      state.actions = built.actions;
      state.checks = built.checks;
      state.themes = themes;
      state.entries = Some(entries);
      if let Some(header) = &state.header {
         let _ = header.update(&header_component(true));
      }
   });
   Ok(())
}

fn next_tag() -> u32 {
   STATE.with_borrow_mut(|state| {
      state.opened = (state.opened + 1) % PAGE_SPAN;
      TAG_PAGES + state.opened
   })
}

/// Opens the dialog, on `view`.
fn open_dialog(view: View) -> Result<(), String> {
   let tag = next_tag();
   let root = column(tag, Space::None)?;
   let body = column(TAG_INERT, Space::Xs)?;
   root.insert(&body, None);
   close();
   let mounted = open_page(TITLE, &root)?;
   STATE.with_borrow_mut(|state| {
      state.page = Some(Page {
         tag,
         root,
         body,
         _mounted: mounted,
      });
      state.entries = None;
      state.search.clear();
      if let Some(header) = &state.header {
         let _ = header.update(&header_component(true));
      }
   });
   show(view)
}

fn open() -> Result<(), String> {
   close();
   open_menu().or_else(|_| open_dialog(View::Root))
}

/// Closes the menu, as Equicord's does after a row that leaves it.
fn close() {
   let old = STATE.with_borrow_mut(|state| {
      state.actions.clear();
      state.checks.clear();
      state.list = None;
      state.view = None;
      if let Some(header) = &state.header {
         let _ = header.update(&header_component(false));
      }
      (state.page.take(), state.menu.take())
   });
   drop(old);
}

fn search(query: &str) {
   STATE.with_borrow_mut(|state| {
      query.clone_into(&mut state.search);
      if state.view != Some(View::Plugins) {
         return;
      }
      let Some((holder, old)) = state.list.take() else {
         return;
      };
      let entries = state.entries.clone().unwrap_or_default();
      // Only the plugin rows are rebuilt: the rows above keep their tags.
      let keep = state
         .actions
         .iter()
         .position(|action| matches!(action, Action::Go(View::Plugin(_))))
         .unwrap_or(state.actions.len());
      let mut built = Built {
         actions: state.actions[..keep].to_vec(),
         ..Built::default()
      };
      match build_plugin_list(&entries, query, &mut built) {
         Ok(list) => {
            holder.remove(&old);
            holder.insert(&list, None);
            state.actions = built.actions;
            state.list = Some((holder, list));
         },
         Err(_) => state.list = Some((holder, old)),
      }
   });
}

/// Sets the checkbox of action `index` in the view showing to `on`.
fn set_check(index: usize, on: bool) {
   STATE.with_borrow(|state| {
      if let Some((_, node, label)) = state.checks.iter().find(|(at, ..)| *at == index) {
         let _ = node.update_checkbox(&Checkbox {
            label:   label.clone(),
            checked: on,
         });
      }
   });
}

/// Tells that the setting just changed waits for a restart.
fn say_restart() {
   const TEXT: &str = "Restart to apply the change";
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(TEXT, ToastKind::Message),
   )
   .is_err()
   {
      toast(TEXT);
   }
}

fn set_switch(index: usize, plugin: &str, key: &str, on: bool) {
   let args = format!(
      "{{\"plugin\":{},\"settings\":{{{}:{on}}}}}",
      json_string(plugin),
      json_string(key)
   );
   if let Err(err) = store(PluginStoreOp::SetSettings, &args) {
      toast(&format!("Couldn't change {}: {err}", label(key)));
      set_check(index, !on);
      return;
   }
   let restart = STATE.with_borrow_mut(|state| {
      let option = state
         .entries
         .as_mut()?
         .iter_mut()
         .find(|entry| entry.name == plugin)?
         .options
         .iter_mut()
         .find(|option| option.key == key)?;
      option.kind = OptionKind::Switch(on);
      Some(option.restart)
   });
   if restart == Some(true) {
      say_restart();
   }
}

fn pick(entry: usize, option: usize, choice: usize) {
   let Some((name, key, value, restart)) = STATE.with_borrow(|state| {
      let entry = state.entries.as_ref()?.get(entry)?;
      let option = entry.options.get(option)?;
      let value = match &option.kind {
         OptionKind::Select { choices, .. } => json_string(&choices.get(choice)?.0),
         OptionKind::Switch(_) | OptionKind::Slider { .. } => return None,
      };
      Some((entry.name.clone(), option.key.clone(), value, option.restart))
   }) else {
      return;
   };
   let args = format!(
      "{{\"plugin\":{},\"settings\":{{{}:{value}}}}}",
      json_string(&name),
      json_string(&key)
   );
   if let Err(err) = store(PluginStoreOp::SetSettings, &args) {
      toast(&format!("Couldn't change {}: {err}", label(&key)));
   } else if restart {
      say_restart();
   }
   // Redrawn from what the plugin holds now, so a pick-one setting shows
   // one tick and a failed change shows the old one.
   let options = load_options(&name);
   STATE.with_borrow_mut(|state| {
      if let Some(held) = state
         .entries
         .as_mut()
         .and_then(|entries| entries.get_mut(entry))
      {
         held.options = options;
      }
   });
   if let Err(err) = show(View::Plugin(entry)) {
      toast(&format!("Couldn't redraw the toolbox: {err}"));
   }
}

/// Radio row `value` of the pick setting behind action `index` was picked.
fn radio(index: usize, value: &str) {
   let Some((entry, option, choice)) = STATE.with_borrow(|state| {
      let Some(Action::Radio { entry, option }) = state.actions.get(index) else {
         return None;
      };
      let held = state.entries.as_ref()?.get(*entry)?.options.get(*option)?;
      let OptionKind::Select { choices, .. } = &held.kind else {
         return None;
      };
      let choice = choices.iter().position(|(at, _)| at == value)?;
      Some((*entry, *option, choice))
   }) else {
      return;
   };
   pick(entry, option, choice);
}

/// The action index of theme `theme`'s checkbox in the Themes view.
fn theme_action(theme: usize) -> Option<usize> {
   STATE.with_borrow(|state| {
      state
         .actions
         .iter()
         .position(|action| matches!(action, Action::Theme(at) if *at == theme))
   })
}

fn flip_theme(index: usize, on: bool) {
   let Some(file) = STATE.with_borrow(|state| {
      state
         .themes
         .get(index)
         .map(|theme| theme.file.clone())
   }) else {
      return;
   };
   let args = format!("{{\"name\":{},\"enabled\":{on}}}", json_string(&file));
   if let Err(err) = store(PluginStoreOp::SetTheme, &args) {
      toast(&format!("Couldn't switch the theme: {err}"));
      if let Some(at) = theme_action(index) {
         set_check(at, !on);
      }
      return;
   }
   // Desktop shows one theme at a time: turning one on turns the others off.
   let others = STATE.with_borrow_mut(|state| {
      let mut others = Vec::new();
      for (at, theme) in state.themes.iter_mut().enumerate() {
         if at == index {
            theme.on = on;
         } else if on && theme.on {
            theme.on = false;
            others.push(at);
         }
      }
      others
   });
   for theme in others {
      if let Some(at) = theme_action(theme) {
         set_check(at, false);
      }
   }
}

fn quick_css_on(index: usize, on: bool) {
   if let Err(err) = store(
      PluginStoreOp::SetQuickCss,
      &format!("{{\"enabled\":{on}}}"),
   ) {
      toast(&format!("Couldn't change QuickCSS: {err}"));
      set_check(index, !on);
   }
}

fn slide(plugin: &str, key: &str, value: &str) {
   let Some(value) = value.parse::<f64>().ok().filter(|value| value.is_finite()) else {
      return;
   };
   let args = format!(
      "{{\"plugin\":{},\"settings\":{{{}:{value}}}}}",
      json_string(plugin),
      json_string(key)
   );
   if let Err(err) = store(PluginStoreOp::SetSettings, &args) {
      toast(&format!("Couldn't change {}: {err}", label(key)));
   }
}

fn save_quick_css() {
   let css = STATE.with_borrow(|state| state.css.clone());
   match store(
      PluginStoreOp::SetQuickCss,
      &format!("{{\"css\":{}}}", json_string(&css)),
   ) {
      Ok(_) => {
         toast("QuickCSS saved");
         if let Err(err) = show(View::Themes) {
            toast(&format!("Couldn't redraw the toolbox: {err}"));
         }
      },
      Err(err) => toast(&format!("Couldn't save QuickCSS: {err}")),
   }
}

/// Opens Cindercord's `tab` in Discord's settings. The menu closes first, so
/// the settings aren't left under it.
fn manage(tab: &str) {
   close();
   let on_tab = call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::Open.name(),
      &format!("{{\"tab\":{}}}", json_string(tab)),
   );
   if on_tab.is_err()
      && let Err(err) = open_settings()
   {
      toast(&format!("Couldn't open the {tab} tab: {err}"));
   }
}

fn open_plugin_settings(name: &str) {
   close();
   if let Err(err) = store(
      PluginStoreOp::OpenSettings,
      &format!("{{\"plugin\":{}}}", json_string(name)),
   ) {
      toast(&format!("Couldn't open {name}'s settings: {err}"));
   }
}

fn press(plugin: &str, by: &str, button: &str) {
   close();
   if let Err(err) = store(
      PluginStoreOp::Press,
      &format!(
         "{{\"plugin\":{},\"{by}\":{}}}",
         json_string(plugin),
         json_string(button)
      ),
   ) {
      toast(&format!("{plugin}: {err}"));
   }
}

/// Presses row `id` that `plugin` brought.
fn press_row(plugin: &str, id: &str) {
   let args = format!(
      "{{\"plugin\":{},\"id\":{}}}",
      json_string(plugin),
      json_string(id)
   );
   if let Err(err) = store(PluginStoreOp::PressToolbox, &args) {
      toast(&format!("{plugin}: {err}"));
   }
}

fn act(index: usize, on: Option<bool>) {
   let Some(action) = STATE.with_borrow(|state| state.actions.get(index).cloned()) else {
      return;
   };
   match (action, on) {
      (Action::Go(view), None) => {
         // The menu's one such row leaves it for a page of its own.
         let shown = if STATE.with_borrow(|state| state.page.is_none()) {
            open_dialog(view)
         } else {
            show(view)
         };
         if let Err(err) = shown {
            toast(&format!("Couldn't open that: {err}"));
         }
      },
      (Action::QuickCssOn, Some(on)) => quick_css_on(index, on),
      (Action::SaveQuickCss, None) => save_quick_css(),
      (Action::ManageThemes, None) => manage("themes"),
      (Action::ManagePlugins, None) => manage("plugins"),
      (Action::NotificationLog, None) => {
         close();
         log::open();
      },
      (Action::Theme(theme), Some(on)) => flip_theme(theme, on),
      (Action::Switch { plugin, key }, Some(on)) => set_switch(index, &plugin, &key, on),
      (
         Action::Pick {
            entry,
            option,
            choice,
         },
         Some(_),
      ) => pick(entry, option, choice),
      (Action::OpenSettings(name), None) => open_plugin_settings(&name),
      (Action::Press { plugin, key }, None) => press(&plugin, "key", &key),
      (Action::Row { plugin, id }, on) => {
         if on.is_none() {
            close();
         }
         press_row(&plugin, &id);
      },
      (Action::PressHeader(plugin), None) => press(&plugin, "slot", "header-actions"),
      (Action::Flip { plugin, key, on }, None) => {
         close();
         set_switch(index, &plugin, &key, on);
      },
      _ => {},
   }
}

fn define_settings() {
   settings::define(&[Spec {
      key:         "showPluginMenu".to_owned(),
      title:       "Show Plugin Menu".to_owned(),
      description: Some("Show the plugins menu in the toolbox".to_owned()),
      kind:        Kind::Switch(SwitchSpec {
         default: true,
         holds:   None,
      }),
   }]);
}

struct EquicordToolbox;

#[sunbird_sdk::plugin(
   grants: [surfaces, plugins],
   platform: "desktop",
   description: "Adds a button next to the inbox button in the channel header that houses Equicord quick actions",
   version: "1.4.0",
   min_sunbird: "2027.01.02.0130",
   author: "Cindercord",
)]
impl Plugin for EquicordToolbox {
   async fn init() -> Result<(), String> {
      define_settings();
      let button = Node::create(TAG_HEADER, &header_component(false))?;
      let mounted = mount(Slot::HeaderActions.name(), &button)?;
      STATE.with_borrow_mut(|state| {
         state.header = Some(button);
         state.mounted = Some(mounted);
      });
      Ok(())
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (log::TAG_LOG, Event::Dismissed) => log::close(),
         (log::TAG_CLEAR, Event::Press) => log::clear().await,
         (tag, Event::Press)
            if (log::TAG_FORGET..log::TAG_FORGET + log::FORGET_SPAN).contains(&tag) =>
         {
            log::forget(tag - log::TAG_FORGET);
         },
         (tag, Event::Dismissed) if (TAG_PAGES..TAG_PAGES + PAGE_SPAN).contains(&tag) => {
            let showing = STATE.with_borrow(|state| {
               state.page.as_ref().is_some_and(|page| page.tag == tag)
                  || state.menu.as_ref().is_some_and(|menu| menu.tag == tag)
            });
            if showing {
               close();
            }
         },
         (TAG_HEADER, Event::Press) => {
            // A second press closes it, as the header button toggles
            // Equicord's popout.
            if STATE.with_borrow(|state| state.page.is_some() || state.menu.is_some()) {
               close();
            } else if let Err(err) = open() {
               close();
               toast(&format!("Couldn't open the toolbox: {err}"));
            }
         },
         (TAG_SEARCH, Event::Input(query) | Event::Submit(query)) => search(&query),
         (TAG_CSS, Event::Input(css)) => STATE.with_borrow_mut(|state| state.css = css),
         (TAG_CSS, Event::Submit(css)) => {
            STATE.with_borrow_mut(|state| state.css = css);
            save_quick_css();
         },
         (tag, Event::Press) if tag >= TAG_ACTIONS => act((tag - TAG_ACTIONS) as usize, None),
         (tag, Event::Input(value)) if tag >= TAG_ACTIONS => {
            let index = (tag - TAG_ACTIONS) as usize;
            let brought = STATE.with_borrow(|state| {
               match state.actions.get(index) {
                  Some(Action::Rows(plugin)) => Some(plugin.clone()),
                  _ => None,
               }
            });
            if let Some(plugin) = brought {
               press_row(&plugin, &value);
               return;
            }
            let slid = STATE.with_borrow(|state| {
               match state.actions.get(index) {
                  Some(Action::Slide { plugin, key }) => Some((plugin.clone(), key.clone())),
                  _ => None,
               }
            });
            match slid {
               Some((plugin, key)) => slide(&plugin, &key, &value),
               None => radio(index, &value),
            }
         },
         (tag, Event::Toggled(on)) if tag >= TAG_ACTIONS => {
            act((tag - TAG_ACTIONS) as usize, Some(on));
         },
         _ => {},
      }
   }
}
