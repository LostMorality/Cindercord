use std::{
   cell::RefCell,
   collections::HashMap,
};

mod servers;

use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      UiError,
      add_menu_action,
   },
};
use sunbird_sdk::{
   Event,
   MenusKind,
   Surface,
};

/// Discord's name for the switch the original adds its link under.
const PAUSE: &str = "Pause Invites";
const INDEFINITELY: &str = "Pause Indefinitely.";
/// The row's id on the `menus` surface.
const ROW: &str = "pause-invites";
/// How long a server just read from the cache is left alone.
const RETRY_MS: u64 = 5_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Menu,
   Rows,
   Pressed,
   Gateway,
   /// Reads one server from the cache.
   Load,
   /// Reads every server from the cache.
   LoadAll,
}

#[derive(Default)]
struct State {
   servers:    servers::Servers,
   /// The servers being read, and whether events changed them meanwhile.
   loading:    HashMap<u64, bool>,
   tried:      HashMap<u64, u64>,
   /// Goes up with every account switch, so reads for the last one are dropped.
   account:    u64,
   _action:    Option<Action>,
   _listeners: Vec<Listener>,
   _gateway:   Vec<Subscription>,
}

impl State {
   /// `false` when `server` is known, or is being read already.
   fn start_loading(&mut self, server: u64) -> bool {
      if !self.servers.wants(server) || self.loading.contains_key(&server) {
         return false;
      }
      self.loading.insert(server, false);
      true
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

async fn load(server: u64, account: u64) {
   let read = match current_user() {
      Some(user) => servers::read(server, user).await,
      None => Ok(None),
   };
   STATE.with_borrow_mut(|state| {
      if state.account != account {
         return;
      }
      let changed = state.loading.remove(&server).unwrap_or(false);
      state.tried.insert(server, now());
      match read {
         Ok(Some(found)) => state.servers.put(server, found, changed),
         Ok(None) => {},
         Err(err) => write(Level::Warn, &format!("reading server {server}: {err}")),
      }
   });
}

async fn load_all() {
   let account = STATE.with_borrow(|state| state.account);
   let ids = servers::ids().await.unwrap_or_else(|err| {
      write(Level::Warn, &format!("reading the servers: {err}"));
      Vec::new()
   });
   for id in ids {
      if STATE.with_borrow_mut(|state| state.account == account && state.start_loading(id)) {
         load(id, account).await;
      }
   }
}

fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for letter in text.chars() {
      match letter {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         control if control < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(control))),
         other => out.push(other),
      }
   }
   out.push('"');
   out
}

fn choice(label: &str) -> Choice {
   Choice {
      label:  label.to_owned(),
      icon:   None,
      danger: false,
   }
}

