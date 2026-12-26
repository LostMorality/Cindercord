use std::{
   cell::RefCell,
   collections::HashMap,
};

mod dialog;
mod servers;

use dialog::Editor;
use exports::sunbird::plugin::ui_handler::Event as UiEvent;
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
      call,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_menu_action,
      current_place,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   MenusKind,
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

const ROW: &str = "vc-duplicate-category";
const LABEL: &str = "Duplicate Category";
/// How long a server just read from the cache is left alone.
const RETRY_MS: u64 = 5_000;
const NAME_MAX: usize = 100;
const GONE: &str = "The original category no longer exists.";
const FAILED: &str = "Could not create the category. Check your permissions and try again.";
const UNREAD: &str = "The original category's permissions could not be read. Try again, or turn off Copy \
                      Permissions.";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Menu,
   Gateway,
   /// Reads one server from the cache.
   Load,
   /// Reads every server from the cache.
   LoadAll,
   Dialog,
   Name,
   Copy,
   Cancel,
   Create,
}

#[derive(Default)]
struct State {
   servers:   servers::Servers,
   /// The servers being read, and whether events changed them meanwhile.
   loading:   HashMap<u64, bool>,
   /// Goes up with every account switch, so reads for the last one are dropped.
   account:   u64,
   tried:     HashMap<u64, u64>,
   editor:    Option<Editor>,
   opened:    u64,
   _action:   Option<Action>,
   _menu:     Vec<Listener>,
   _gateway:  Vec<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Whether the row shows on `channel`, reading its server first when the
/// plugin doesn't know it yet, or doesn't know what Discord says is a
/// `category`. Discord asks again while the menu is open.
fn shows_on(channel: u64, category: bool) -> bool {
   let Some(user) = current_user() else {
      return false;
   };
   if let Some(server) = current_place().guild {
      let wanted = STATE.with_borrow_mut(|state| {
         let tried = state.tried.get(&server).copied().unwrap_or(0);
         let missing = category
            && state
               .servers
               .category(channel)
               .is_none_or(|(_, known)| known.overwrites.is_none());
         (missing || state.servers.wants(server))
            && now().saturating_sub(tried) >= RETRY_MS
            && state.start_loading(server)
      });
      if wanted {
         defer(Hook::Load.into(), server);
      }
   }
   STATE.with_borrow(|state| state.servers.can_manage(channel, user, now()))
}

impl State {
   /// `false` when `server` is being read already.
   fn start_loading(&mut self, server: u64) -> bool {
      if self.loading.contains_key(&server) {
         return false;
      }
      self.loading.insert(server, false);
      true
   }
}

async fn load(server: u64) {
   let account = STATE.with_borrow(|state| state.account);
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
   let mut ids = servers::ids().await.unwrap_or_else(|err| {
      write(Level::Warn, &format!("reading the servers: {err}"));
      Vec::new()
   });
   let open = current_place().guild;
   ids.sort_by_key(|id| Some(*id) != open);
   for id in ids {
      if STATE.with_borrow_mut(|state| {
         state.account == account && state.servers.wants(id) && state.start_loading(id)
      }) {
         load(id).await;
      }
   }
}

fn open(category: u64) {
   let Some(name) = STATE.with_borrow_mut(|state| {
      let name = state.servers.category(category)?.1.name.clone();
      state.opened += 1;
      // The old dialog goes before the new one, whose events have its tags.
      state.editor = None;
      Some(name)
   }) else {
      return;
   };
   let serial = STATE.with_borrow(|state| state.opened);
   match Editor::open(serial, category, &name) {
      Ok(editor) => STATE.with_borrow_mut(|state| state.editor = Some(editor)),
      Err(err) => write(Level::Error, &format!("no dialog: {}", err.name())),
   }
}

/// `text` without the space JavaScript's `trim` takes off its ends.
pub fn trim(text: &str) -> &str {
   text.trim_matches(|letter: char| {
      letter == '\u{FEFF}' || (letter.is_whitespace() && letter != '\u{85}')
   })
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

/// The server and the request body for a copy of `category`, or why there is
/// none.
fn request(category: u64, name: &str, copy: bool) -> Result<(u64, String), &'static str> {
   STATE.with_borrow(|state| {
      let (server, source) = state.servers.category(category).ok_or(GONE)?;
      let overwrites = if copy {
         source
            .overwrites
            .as_ref()
            .ok_or(UNREAD)?
            .iter()
            .map(|one| {
               format!(
                  r#"{{"id":"{}","type":{},"allow":"{}","deny":"{}"}}"#,
                  one.id, one.kind, one.allow, one.deny
               )
            })
            .collect::<Vec<_>>()
            .join(",")
      } else {
         String::new()
      };
      Ok((
         server,
         format!(
            r#"{{"name":{},"type":4,"permission_overwrites":[{overwrites}]}}"#,
            quote(name)
         ),
      ))
   })
}

async fn post(category: u64, name: &str, copy: bool) -> Result<(), &'static str> {
   let (server, body) = request(category, name, copy).inspect_err(|reason| {
      write(Level::Error, &format!("Failed to create category: {reason}"));
   })?;
   let sent = send(Write {
      method: WriteMethod::Post,
      path:   format!("/guilds/{server}/channels"),
      body:   Some(body),
   })
   .await;
   match sent {
      Ok(response) if (200..300).contains(&response.status) => Ok(()),
      Ok(response) => {
         write(
            Level::Error,
            &format!("Failed to create category: HTTP {}", response.status),
         );
         Err(FAILED)
      },
      Err(err) => {
         write(Level::Error, &format!("Failed to create category: {}", err.name()));
         Err(FAILED)
      },
   }
}

