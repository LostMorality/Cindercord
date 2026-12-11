//! A toolbox button in the channel header. It opens a page with the themes
//! (a switch each, and a way to the Themes settings) and, unless turned off,
//! a searchable list of the plugins that are on with their on/off settings as
//! checkboxes and a button to each plugin's settings, through the
//! `plugin-store` surface.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   json::{
      Kind as JsonKind,
      Value,
   },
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
      Space,
      Stack,
      Text,
      TextStyle,
      Toggle,
      UiError,
      mount,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   SettingsPagesOp,
   Slot,
   Surface,
};

const TAG_INERT: u32 = 0;
const TAG_HEADER: u32 = 1;
/// Each page gets a fresh tag from here on, so the dismissal of a replaced
/// page is told apart from the one showing.
const TAG_PAGES: u32 = 500;
const PAGE_SPAN: u32 = 400;
const TAG_SEARCH: u32 = 3;
const TAG_MANAGE_THEMES: u32 = 4;
const TAG_THEME: u32 = 1000;
const TAG_PLUGIN_SETTINGS: u32 = 3000;
/// Checkbox `j` of plugin `i` is `TAG_OPTION + i * OPTIONS + j`.
const TAG_OPTION: u32 = 10_000;
const OPTIONS: u32 = 100;

/// A theme on the page.
struct Theme {
   file:   String,
   on:     bool,
   toggle: Node,
}

/// A plugin that is on, with its on/off settings.
struct Entry {
   name:    String,
   title:   String,
   options: Vec<(String, bool)>,
}

#[derive(Default)]
struct State {
   header:  Option<(Node, Mounted)>,
   page:    Option<(u32, Node, Mounted)>,
   opened:  u32,
   themes:  Vec<Theme>,
   entries: Vec<Entry>,
   /// The plugin list under the search box, rebuilt as it is typed in.
   list:    Option<Node>,
   section: Option<Node>,
   checks:  Vec<(u32, Node)>,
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
         "this build has no plugin store".to_owned()
      },
      UiError::Refused => "the plugin store refused it".to_owned(),
      UiError::Invalid => "the plugin store didn't take it".to_owned(),
      UiError::WrongKind | UiError::Failed => "it didn't work, see the log".to_owned(),
   }
}

fn store(op: &str, args: &str) -> Result<Value, String> {
   let answer = call(Surface::PluginStore.name(), op, args).map_err(surface_error)?;
   Value::parse(&answer).ok_or_else(|| "the plugin store gave an answer that isn't JSON".to_owned())
}

fn show_plugins() -> bool {
   !matches!(
      settings::get("showPluginMenu"),
      settings::Value::Switch(false)
   )
}

/// `camelCase` and `snake_case` keys as words: `showPluginMenu` is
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

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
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

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn toggle(on: bool) -> Component {
   Component::Toggle(Toggle {
      label: String::new(),
      on,
   })
}

fn load_entries() -> Result<Vec<Entry>, String> {
   let list = store("list", "{}")?;
   let mut entries = Vec::new();
   for item in list.items() {
      let flag = |key: &str| {
         item
            .get(key)
            .and_then(|value| value.boolean())
            .unwrap_or(false)
      };
      let Some(name) = item.get("name").and_then(|name| name.text()) else {
         continue;
      };
      if !flag("enabled") || !flag("has_settings") || name.ends_with("API") || name.ends_with("Api")
      {
         continue;
      }
      let title = item
         .get("title")
         .and_then(|title| title.text())
         .filter(|title| !title.is_empty())
         .unwrap_or_else(|| name.clone());
      let Ok(values) = store(
         "get-settings",
         &format!("{{\"plugin\":{}}}", json_string(&name)),
      ) else {
         continue;
      };
      let options = values
         .entries()
         .into_iter()
         .filter(|(_, value)| value.kind() == JsonKind::Boolean)
         .filter_map(|(key, value)| Some((key, value.boolean()?)))
         .take(OPTIONS as usize)
         .collect::<Vec<_>>();
      if options.is_empty() {
         continue;
      }
      entries.push(Entry {
         name,
         title,
         options,
      });
   }
   entries.sort_by_key(|entry| entry.title.to_lowercase());
   Ok(entries)
}

