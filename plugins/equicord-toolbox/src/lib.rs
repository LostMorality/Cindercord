use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   plugins::{
      PluginInfo,
      all,
      open_settings,
      set_enabled,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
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
use sunbird_sdk::Slot;

const TAG_HEADER: u32 = 0;
const TAG_PAGE: u32 = 1;
const TAG_SETTINGS: u32 = 2;
const TAG_INERT: u32 = 3;
const TAG_TOGGLE: u32 = 1000;

/// One plugin row on the page.
struct Row {
   name:   String,
   on:     bool,
   toggle: Node,
}

#[derive(Default)]
struct State {
   header: Option<(Node, Mounted)>,
   page:   Option<(Mounted, Node)>,
   rows:   Vec<Row>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack { gap, align, wrap: false }
}

fn text(value: String, style: TextStyle) -> Component {
   Component::Text(Text { value, style, color: None })
}

fn toggle(on: bool) -> Component {
   Component::Toggle(Toggle { label: "On".to_owned(), on })
}

fn title(plugin: &PluginInfo) -> String {
   plugin.display_name.clone().unwrap_or_else(|| plugin.name.clone())
}

fn open() -> Result<(), UiError> {
   let mut plugins = all().into_iter().filter(|plugin| plugin.supported).collect::<Vec<_>>();
   plugins.sort_by_key(|plugin| title(plugin).to_lowercase());
   let root = Node::create(TAG_PAGE, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   let top = Node::create(TAG_INERT, &Component::Row(stack(Space::Sm, Align::Center)))?;
   let on = plugins.iter().filter(|plugin| plugin.enabled).count();
   top.insert(
      &Node::create(TAG_INERT, &text(format!("{on} of {} plugins on", plugins.len()), TextStyle::Muted))?,
      None,
   );
   top.insert(
      &Node::create(TAG_SETTINGS, &Component::Button(Button {
         label:    "Open settings".to_owned(),
         icon:     None,
         style:    ButtonStyle::Secondary,
         active:   false,
         disabled: false,
      }))?,
      None,
   );
   root.insert(&top, None);
   root.insert(&Node::create(TAG_INERT, &Component::Divider)?, None);
   let mut rows = Vec::with_capacity(plugins.len());
   for (index, plugin) in plugins.iter().enumerate() {
      let tag = TAG_TOGGLE + u32::try_from(index).unwrap_or(u32::MAX - TAG_TOGGLE);
      let row = Node::create(TAG_INERT, &Component::Row(stack(Space::Md, Align::Center)))?;
      let about = Node::create(TAG_INERT, &Component::Column(stack(Space::Xs, Align::Start)))?;
      about.insert(&Node::create(TAG_INERT, &text(title(plugin), TextStyle::Label))?, None);
      if let Some(description) = plugin.description.clone().filter(|text| !text.is_empty()) {
         about.insert(&Node::create(TAG_INERT, &text(description, TextStyle::Muted))?, None);
      }
      let switch = Node::create(tag, &toggle(plugin.enabled))?;
      row.insert(&switch, None);
      row.insert(&about, None);
      root.insert(&row, None);
      rows.push(Row {
         name:   plugin.name.clone(),
         on:     plugin.enabled,
         toggle: switch,
      });
   }
   let page = open_page("Toolbox", &root)?;
   STATE.with_borrow_mut(|state| {
      state.page = Some((page, root));
      state.rows = rows;
   });
   Ok(())
}

fn flip(index: usize, on: bool) {
   let Some((name, was)) = STATE.with_borrow(|state| {
      state.rows.get(index).map(|row| (row.name.clone(), row.on))
   }) else {
      return;
   };
   if was == on {
      return;
   }
   let now = match set_enabled(&name, on) {
      Ok(()) => on,
      Err(err) => {
         toast(&err);
         was
      },
   };
   STATE.with_borrow_mut(|state| {
      if let Some(row) = state.rows.get_mut(index) {
         row.on = now;
         let _ = row.toggle.update(&toggle(now));
      }
   });
}

struct EquicordToolbox;

#[sunbird_sdk::plugin(
   grants: [plugins],
   platform: "desktop",
   description: "Adds a toolbox button to the channel header that lists your plugins with a switch for each, and opens settings",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for EquicordToolbox {
   async fn init() -> Result<(), String> {
      let button = Node::create(TAG_HEADER, &Component::Button(Button {
         label:    "Toolbox".to_owned(),
         icon:     Some(Icon::Mana("PuzzlePiece".to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }))?;
      let mounted = mount(Slot::HeaderActions.name(), &button)?;
      STATE.with_borrow_mut(|state| state.header = Some((button, mounted)));
      Ok(())
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_PAGE, Event::Dismissed) => {
            STATE.with_borrow_mut(|state| {
               state.page = None;
               state.rows.clear();
            });
         },
         (TAG_HEADER, Event::Press) => {
            if STATE.with_borrow(|state| state.page.is_some()) {
               STATE.with_borrow_mut(|state| {
                  state.page = None;
                  state.rows.clear();
               });
            }
            if let Err(err) = open() {
               toast(&format!("Couldn't open the toolbox: {}", err.name()));
            }
         },
         (TAG_SETTINGS, Event::Press) => {
            if let Err(err) = open_settings() {
               toast(&err);
            }
         },
         (tag, Event::Toggled(on)) if tag >= TAG_TOGGLE => flip((tag - TAG_TOGGLE) as usize, on),
         _ => {},
      }
   }
}