/// Has the `menus` surface ask for rows on `target`, and tell of presses on
/// them.
fn listen_rows(target: &str) -> Result<[Listener; 2], UiError> {
   let menus = Surface::Menus.name();
   let options = format!(r#"{{"target":"{target}"}}"#);
   Ok([
      listen(Hook::Rows.into(), menus, MenusKind::Rows.name(), &options)?,
      listen(
         Hook::Pressed.into(),
         menus,
         MenusKind::Pressed.name(),
         &options,
      )?,
   ])
}

/// Whether `server`'s invites can be paused, reading it first when it isn't
/// known.
fn pausable(server: u64) -> bool {
   let Some(user) = current_user() else {
      return false;
   };
   STATE.with_borrow_mut(|state| {
      let tried = state.tried.get(&server).copied().unwrap_or(0);
      if now().saturating_sub(tried) >= RETRY_MS && state.start_loading(server) {
         defer(Hook::Load.into(), server);
      }
      state.servers.can_pause(server, user, now())
   })
}

/// The server a `menus` surface payload is about.
fn server_of(payload: &Value) -> Option<u64> {
   payload.get("context")?.get("guild_id")?.unsigned()
}

async fn pause(id: u64) {
   let Some(features) = STATE.with_borrow(|state| state.servers.paused(id)) else {
      return;
   };
   let features: Vec<String> = features.iter().map(|feature| quote(feature)).collect();
   let sent = send(Write {
      method: WriteMethod::Patch,
      path:   format!("/guilds/{id}"),
      body:   Some(format!(r#"{{"features":[{}]}}"#, features.join(","))),
   })
   .await;
   match sent {
      Ok(response) if (200..300).contains(&response.status) => {},
      Ok(response) => {
         write(
            Level::Warn,
            &format!("pausing the invites of {id}: HTTP {}", response.status),
         );
      },
      Err(err) => {
         write(
            Level::Warn,
            &format!("pausing the invites of {id}: {}", err.name()),
         );
      },
   }
}

struct PauseInvitesForever;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_write, surfaces],
   tags: Hook,
   description: "Brings back the option to pause invites indefinitely that stupit Discord removed.",
   version: "1.0.1",
   author: "Dolfies, amia",
)]
impl Plugin for PauseInvitesForever {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let gateway = [
         Event::Ready.name(),
         Event::GuildCreate.name(),
         "GUILD_UPDATE",
         Event::GuildDelete.name(),
         "GUILD_ROLE_CREATE",
         "GUILD_ROLE_UPDATE",
         "GUILD_ROLE_DELETE",
         Event::GuildMemberUpdate.name(),
      ]
      .into_iter()
      .filter_map(|event| {
         subscribe(Hook::Gateway.into(), event, all)
            .inspect_err(|err| write(Level::Warn, &format!("no {event}: {}", err.name())))
            .ok()
      })
      .collect();
      // A plain row would also show in the menu under the server's name.
      let (listeners, action) = match listen_rows("guild") {
         Ok(listeners) => (listeners.into(), None),
         Err(err) => {
            write(
               Level::Info,
               &format!("server menu surface: {}; using a plain row", err.name()),
            );
            let action = add_menu_action(Hook::Menu.into(), MenuTarget::Guild, &MenuAction {
               row:         choice(PAUSE),
               priority:    0,
               conditional: true,
               children:    vec![choice(INDEFINITELY)],
            })
            .map_err(|err| format!("no server menu row: {}", err.name()))?;
            (Vec::new(), Some(action))
         },
      };
      STATE.with_borrow_mut(|state| {
         state._gateway = gateway;
         state._action = action;
         state._listeners = listeners;
      });
      defer(Hook::LoadAll.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Load => load(id, STATE.with_borrow(|state| state.account)).await,
         Hook::LoadAll => load_all().await,
         _ => {},
      }
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| {
         state.account += 1;
         state.servers = servers::Servers::default();
         state.loading.clear();
         state.tried.clear();
      });
      load_all().await;
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let event = payload.event();
      let json = payload.json();
      let ready = event == Event::Ready.name();
      let mut user = current_user();
      if ready {
         let own = json.get("user").and_then(|user| user.get("id")?.unsigned());
         // Desktop keeps the other signed-in accounts connected too.
         if user.is_some() && own != user {
            return;
         }
         user = own;
      }
      STATE.with_borrow_mut(|state| {
         if ready {
            state.tried.clear();
            state.loading.values_mut().for_each(|changed| *changed = true);
         } else if let Some(changed) =
            servers::touched(&event, &json, user).and_then(|id| state.loading.get_mut(&id))
         {
            *changed = true;
         }
         state.servers.apply(&event, &json, user);
      });
      if ready {
         load_all().await;
      }
   }

   fn menu_action_visible(_tag: Hook, target: MenuTarget, id: u64) -> bool {
      target == MenuTarget::Guild && pausable(id)
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      pause(id).await;
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::Rows {
         return None;
      }
      let server = server_of(&Value::parse(&payload)?)?;
      pausable(server).then(|| {
         format!(
            r#"[{{"id":"{ROW}","label":"{PAUSE}","children":[{{"id":"indefinitely","label":"{INDEFINITELY}"}}]}}]"#
         )
      })
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::Pressed {
         return;
      }
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      if pressed.get("id").and_then(|id| id.text()).as_deref() != Some(ROW) {
         return;
      }
      if let Some(server) = server_of(&pressed) {
         pause(server).await;
      }
   }
}
