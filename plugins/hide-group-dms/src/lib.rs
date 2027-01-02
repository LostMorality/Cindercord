//! Hides group DMs from the DM list without leaving them.

use std::{
   cell::RefCell,
   collections::BTreeSet,
};

use sunbird::plugin::{
   gateway::{
      self,
      Filter,
      Payload,
      Subscription,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   surfaces::{
      Listener,
      listen,
   },
};
use sunbird_sdk::{
   Event,
   MenuRow,
   MenusKind,
   Surface,
   WindowKind,
};

/// Where the hidden groups and whether they show are kept.
const SAVED: &str = "groups";
/// The menu Discord has for group DMs alone.
const MENU: &str = r#"{"target":"gdm"}"#;
const HIDE: &str = "hide";
const UNHIDE: &str = "unhide";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   List,
   MenuRows,
   MenuPressed,
   Message,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "unhideOnMessage",
      title = "Unhide On Message",
      description = "Unhide a group when it gets a new message, like closed DMs do.",
      default = false
   )]
   unhide_on_message: bool,
}

#[derive(Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Saved {
   #[json(default)]
   hidden: Vec<String>,
   #[json(default)]
   show:   bool,
}

#[derive(Default)]
struct State {
   hidden:   BTreeSet<u64>,
   show:     bool,
   list:     Option<Listener>,
   menu:     Vec<Listener>,
   messages: Option<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn warn(what: &str, why: &str) {
   write(Level::Warn, &format!("{what}: {why}"));
}

impl State {
   fn load(&mut self) {
      let Some(raw) = storage::get(SAVED) else {
         return;
      };
      let Some(saved) = <Saved as FromJson>::parse(&raw) else {
         warn("hidden groups", "what was saved can't be read");
         return;
      };
      self.hidden = saved.hidden.iter().filter_map(|id| id.parse().ok()).collect();
      self.show = saved.show;
   }

   fn save(&self) {
      let saved = Saved {
         hidden: self.hidden.iter().map(u64::to_string).collect(),
         show:   self.show,
      };
      if let Err(err) = storage::set(SAVED, &saved.to_json()) {
         warn("saving the hidden groups", err.name());
      }
   }

   /// What the DM list leaves out, and the eye in its heading.
   fn filter(&self) -> String {
      let hidden = self
         .hidden
         .iter()
         .map(|id| format!(r#""{id}""#))
         .collect::<Vec<_>>()
         .join(",");
      let (label, icon) = if self.show {
         ("Hide Hidden Groups", "Eye")
      } else {
         ("Show Hidden Groups", "EyeSlash")
      };
      format!(
         r#"{{"hidden":[{hidden}],"show":{},"button":{{"label":"{label}","icon":"{icon}"}}}}"#,
         self.show
      )
   }

   /// Redraws the list. The old filter goes once the new one is there, so no
   /// group shows up in between.
   fn apply(&mut self) -> Result<(), &'static str> {
      let listener = listen(
         Hook::List.into(),
         Surface::Window.name(),
         WindowKind::DmList.name(),
         &self.filter(),
      )
      .map_err(|err| err.name())?;
      self.list = Some(listener);
      Ok(())
   }

   fn change(&mut self, change: impl FnOnce(&mut Self)) {
      change(self);
      self.save();
      if let Err(err) = self.apply() {
         warn("hiding groups in the DM list", err);
      }
   }

   fn hide(&mut self, group: u64) {
      self.change(|state| {
         state.hidden.insert(group);
         state.show = false;
      });
   }

   fn unhide(&mut self, group: u64) {
      if self.hidden.contains(&group) {
         self.change(|state| {
            state.hidden.remove(&group);
         });
      }
   }

   fn add_menu(&mut self) {
      for (hook, kind) in [
         (Hook::MenuPressed, MenusKind::Pressed),
         (Hook::MenuRows, MenusKind::Rows),
      ] {
         match listen(hook.into(), Surface::Menus.name(), kind.name(), MENU) {
            Ok(listener) => self.menu.push(listener),
            Err(err) => {
               warn("Hide Group in the group menu", err.name());
               self.menu.clear();
               return;
            },
         }
      }
   }

   /// Hears of new messages only while the setting needs them.
   fn watch_messages(&mut self, on: bool) {
      self.messages = None;
      if !on {
         return;
      }
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      match gateway::subscribe(Hook::Message.into(), Event::MessageCreate.name(), all) {
         Ok(messages) => self.messages = Some(messages),
         Err(err) => warn("unhiding groups on a message", err.name()),
      }
   }
}

/// The group the menu a `menus` payload tells of is on.
fn group_of(payload: &Value) -> Option<u64> {
   payload.get("context")?.get("channel_id")?.unsigned()
}

struct HideGroupDms;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   settings: Options,
   description: "Hide group DMs from your DM list without leaving them by right clicking them.",
   version: "1.0.0",
   min_sunbird: "2027.01.02.0130",
   author: "thororen",
   tags: Hook,
)]
impl Plugin for HideGroupDms {
   async fn init() -> Result<(), String> {
      let unhide = Options::load().unhide_on_message;
      STATE.with_borrow_mut(|state| {
         state.load();
         // Without the list there is nothing to hide a group from.
         state.apply().map_err(|err| format!("the DM list: {err}"))?;
         state.add_menu();
         state.watch_messages(unhide);
         Ok(())
      })
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| {
         state.watch_messages(options.unhide_on_message && state.list.is_some());
      });
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      if let Some(channel) = payload.channel() {
         STATE.with_borrow_mut(|state| state.unhide(channel));
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::MenuRows {
         return None;
      }
      let group = group_of(&Value::parse(&payload)?)?;
      let hidden = STATE.with_borrow(|state| state.hidden.contains(&group));
      let (id, label, icon) = if hidden {
         (UNHIDE, "Unhide Group", "Eye")
      } else {
         (HIDE, "Hide Group", "EyeSlash")
      };
      let leave = MenuRow::LeaveGroup.name();
      Some(format!(
         r#"[{{"id":"{id}","label":"{label}","icon":"{icon}","lead":["{leave}"]}}]"#
      ))
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      match tag {
         Hook::List => {
            STATE.with_borrow_mut(|state| state.change(|state| state.show = !state.show));
         },
         Hook::MenuPressed => {
            let Some(pressed) = Value::parse(&payload) else {
               return;
            };
            let (Some(group), Some(id)) = (
               group_of(&pressed),
               pressed.get("id").and_then(|id| id.text()),
            ) else {
               return;
            };
            STATE.with_borrow_mut(|state| {
               match id.as_str() {
                  HIDE => state.hide(group),
                  UNHIDE => state.unhide(group),
                  _ => {},
               }
            });
         },
         _ => {},
      }
   }
}