/// The plugin cards for `query`, and their checkboxes by tag.
fn plugin_list(entries: &[Entry], query: &str) -> Result<(Node, Vec<(u32, Node)>), UiError> {
   let query = query.trim().to_lowercase();
   let list = Node::create(
      TAG_INERT,
      &Component::Column(stack(Space::Md, Align::Stretch)),
   )?;
   let mut checks = Vec::new();
   let mut shown = 0;
   for (index, entry) in entries.iter().enumerate() {
      if !query.is_empty()
         && !entry.title.to_lowercase().contains(&query)
         && !entry.name.to_lowercase().contains(&query)
      {
         continue;
      }
      shown += 1;
      let index = u32::try_from(index).unwrap_or(0);
      let card = Node::create(
         TAG_INERT,
         &Component::Column(stack(Space::Xs, Align::Stretch)),
      )?;
      let head = Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))?;
      head.insert(&text(entry.title.clone(), TextStyle::Label)?, None);
      head.insert(
         &button(
            TAG_PLUGIN_SETTINGS + index,
            "Open Settings",
            ButtonStyle::Ghost,
         )?,
         None,
      );
      card.insert(&head, None);
      let boxes = Node::create(
         TAG_INERT,
         &Component::Row(Stack {
            gap:   Space::Md,
            align: Align::Center,
            wrap:  true,
         }),
      )?;
      for (slot, (key, on)) in entry.options.iter().enumerate() {
         let tag = TAG_OPTION + index * OPTIONS + u32::try_from(slot).unwrap_or(0);
         let check = Node::create_checkbox(tag, &Checkbox {
            label:   label(key),
            checked: *on,
         })?;
         boxes.insert(&check, None);
         checks.push((tag, check));
      }
      card.insert(&boxes, None);
      list.insert(&card, None);
   }
   if shown == 0 {
      list.insert(
         &text(
            if query.is_empty() {
               "No plugin that is on has on/off settings."
            } else {
               "No plugin matches that."
            },
            TextStyle::Muted,
         )?,
         None,
      );
   }
   Ok((list, checks))
}

fn open() -> Result<(), String> {
   let tag = STATE.with_borrow_mut(|state| {
      state.opened = (state.opened + 1) % PAGE_SPAN;
      TAG_PAGES + state.opened
   });
   let root = Node::create(tag, &Component::Column(stack(Space::Md, Align::Stretch)))?;

   root.insert(&text("Themes", TextStyle::Heading)?, None);
   let mut themes = Vec::new();
   match store("themes", "{}") {
      Ok(list) => {
         for (index, item) in list.items().into_iter().enumerate() {
            let Some(file) = item.get("name").and_then(|name| name.text()) else {
               continue;
            };
            let title = item
               .get("title")
               .and_then(|title| title.text())
               .filter(|title| !title.is_empty())
               .unwrap_or_else(|| file.clone());
            let on = item
               .get("enabled")
               .and_then(|on| on.boolean())
               .unwrap_or(false);
            let row = Node::create(TAG_INERT, &Component::Row(stack(Space::Md, Align::Center)))?;
            let switch = Node::create(TAG_THEME + u32::try_from(index).unwrap_or(0), &toggle(on))?;
            row.insert(&switch, None);
            row.insert(&text(title, TextStyle::Body)?, None);
            root.insert(&row, None);
            themes.push(Theme {
               file,
               on,
               toggle: switch,
            });
         }
         if themes.is_empty() {
            root.insert(&text("No themes installed.", TextStyle::Muted)?, None);
         }
      },
      Err(err) => {
         root.insert(
            &text(format!("Couldn't list themes: {err}"), TextStyle::Muted)?,
            None,
         )
      },
   }
   root.insert(
      &button(TAG_MANAGE_THEMES, "Manage Themes", ButtonStyle::Secondary)?,
      None,
   );

   let mut entries = Vec::new();
   let mut section = None;
   let mut list = None;
   let mut checks = Vec::new();
   if show_plugins() {
      root.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
      root.insert(&text("Plugins", TextStyle::Heading)?, None);
      root.insert(
         &Node::create(
            TAG_SEARCH,
            &Component::Input(Input {
               initial:     String::new(),
               placeholder: "Search plugins".to_owned(),
               style:       InputStyle::Search,
               multiline:   false,
            }),
         )?,
         None,
      );
      entries = load_entries()?;
      let holder = Node::create(
         TAG_INERT,
         &Component::Column(stack(Space::None, Align::Stretch)),
      )?;
      let (cards, boxes) = plugin_list(&entries, "")?;
      holder.insert(&cards, None);
      root.insert(&holder, None);
      section = Some(holder);
      list = Some(cards);
      checks = boxes;
   }

   let old = STATE.with_borrow_mut(|state| state.page.take());
   drop(old);
   let mounted = open_page("Equicord Toolbox", &root)?;
   STATE.with_borrow_mut(|state| {
      state.page = Some((tag, root, mounted));
      state.themes = themes;
      state.entries = entries;
      state.section = section;
      state.list = list;
      state.checks = checks;
   });
   Ok(())
}

fn search(query: &str) {
   STATE.with_borrow_mut(|state| {
      let (Some(section), Some(old)) = (state.section.as_ref(), state.list.as_ref()) else {
         return;
      };
      let Ok((cards, boxes)) = plugin_list(&state.entries, query) else {
         return;
      };
      section.remove(old);
      section.insert(&cards, None);
      state.list = Some(cards);
      state.checks = boxes;
   });
}

