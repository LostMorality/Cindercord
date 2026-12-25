//! Port of Equicord's NewPluginsManager by Sqaaakoi: after startup, lists the
//! plugins and plugin settings added since the last visit in one dialog,
//! through the `plugin-store` surface. Shown at most once per run; a fresh
//! install has nothing new.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   host::sleep,
   json::Value,
   plugins::set_enabled,
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Align,
      Badge,
      BoxStyle,
      Button,
      ButtonStyle,
      Component,
      Dialog,
      DialogSize,
      Justify,
      Label,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Toggle,
      UiError,
      open_dialog,
      toast,
   },
};
use sunbird_sdk::Surface;

/// Waits for Discord to finish connecting before asking, like the original
/// waits for the gateway's first open.
const SETTLE_MS: u32 = 8_000;

const TAG_INERT: u32 = 0;
const TAG_ROOT: u32 = 1;
const TAG_DONT_SHOW: u32 = 2;
const TAG_CONTINUE: u32 = 3;
const TAG_TOGGLE: u32 = 1000;
const TAG_SETTINGS: u32 = 5000;

/// The deferred call that shows the dialog.
const DEFER_SHOW: u32 = 1;

/// One plugin card in the dialog.
struct Card {
   name:   String,
   on:     bool,
   toggle: Option<Node>,
}

