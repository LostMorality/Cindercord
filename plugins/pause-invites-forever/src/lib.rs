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
   log::{
      Level,
      write,
   },
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_menu_action,
   },
};
use sunbird_sdk::Event;

/// Discord's name for the switch the original adds its link under.
const PAUSE: &str = "Pause Invites";
const INDEFINITELY: &str = "Pause Indefinitely.";
/// How long a server just read from the cache is left alone.
const RETRY_MS: u64 = 5_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Menu,
   Gateway,
   /// Reads one server from the cache.
   Load,
   /// Reads every server from the cache.
   LoadAll,
}

#[derive(Default)]
struct State {
   servers:  servers::Servers,
   /// The servers being read, and whether events changed them meanwhile.
   loading:  HashMap<u64, bool>,
   tried:    HashMap<u64, u64>,
   /// Goes up with every account switch, so reads for the last one are dropped.
   account:  u64,
   _action:  Option<Action>,
   _gateway: Vec<Subscription>,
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

struct PauseInvitesForever;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_write],
   tags: Hook,
   description: "Brings back the option to pause invites indefinitely that stupit Discord removed.",
   version: "1.0.0",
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
      let action = add_menu_action(Hook::Menu.into(), MenuTarget::Guild, &MenuAction {
         row:         choice(PAUSE),
         priority:    0,
         conditional: true,
         children:    vec![choice(INDEFINITELY)],
      })
      .map_err(|err| format!("no server menu row: {}", err.name()))?;
      STATE.with_borrow_mut(|state| {
         state._gateway = gateway;
         state._action = Some(action);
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
      let Some(user) = current_user().filter(|_| target == MenuTarget::Guild) else {
         return false;
      };
      STATE.with_borrow_mut(|state| {
         let tried = state.tried.get(&id).copied().unwrap_or(0);
         if now().saturating_sub(tried) >= RETRY_MS && state.start_loading(id) {
            defer(Hook::Load.into(), id);
         }
         state.servers.can_pause(id, user, now())
      })
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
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
}