async fn create() {
   let Some((serial, category, name, copy)) = with_editor(Editor::start_saving).flatten() else {
      return;
   };
   let sent = post(category, &name, copy).await;
   STATE.with_borrow_mut(|state| {
      if state.editor.as_ref().is_some_and(|editor| editor.serial == serial) {
         match sent {
            Ok(()) => state.editor = None,
            Err(reason) => {
               if let Some(editor) = &mut state.editor {
                  editor.fail(reason);
               }
            },
         }
      }
   });
   if sent.is_ok() {
      show(ToastKind::Success, "Category created.");
   }
}

/// A toast that looks like `kind`, or a plain one where the client has no others.
fn show(kind: ToastKind, text: &str) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

fn with_editor<T>(run: impl FnOnce(&mut Editor) -> T) -> Option<T> {
   STATE.with_borrow_mut(|state| state.editor.as_mut().map(run))
}

/// Listens for the category menu's rows and presses, `None` where the host
/// has no such menu.
fn listen_menu() -> Option<Vec<Listener>> {
   [MenusKind::Rows, MenusKind::Pressed]
      .into_iter()
      .map(|kind| {
         listen(
            Hook::Menu.into(),
            Surface::Menus.name(),
            kind.name(),
            r#"{"target":"category"}"#,
         )
         .ok()
      })
      .collect()
}

fn plain_row() -> Option<Action> {
   add_menu_action(Hook::Menu.into(), MenuTarget::Channel, &MenuAction {
      row:         Choice {
         label:  LABEL.to_owned(),
         icon:   None,
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   })
   .inspect_err(|err| {
      write(
         Level::Error,
         &format!("Could not add category menu item: {}", err.name()),
      );
   })
   .ok()
}

fn menu_channel(payload: &str) -> Option<u64> {
   Value::parse(payload)?
      .get("context")?
      .get("channel_id")?
      .unsigned()
}

struct DuplicateCategory;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_write, surfaces],
   tags: Hook,
   description: "Adds an option to duplicate a category with the same permissions.",
   version: "1.0.1",
   author: "lethied",
   min_sunbird: "2026.12.25.1200",
)]
impl Plugin for DuplicateCategory {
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
         Event::ChannelCreate.name(),
         Event::ChannelUpdate.name(),
         Event::ChannelDelete.name(),
      ]
      .into_iter()
      .filter_map(|event| {
         subscribe(Hook::Gateway.into(), event, all)
            .inspect_err(|err| write(Level::Warn, &format!("no {event}: {}", err.name())))
            .ok()
      })
      .collect();
      let menu = listen_menu();
      let action = if menu.is_none() { plain_row() } else { None };
      STATE.with_borrow_mut(|state| {
         state._gateway = gateway;
         state._menu = menu.unwrap_or_default();
         state._action = action;
      });
      defer(Hook::LoadAll.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Load => load(id).await,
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
         state.editor = None;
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

   fn surface_filter(_tag: Hook, _area: String, kind: String, payload: String) -> Option<String> {
      if kind != MenusKind::Rows.name() || !shows_on(menu_channel(&payload)?, true) {
         return None;
      }
      Some(format!(
         r#"[{{"id":"{ROW}","label":"{LABEL}","after":"edit-category","group":["edit-channel","edit-category"]}}]"#
      ))
   }

   async fn surface_event(_tag: Hook, _area: String, kind: String, payload: String) {
      if kind == MenusKind::Pressed.name()
         && let Some(category) = menu_channel(&payload)
      {
         open(category);
      }
   }

   fn menu_action_visible(_tag: Hook, target: MenuTarget, id: u64) -> bool {
      target == MenuTarget::Channel && shows_on(id, false)
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      open(id);
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      match (tag, event) {
         (Hook::Name, UiEvent::Input(text)) => {
            with_editor(|editor| editor.rename(text));
         },
         (Hook::Name, UiEvent::Submit(_)) | (Hook::Create, UiEvent::Press) => create().await,
         (Hook::Copy, UiEvent::Press) => {
            with_editor(|editor| editor.set_copy(!editor.copies()));
         },
         (Hook::Copy, UiEvent::Toggled(on)) => {
            with_editor(|editor| editor.set_copy(on));
         },
         (Hook::Cancel, UiEvent::Press) => {
            STATE.with_borrow_mut(|state| {
               if state.editor.as_ref().is_some_and(|editor| !editor.saving()) {
                  state.editor = None;
               }
            });
         },
         (Hook::Dialog, UiEvent::Dismissed) => {
            STATE.with_borrow_mut(|state| state.editor = None);
         },
         _ => {},
      }
   }
}