#[derive(Default)]
struct State {
   shown:  bool,
   dialog: Option<(Node, Mounted)>,
   cards:  Vec<Card>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// One installed plugin, from the plugin store's list.
struct Listed {
   name:         String,
   title:        String,
   description:  String,
   enabled:      bool,
   supported:    bool,
   has_settings: bool,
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

fn texts(value: Option<Value>) -> Vec<String> {
   value
      .map(|list| {
         list
            .items()
            .into_iter()
            .filter_map(|item| item.text())
            .collect()
      })
      .unwrap_or_default()
}

fn listed() -> Result<Vec<Listed>, String> {
   Ok(store("list", "{}")?
      .items()
      .into_iter()
      .filter_map(|item| {
         let name = item.get("name")?.text()?;
         let flag = |key: &str| {
            item
               .get(key)
               .and_then(|value| value.boolean())
               .unwrap_or(false)
         };
         let state = item
            .get("state")
            .and_then(|state| state.text())
            .unwrap_or_default();
         Some(Listed {
            title: item
               .get("title")
               .and_then(|title| title.text())
               .filter(|title| !title.is_empty())
               .unwrap_or_else(|| name.clone()),
            description: item
               .get("description")
               .and_then(|text| text.text())
               .unwrap_or_default(),
            enabled: flag("enabled"),
            supported: state != "unsupported",
            has_settings: flag("has_settings"),
            name,
         })
      })
      .collect())
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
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

fn own_name(name: &str) -> bool {
   name.eq_ignore_ascii_case(env!("CARGO_PKG_NAME"))
}

fn plain_box() -> BoxStyle {
   BoxStyle {
      row:          false,
      gap:          0,
      align:        Align::Stretch,
      justify:      Justify::Start,
      wrap:         false,
      fill:         true,
      width:        None,
      min_width:    None,
      max_width:    None,
      height:       None,
      padding:      (0, 0),
      margin:       (0, 0),
      background:   None,
      border:       None,
      border_width: 0,
      radius:       0,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   }
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_INERT, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

/// Equicord's plugin card for `plugin`: its name with a badge while it is
/// `new`, the button to its settings and its switch, over the description.
/// `index` numbers the switch and the button.
fn card(plugin: &Listed, new: bool, index: u32) -> Result<(Node, Option<Node>), UiError> {
   let own = own_name(&plugin.name);
   let card = Node::create_box(TAG_INERT, &BoxStyle {
      gap: 8,
      padding: (12, 12),
      background: Some("card-background-default".to_owned()),
      border: Some("border-subtle".to_owned()),
      border_width: 1,
      radius: 8,
      opacity: if plugin.supported && !own { 1.0 } else { 0.6 },
      ..plain_box()
   })?;
   let head = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      justify: Justify::Between,
      ..plain_box()
   })?;
   let title = Node::create_box(TAG_INERT, &BoxStyle {
      row: true,
      gap: 8,
      align: Align::Center,
      ..plain_box()
   })?;
   title.insert(
      &label(&display_name(plugin), 16, 700, "text-default")?,
      None,
   );
   if new {
      title.insert(
         &Node::create_badge(TAG_INERT, &Badge {
            text:  "NEW".to_owned(),
            color: Some(0x00DA_373C),
         })?,
         None,
      );
   }
   head.insert(&title, None);
   let icon = if plugin.has_settings {
      "Settings"
   } else {
      "CircleInformation"
   };
   head.insert(
      &Node::create(
         TAG_SETTINGS + index,
         &Component::Button(Button {
            label:    String::new(),
            icon:     Some(Icon::Mana(icon.to_owned())),
            style:    ButtonStyle::Icon,
            active:   false,
            disabled: false,
         }),
      )?,
      None,
   );
   let switch = if plugin.supported && !own {
      let switch = Node::create(TAG_TOGGLE + index, &toggle(plugin.enabled))?;
      head.insert(&switch, None);
      Some(switch)
   } else {
      None
   };
   card.insert(&head, None);
   if !plugin.description.is_empty() {
      card.insert(&label(&plugin.description, 13, 400, "text-default")?, None);
   }
   if !plugin.supported {
      card.insert(
         &label("Not available in this build", 13, 400, "text-muted")?,
         None,
      );
   }
   Ok((card, switch))
}

/// The store's title, or for a plugin without one its id in words, like
/// "quest-runner" as "Quest Runner".
fn display_name(plugin: &Listed) -> String {
   if plugin.title != plugin.name {
      return plugin.title.clone();
   }
   plugin
      .name
      .split(['-', '_'])
      .filter(|word| !word.is_empty())
      .map(|word| {
         let mut chars = word.chars();
         chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect::<String>())
            .unwrap_or_default()
      })
      .collect::<Vec<_>>()
      .join(" ")
}

/// Asks what is new and opens the dialog when anything is.
fn show() -> Result<(), String> {
   let fresh = texts(Some(store("new-plugins", "{}")?));
   let fresh_settings = store("new-settings", "{}")?
      .entries()
      .into_iter()
      .filter(|(_, keys)| !keys.items().is_empty())
      .map(|(plugin, _)| plugin)
      .collect::<Vec<_>>();
   if fresh.is_empty() && fresh_settings.is_empty() {
      return Ok(());
   }
   let plugins = listed()?;
   let mut entries = Vec::new();
   for (names, new) in [(&fresh, true), (&fresh_settings, false)] {
      let mut group = names
         .iter()
         .filter(|name| new || !fresh.contains(name))
         .filter_map(|name| plugins.iter().find(|plugin| plugin.name == *name))
         .collect::<Vec<_>>();
      group.sort_by_key(|plugin| display_name(plugin).to_lowercase());
      entries.extend(group.into_iter().map(|plugin| (plugin, new)));
   }
   if entries.is_empty() {
      return Ok(());
   }
   let list = Node::create_box(TAG_INERT, &BoxStyle {
      gap: 16,
      ..plain_box()
   })?;
   let mut cards = Vec::with_capacity(entries.len());
   for (index, (plugin, new)) in entries.iter().enumerate() {
      let index = u32::try_from(index).unwrap_or(0);
      let (node, switch) = card(plugin, *new, index)?;
      list.insert(&node, None);
      cards.push(Card {
         name:   plugin.name.clone(),
         on:     plugin.enabled,
         toggle: switch,
      });
   }
   let root = Node::create(
      TAG_ROOT,
      &Component::Scroll(Scroll {
         max_height: Some(480),
         columns:    1,
      }),
   )?;
   root.insert(&list, None);
   let footer = Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))?;
   footer.insert(
      &button(TAG_DONT_SHOW, "Don't show this again", ButtonStyle::Secondary)?,
      None,
   );
   footer.insert(
      &button(TAG_CONTINUE, "Continue", ButtonStyle::Primary)?,
      None,
   );
   let mounted = open_dialog(
      &Dialog {
         title:    format!("New Plugins and Settings ({})", entries.len()),
         subtitle: Some(
            "New plugins have been added since your last visit. Enable any you'd like or continue \
             to dismiss."
               .to_owned(),
         ),
         size:     DialogSize::Small,
      },
      &root,
      Some(&footer),
   )?;
   STATE.with_borrow_mut(|state| {
      state.dialog = Some((root, mounted));
      state.cards = cards;
   });
   Ok(())
}

