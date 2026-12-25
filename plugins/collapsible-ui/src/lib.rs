use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   appearance::{
      Look,
      LookError,
      element_rules,
   },
   log::{
      Level,
      write,
   },
   storage,
   tweaks::{
      Held,
      take,
   },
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
      Dialog,
      DialogSize,
      Mounted,
      Node,
      Space,
      Stack,
      UiError,
      mount,
      open_button_menu,
      open_dialog,
   },
};
use sunbird_sdk::{
   Slot,
   Tweak,
};

const TAG_BUTTON: u32 = 0;
/// The first panel's checkbox; the others come after it in menu order.
const TAG_PANELS: u32 = 1;
/// Each menu gets a fresh tag from here on, so the late dismissal of a replaced one is told apart.
const TAG_MENUS: u32 = 100;
const MENU_SPAN: u32 = 1000;

const TITLE: &str = "Collapsible UI";
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"><path fill="currentColor" d="M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v3H3V5Zm0 5h6v11H5a2 2 0 0 1-2-2V10Zm8 0h10v9a2 2 0 0 1-2 2H11V10Zm2-5h8v3h-8V5Z"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
   GuildBar,
   ChannelList,
   MembersList,
   MessageButtons,
   UserArea,
}

impl Panel {
   /// In menu order.
   const ALL: [Self; 5] = [
      Self::GuildBar,
      Self::ChannelList,
      Self::MembersList,
      Self::MessageButtons,
      Self::UserArea,
   ];

   fn tagged(tag: u32) -> Option<Self> {
      let at = usize::try_from(tag.checked_sub(TAG_PANELS)?).ok()?;
      Self::ALL.get(at).copied()
   }

   const fn label(self) -> &'static str {
      match self {
         Self::GuildBar => "Guild Bar",
         Self::ChannelList => "Channel List",
         Self::MembersList => "Members List",
         Self::MessageButtons => "Message Buttons",
         Self::UserArea => "User Area",
      }
   }

   const fn stored(self) -> &'static str {
      match self {
         Self::GuildBar => "guildBarCollapsed",
         Self::ChannelList => "channelListCollapsed",
         Self::MembersList => "membersListCollapsed",
         Self::MessageButtons => "chatButtonsCollapsed",
         Self::UserArea => "userAreaCollapsed",
      }
   }
}

/// Which panels are collapsed, in menu order.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Collapsed([bool; 5]);

impl Collapsed {
   const fn has(self, panel: Panel) -> bool {
      self.0[panel as usize]
   }

   const fn with(mut self, panel: Panel, on: bool) -> Self {
      self.0[panel as usize] = on;
      self
   }

   fn any(self) -> bool {
      self.0.contains(&true)
   }

   /// The element rules that collapse the panels, but for the channel list, which has a tweak.
   fn css(self) -> String {
      let mut css = String::new();
      if self.has(Panel::GuildBar) {
         // The view that holds the bar keeps its width without it.
         css.push_str(
            "#rail-nav { display: none; }\n#app-body > node:width(72dpx) { width: 0; }\n",
         );
         // The user area is as wide as the server and channel lists together, and would reach
         // over the chat by the server list's 72 pixels. Over a collapsed channel list it is
         // narrow already.
         if !self.has(Panel::ChannelList) {
            css.push_str("#user-panels-host { padding-right: 72px; }\n");
         }
      }
      if self.has(Panel::MembersList) {
         // The first frees the space, the second is the list itself.
         css.push_str("#side-panel-members, #member-list-aside { display: none; }\n");
      }
      if self.has(Panel::MessageButtons) {
         css.push_str(
            "#composer-scroller GiftIcon > div, #composer-scroller #gif, \
             #composer-scroller #gif-favorited-tip, \
             #composer-scroller #sticker, #composer-scroller #emoji-tooltip, \
             #composer-scroller #apps, #composer-scroller #sunbird-composer-* { display: none; }\n",
         );
      }
      if self.has(Panel::UserArea) {
         // The lists above leave room for it.
         css.push_str(
            "#user-panels-host { display: none; }\n#sidebar-nav > #channels, #dm-list-box { \
             padding-bottom: 0; }\n",
         );
      }
      css
   }
}

struct Header {
   mounted: Mounted,
   node:    Node,
}

struct Menu {
   mounted:    Mounted,
   tag:        u32,
   /// One for each panel, in menu order.
   checkboxes: Vec<Node>,
   _root:      Node,
}

#[derive(Default)]
struct State {
   menu:      Option<Menu>,
   header:    Option<Header>,
   collapsed: Collapsed,
   channels:  Option<Held>,
   rules:     Option<Look>,
   opened:    u32,
}