fn flip_theme(index: usize, on: bool) {
   let Some((file, was)) = STATE.with_borrow(|state| {
      state
         .themes
         .get(index)
         .map(|theme| (theme.file.clone(), theme.on))
   }) else {
      return;
   };
   if was == on {
      return;
   }
   let args = format!("{{\"name\":{},\"enabled\":{on}}}", json_string(&file));
   let result = store("set-theme", &args);
   if let Err(err) = &result {
      toast(&format!("Couldn't switch the theme: {err}"));
   }
   let worked = result.is_ok();
   STATE.with_borrow_mut(|state| {
      // Turning one theme on replaces the one showing.
      for (other, theme) in state.themes.iter_mut().enumerate() {
         let now = if other == index {
            if worked { on } else { was }
         } else if worked && on {
            false
         } else {
            theme.on
         };
         if now != theme.on || other == index {
            theme.on = now;
            let _ = theme.toggle.update(&toggle(now));
         }
      }
   });
}

fn set_option(tag: u32, on: bool) {
   let offset = tag - TAG_OPTION;
   let (index, slot) = ((offset / OPTIONS) as usize, (offset % OPTIONS) as usize);
   let Some((name, key)) = STATE.with_borrow(|state| {
      let entry = state.entries.get(index)?;
      Some((entry.name.clone(), entry.options.get(slot)?.0.clone()))
   }) else {
      return;
   };
   let args = format!(
      "{{\"plugin\":{},\"settings\":{{{}:{on}}}}}",
      json_string(&name),
      json_string(&key)
   );
   let now = match store("set-settings", &args) {
      Ok(_) => on,
      Err(err) => {
         toast(&format!("Couldn't change {}: {err}", label(&key)));
         !on
      },
   };
   STATE.with_borrow_mut(|state| {
      if let Some(option) = state
         .entries
         .get_mut(index)
         .and_then(|entry| entry.options.get_mut(slot))
      {
         option.1 = now;
      }
      if now != on
         && let Some((_, check)) = state.checks.iter().find(|(check_tag, _)| *check_tag == tag)
      {
         let _ = check.update_checkbox(&Checkbox {
            label:   label(&key),
            checked: now,
         });
      }
   });
}

fn open_plugin(index: usize) {
   let Some(name) =
      STATE.with_borrow(|state| state.entries.get(index).map(|entry| entry.name.clone()))
   else {
      return;
   };
   if let Err(err) = store(
      "open-settings",
      &format!("{{\"plugin\":{}}}", json_string(&name)),
   ) {
      toast(&format!(
         "Couldn't open its settings ({err}). Open Cindercord's Plugins tab once, then try again"
      ));
   }
}

/// Has Discord's settings open on Cindercord's Themes tab: at once while they
/// are open, else the next time they open, which the toast says, as the
/// toolbox can't open them itself.
fn manage_themes() {
   let on_tab = call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::Open.name(),
      r#"{"tab":"themes"}"#,
   );
   let opened = match on_tab {
      Ok(_) => Ok(()),
      Err(_) => open_settings(),
   };
   match opened {
      Ok(()) => toast("Themes open in User Settings > Cindercord"),
      Err(err) => toast(&format!("Couldn't open settings: {err}")),
   }
}

fn define_settings() {
   settings::define(&[Spec {
      key:         "showPluginMenu".to_owned(),
      title:       "Show plugin menu".to_owned(),
      description: Some(
         "Show the plugins that are on, with their on/off settings, in the toolbox".to_owned(),
      ),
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
   description: "Adds a toolbox button to the channel header with quick switches for your themes and the settings of the plugins that are on",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for EquicordToolbox {
   async fn init() -> Result<(), String> {
      define_settings();
      let button = Node::create(
         TAG_HEADER,
         &Component::Button(Button {
            label:    "Equicord Toolbox".to_owned(),
            icon:     Some(Icon::Mana("PuzzlePiece".to_owned())),
            style:    ButtonStyle::Icon,
            active:   false,
            disabled: false,
         }),
      )?;
      let mounted = mount(Slot::HeaderActions.name(), &button)?;
      STATE.with_borrow_mut(|state| state.header = Some((button, mounted)));
      Ok(())
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (tag, Event::Dismissed) => {
            let old = STATE.with_borrow_mut(|state| {
               if state
                  .page
                  .as_ref()
                  .is_none_or(|(showing, ..)| *showing != tag)
               {
                  return None;
               }
               state.themes.clear();
               state.entries.clear();
               state.checks.clear();
               state.list = None;
               state.section = None;
               state.page.take()
            });
            drop(old);
         },
         (TAG_HEADER, Event::Press) => {
            if let Err(err) = open() {
               toast(&format!("Couldn't open the toolbox: {err}"));
            }
         },
         (TAG_SEARCH, Event::Input(query) | Event::Submit(query)) => search(&query),
         (TAG_MANAGE_THEMES, Event::Press) => manage_themes(),
         (tag, Event::Toggled(on)) if (TAG_THEME..TAG_PLUGIN_SETTINGS).contains(&tag) => {
            flip_theme((tag - TAG_THEME) as usize, on);
         },
         (tag, Event::Press) if (TAG_PLUGIN_SETTINGS..TAG_OPTION).contains(&tag) => {
            open_plugin((tag - TAG_PLUGIN_SETTINGS) as usize);
         },
         (tag, Event::Toggled(on)) if tag >= TAG_OPTION => set_option(tag, on),
         _ => {},
      }
   }
}