fn close() {
   let old = STATE.with_borrow_mut(|state| {
      state.cards.clear();
      state.dialog.take()
   });
   drop(old);
}

fn flip(index: usize, on: bool) {
   let Some((name, was)) = STATE.with_borrow(|state| {
      state
         .cards
         .get(index)
         .map(|card| (card.name.clone(), card.on))
   }) else {
      return;
   };
   if was == on {
      return;
   }
   let args = format!("{{\"plugin\":{},\"enabled\":{on}}}", json_string(&name));
   let now = match store("set-enabled", &args) {
      Ok(_) => on,
      Err(err) => {
         toast(&format!("Couldn't switch {name}: {err}"));
         was
      },
   };
   STATE.with_borrow_mut(|state| {
      if let Some(card) = state.cards.get_mut(index) {
         card.on = now;
         if let Some(node) = card.toggle.as_ref() {
            let _ = node.update(&toggle(now));
         }
      }
   });
}

fn open_plugin_settings(index: usize) {
   let Some(name) = STATE.with_borrow(|state| state.cards.get(index).map(|card| card.name.clone()))
   else {
      return;
   };
   match store(
      "open-settings",
      &format!("{{\"plugin\":{}}}", json_string(&name)),
   ) {
      Ok(_) => close(),
      Err(err) => {
         toast(&format!(
            "Couldn't open its settings ({err}). Open Cindercord's Plugins tab once, then try \
             again"
         ))
      },
   }
}

fn mark_known() {
   if let Err(err) = store("mark-known", "{}") {
      toast(&format!("Couldn't remember what you've seen: {err}"));
   }
}

fn dont_show_again() {
   close();
   let own = env!("CARGO_PKG_NAME");
   let args = format!("{{\"plugin\":{},\"enabled\":false}}", json_string(own));
   if store("set-enabled", &args).is_err()
      && let Err(err) = set_enabled(own, false)
   {
      toast(&format!("Couldn't turn New Plugins Manager off: {err}"));
   }
}

struct NewPluginsManager;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces, plugins],
   description: "Utility that notifies you when new plugins are added to Cindercord",
   version: "1.0.3",
   author: "Sqaaakoi",
)]
impl Plugin for NewPluginsManager {
   async fn init() -> Result<(), String> {
      sunbird::plugin::host::defer(DEFER_SHOW, 0);
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag != DEFER_SHOW || STATE.with_borrow(|state| state.shown) {
         return;
      }
      sleep(SETTLE_MS).await;
      STATE.with_borrow_mut(|state| state.shown = true);
      if let Err(err) = show() {
         sunbird::plugin::log::write(
            sunbird::plugin::log::Level::Warn,
            &format!("checking for new plugins: {err}"),
         );
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => close(),
         (TAG_CONTINUE, Event::Press) => {
            mark_known();
            close();
         },
         (TAG_DONT_SHOW, Event::Press) => dont_show_again(),
         (tag, Event::Toggled(on)) if (TAG_TOGGLE..TAG_SETTINGS).contains(&tag) => {
            flip((tag - TAG_TOGGLE) as usize, on);
         },
         (tag, Event::Press) if tag >= TAG_SETTINGS => {
            open_plugin_settings((tag - TAG_SETTINGS) as usize)
         },
         _ => {},
      }
   }
}