impl State {
   /// Collapses exactly `wanted`, or says why it can't and leaves what is.
   fn collapse(&mut self, wanted: Collapsed) -> Result<(), String> {
      let newly_held = if wanted.has(Panel::ChannelList) && self.channels.is_none() {
         Some(take(Tweak::CollapseChannels.name()).map_err(|err| err.name().to_owned())?)
      } else {
         None
      };
      let css = wanted.css();
      if css != self.collapsed.css() {
         let rules = if css.is_empty() {
            None
         } else {
            match element_rules(&css) {
               Ok(rules) => Some(rules),
               Err(err) => {
                  return Err(match err {
                     LookError::Failed(why) => why,
                     LookError::NotOnThisPlatform => {
                        "this Discord build can't collapse it".to_owned()
                     },
                  });
               },
            }
         };
         // The new rules are in before the old ones go, so nothing shows in between.
         self.rules = rules;
      }
      if newly_held.is_some() || !wanted.has(Panel::ChannelList) {
         self.channels = newly_held;
      }
      self.collapsed = wanted;
      Ok(())
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn button(any_collapsed: bool) -> Component {
   Component::Button(Button {
      label:    TITLE.to_owned(),
      icon:     Some(Icon::Svg(ICON.to_owned())),
      style:    ButtonStyle::Icon,
      active:   any_collapsed,
      disabled: false,
   })
}

fn checkbox(panel: Panel, collapsed: Collapsed) -> Checkbox {
   Checkbox {
      label:   panel.label().to_owned(),
      checked: !collapsed.has(panel),
   }
}

/// Collapses or restores `panel`, then has the button and an open menu show what is. Returns
/// whether it is as asked.
fn collapse(panel: Panel, on: bool) -> bool {
   STATE.with_borrow_mut(|state| {
      let done = state.collapse(state.collapsed.with(panel, on));
      if let Err(why) = &done {
         write(Level::Warn, &format!("{}: {why}", panel.label()));
      }
      if let Some(header) = &state.header {
         let _ = header.node.update(&button(state.collapsed.any()));
      }
      if let Some(menu) = &state.menu {
         for (panel, node) in Panel::ALL.into_iter().zip(&menu.checkboxes) {
            let _ = node.update_checkbox(&checkbox(panel, state.collapsed));
         }
      }
      done.is_ok()
   })
}

fn save(panel: Panel, collapsed: bool) {
   let (key, value) = (panel.stored(), if collapsed { "true" } else { "false" });
   if let Err(err) = storage::set(key, value) {
      write(Level::Warn, &format!("saving {key}: {}", err.name()));
   }
}

fn open_menu() -> Result<(), UiError> {
   let (tag, collapsed, replaced) = STATE.with_borrow_mut(|state| {
      state.opened = (state.opened + 1) % MENU_SPAN;
      (TAG_MENUS + state.opened, state.collapsed, state.menu.take())
   });
   drop(replaced);

   let root = Node::create(
      tag,
      &Component::Column(Stack {
         gap:   Space::None,
         align: Align::Stretch,
         wrap:  false,
      }),
   )?;
   let checkboxes = (TAG_PANELS..)
      .zip(Panel::ALL)
      .map(|(tag, panel)| {
         let node = Node::create_checkbox(tag, &checkbox(panel, collapsed))?;
         root.insert(&node, None);
         Ok(node)
      })
      .collect::<Result<Vec<_>, UiError>>()?;

   let under_button = STATE.with_borrow(|state| {
      let header = state.header.as_ref().ok_or(UiError::Failed)?;
      open_button_menu(&header.mounted, &root)
   });
   let mounted = match under_button {
      Ok(mounted) => mounted,
      Err(_) => {
         let dialog = Dialog {
            title:    TITLE.to_owned(),
            subtitle: None,
            size:     DialogSize::Small,
         };
         open_dialog(&dialog, &root, None)?
      },
   };
   STATE.with_borrow_mut(|state| {
      state.menu = Some(Menu {
         mounted,
         tag,
         checkboxes,
         _root: root,
      });
   });
   Ok(())
}

fn close_menu(tag: u32) {
   let closed =
      STATE.with_borrow_mut(|state| state.menu.take_if(|menu| menu.tag == tag));
   if let Some(menu) = closed {
      drop(menu.mounted);
   }
}

struct CollapsibleUi;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Native collapsible channel, member, chat button, and user area surfaces.",
   version: "1.0.0",
   author: "Benjii",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for CollapsibleUi {
   async fn init() -> Result<(), String> {
      for panel in Panel::ALL {
         if storage::get(panel.stored()).as_deref() == Some("true") {
            collapse(panel, true);
         }
      }
      let any = STATE.with_borrow(|state| state.collapsed.any());
      let node = Node::create(TAG_BUTTON, &button(any))?;
      let mounted = mount(Slot::HeaderActions.name(), &node)?;
      STATE.with_borrow_mut(|state| state.header = Some(Header { mounted, node }));
      Ok(())
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_BUTTON, Event::Press) => {
            if let Err(err) = open_menu() {
               write(Level::Warn, &format!("menu: {}", err.name()));
            }
         },
         (tag, Event::Toggled(shown)) => {
            if let Some(panel) = Panel::tagged(tag)
               && collapse(panel, !shown)
            {
               save(panel, !shown);
            }
         },
         (tag, Event::Dismissed) => close_menu(tag),
         _ => {},
      }
   }
}
