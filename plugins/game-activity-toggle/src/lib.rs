use std::cell::{
   Cell as Flag,
   RefCell,
};

use exports::sunbird::plugin::ui_handler;
use sunbird::plugin::{
   discord::get,
   discord_write::{
      Write,
      WriteMethod,
      send,
      set_game_activity,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Checkbox,
      Choice,
      Component,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Space,
      Stack,
      UiError,
      add_menu_action,
      mount,
      open_button_menu,
      toast,
   },
};
use sunbird_sdk::{
   ComposerKind,
   Event,
   MenusKind,
   Slot,
   Surface,
   USER_SETTINGS,
   UserSettings,
};

// Vencord's gameActivityToggle icon.
const GAMEPAD: &str =
   "M3.06 20.4q-1.53 0-2.37-1.065T.06 16.74l1.26-9q.27-1.8 1.605-2.97T6.06 3.6h11.88q1.8 0 3.135 1.17t1.605 2.97l1.26 9q.21 1.53-.63 2.595T20.94 20.4q-.63 0-1.17-.225T18.78 19.5l-2.7-2.7H7.92l-2.7 2.7q-.45.45-.99.675t-1.17.225Zm14.94-7.2q.51 0 .855-.345T19.2 12q0-.51-.345-.855T18 10.8q-.51 0-.855.345T16.8 12q0 .51.345 .855T18 13.2Zm-2.4-3.6q.51 0 .855-.345T16.8 8.4q0-.51-.345-.855T15.6 7.2q-.51 0-.855.345T14.4 8.4q0 .51.345 .855T15.6 9.6ZM6.9 13.2h1.8v-2.1h2.1v-1.8h-2.1v-2.1h-1.8v2.1h-2.1v1.8h2.1v2.1Z";
/// The slash and the gap cut around it, in the current and in the pre-redesign
/// style.
const SLASH: &str = "M22.7 2.7a1 1 0 0 0-1.4-1.4l-20 20a1 1 0 1 0 1.4 1.4Z";
const GAP: &str = "M23.27 4.73 19.27 .73 -.27 20.27 3.73 24.27Z";
const OLD_SLASH: &str = "M23 2.27 21.73 1 1 21.73 2.27 23 23 2.27Z";
const OLD_GAP: &str = "M23.27 4.54 19.46.73 .73 19.46 4.54 23.27 23.27 4.54Z";
const SHARE_SPOTIFY: &str = "Share Spotify Activity";
/// Discord writes its cache every 2.5 s or so (3.8 s at the 90th
/// percentile), so a read sooner than this after a setting change can still
/// hold the old value.
const CACHE_LAG_MS: u32 = 5000;
/// Discord's gateway event for a change to the account's connections.
const CONNECTIONS_UPDATE: &str = "USER_CONNECTIONS_UPDATE";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hook {
   Press,
   Refresh,
   Connections,
   Spotify,
   Rows,
   Pressed,
   /// A right click on the button, and the menu it opens.
   Context,
   Menu,
   /// The menu's row for a linked account, by its index.
   Share(u32),
}

impl Hook {
   const PLAIN: [Self; 8] = [
      Self::Press,
      Self::Refresh,
      Self::Connections,
      Self::Spotify,
      Self::Rows,
      Self::Pressed,
      Self::Context,
      Self::Menu,
   ];
}

impl From<Hook> for u32 {
   fn from(hook: Hook) -> Self {
      match hook {
         Hook::Press => 0,
         Hook::Refresh => 1,
         Hook::Connections => 2,
         Hook::Spotify => 3,
         Hook::Rows => 4,
         Hook::Pressed => 5,
         Hook::Context => 6,
         Hook::Menu => 7,
         Hook::Share(index) => 8 + index,
      }
   }
}

impl TryFrom<u32> for Hook {
   type Error = ();

   fn try_from(tag: u32) -> Result<Self, ()> {
      Ok(match tag.checked_sub(8) {
         Some(index) => Self::Share(index),
         None => Self::PLAIN[tag as usize],
      })
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "oldIcon",
      title = "Old Icon",
      description = "Use the old icon style before Discord icon redesign",
      default = false
   )]
   old_icon: bool,
}

/// A Spotify account linked to this one.
#[derive(Clone)]
struct Spotify {
   id:    String,
   name:  String,
   /// Whether its listening shows as activity.
   shown: bool,
}

/// The menu open over the button.
struct Menu {
   /// Its rows, each with the id of the account it was drawn for, which the
   /// accounts can change under.
   rows:  Vec<(String, Node)>,
   _root: Node,
   _menu: Mounted,
}

#[derive(Default)]
struct State {
   button:         Option<(Node, Mounted)>,
   hooks:          Vec<Subscription>,
   menu:           Option<Action>,
   listeners:      Vec<Listener>,
   opened:         Option<Menu>,
   /// The accounts the plain submenu's rows were last drawn for.
   listed:         Vec<String>,
   _context:       Option<Listener>,
   spotify:        Vec<Spotify>,
   /// Bumped by each connection change, so a list read that started before one
   /// is dropped.
   spotify_writes: u32,
}

thread_local! {
   /// Whether others see what the account plays, as last read or written.
   static SHOWN: Flag<bool> = const { Flag::new(true) };
   /// True while a setting change is in flight.
   static IN_FLIGHT: Flag<bool> = const { Flag::new(false) };
   /// Monotonic counter bumped on each write, paired with `SETTLING` so
   /// `refresh` ignores stale cache reads until Discord flushes its cache
   /// without blocking an immediate second press.
   static WRITE_SEQ: Flag<u32> = const { Flag::new(0) };
   static SETTLING: Flag<bool> = const { Flag::new(false) };
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The gamepad, slashed and red (like Vencord's) while activity is hidden.
fn button(shown: bool) -> Component {
   let old = Options::load().old_icon;
   // Vencord's old icon keeps the gamepad its normal color when hidden.
   let (label, style) = if shown {
      ("Disable Game Activity", ButtonStyle::Icon)
   } else if old {
      ("Enable Game Activity", ButtonStyle::Icon)
   } else {
      ("Enable Game Activity", ButtonStyle::Danger)
   };
   let (slash, gap) = if old {
      (OLD_SLASH, OLD_GAP)
   } else {
      (SLASH, GAP)
   };
   let svg = if shown {
      format!(
         r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{GAMEPAD}"/></svg>"#
      )
   } else if old {
      format!(
         r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><mask id="gap"><rect fill="#fff" width="24" height="24"/><path d="{gap}"/></mask><path class="status-danger" fill="#f23f43" d="{slash}"/><path mask="url(#gap)" d="{GAMEPAD}"/></svg>"##
      )
   } else {
      format!(
         r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><mask id="gap"><rect fill="#fff" width="24" height="24"/><path d="{gap}"/></mask><path d="{slash}"/><path mask="url(#gap)" d="{GAMEPAD}"/></svg>"##
      )
   };
   Component::Button(Button {
      label: label.to_owned(),
      icon: Some(Icon::Svg(svg)),
      style,
      active: false,
      disabled: false,
   })
}

fn redraw() {
   draw(SHOWN.get());
}

/// Redraws from the copy of the setting in Discord's cache.
async fn refresh() {
   if IN_FLIGHT.get() || SETTLING.get() {
      return;
   }
   let Ok(rows) = sql(USER_SETTINGS.to_owned(), Vec::new()).await else {
      return;
   };
   let Some(Cell::Blob(proto)) = rows.rows.first().and_then(|row| row.first()) else {
      return;
   };
   // A press may have written while the cache was read.
   if IN_FLIGHT.get() || SETTLING.get() {
      return;
   }
   draw(
      UserSettings::new(proto)
         .shows_current_game()
         .unwrap_or(true),
   );
}

fn draw(shown: bool) {
   SHOWN.set(shown);
   STATE.with_borrow(|state| {
      if let Some((node, _)) = &state.button {
         let _ = node.update(&button(shown));
      }
   });
}

/// Rereads the account's Spotify connections that are still linked.
async fn load_spotify() {
   let writes = STATE.with_borrow(|state| state.spotify_writes);
   let response = match get("/users/@me/connections".to_owned()).await {
      Ok(response) if (200..300).contains(&response.status) => response,
      Ok(response) => {
         write(
            Level::Info,
            &format!("connections: HTTP {}", response.status),
         );
         return;
      },
      Err(err) => {
         write(Level::Info, &format!("connections: {err:?}"));
         return;
      },
   };
   let Some(list) = Value::parse(&response.body) else {
      return;
   };
   let spotify = list
      .items()
      .into_iter()
      .filter(|account| {
         account.get("type").and_then(|kind| kind.text()).as_deref() == Some("spotify")
            && !account
               .get("revoked")
               .and_then(|revoked| revoked.boolean())
               .unwrap_or(false)
      })
      .filter_map(|account| {
         Some(Spotify {
            id:    account.get("id")?.text()?,
            name:  account
               .get("name")
               .and_then(|name| name.text())
               .unwrap_or_default(),
            shown: account
               .get("show_activity")
               .and_then(|shown| shown.boolean())
               .unwrap_or(true),
         })
      })
      .collect();
   STATE.with_borrow_mut(|state| {
      if state.spotify_writes == writes {
         state.spotify = spotify;
      }
   });
}

/// A row's label for `account`, which names it only beside others.
fn spotify_label(account: &Spotify, single: bool) -> String {
   if single {
      SHARE_SPOTIFY.to_owned()
   } else {
      format!("{SHARE_SPOTIFY} ({})", account.name)
   }
}

/// The plain submenu's rows, one per linked account.
fn spotify_rows() -> Vec<Choice> {
   STATE.with_borrow_mut(|state| {
      state.listed = state.spotify.iter().map(|account| account.id.clone()).collect();
      let single = state.spotify.len() == 1;
      state
         .spotify
         .iter()
         .map(|account| {
            Choice {
               label:  spotify_label(account, single),
               icon:   None,
               danger: false,
            }
         })
         .collect()
   })
}

/// The `menus` surface's rows, a checkbox per linked account.
fn surface_rows() -> String {
   STATE.with_borrow(|state| {
      let single = state.spotify.len() == 1;
      let rows = state
         .spotify
         .iter()
         .map(|account| {
            format!(
               r#"{{"id":{},"label":{},"checked":{}}}"#,
               account.id.to_json(),
               spotify_label(account, single).to_json(),
               account.shown
            )
         })
         .collect::<Vec<_>>();
      format!("[{}]", rows.join(","))
   })
}

/// Whether a `menus` surface payload is about the signed-in account.
fn on_self(payload: &Value) -> bool {
   let user = payload
      .get("context")
      .and_then(|context| context.get("user_id"))
      .and_then(|id| id.unsigned());
   user.is_some() && user == current_user()
}

/// Adds the rows through the `menus` surface, which draws checkboxes.
fn listen_rows() -> Result<Vec<Listener>, UiError> {
   let menus = Surface::Menus.name();
   let options = r#"{"target":"user"}"#;
   Ok(vec![
      listen(Hook::Rows.into(), menus, MenusKind::Rows.name(), options)?,
      listen(
         Hook::Pressed.into(),
         menus,
         MenusKind::Pressed.name(),
         options,
      )?,
   ])
}

fn share_box(account: &Spotify, single: bool) -> Checkbox {
   Checkbox {
      label:   spotify_label(account, single),
      checked: account.shown,
   }
}

/// Opens the linked accounts' checkboxes over the button.
fn open_menu() -> Result<(), UiError> {
   STATE.with_borrow_mut(|state| {
      let single = state.spotify.len() == 1;
      if state.spotify.is_empty() {
         return Ok(());
      }
      let root = Node::create(
         Hook::Menu.into(),
         &Component::Column(Stack {
            gap:   Space::None,
            align: Align::Stretch,
            wrap:  false,
         }),
      )?;
      let mut rows = Vec::new();
      for (index, account) in (0..).zip(&state.spotify) {
         let row = Node::create_checkbox(Hook::Share(index).into(), &share_box(account, single))?;
         root.insert(&row, None);
         rows.push((account.id.clone(), row));
      }
      let (_, button) = state.button.as_ref().ok_or(UiError::Failed)?;
      let menu = open_button_menu(button, &root)?;
      state.opened = Some(Menu {
         rows,
         _root: root,
         _menu: menu,
      });
      Ok(())
   })
}

/// Shows account `id` in the open menu as it is now.
fn redraw_share(id: &str) {
   STATE.with_borrow(|state| {
      if let Some(menu) = &state.opened
         && let Some(account) = state.spotify.iter().find(|account| account.id == id)
         && let Some((_, row)) = menu.rows.iter().find(|(held, _)| held == id)
      {
         let _ = row.update_checkbox(&share_box(account, state.spotify.len() == 1));
      }
   });
}

fn add_plain_menu() -> Option<Action> {
   let share = || {
      Choice {
         label:  SHARE_SPOTIFY.to_owned(),
         icon:   None,
         danger: false,
      }
   };
   add_menu_action(Hook::Spotify.into(), MenuTarget::User, &MenuAction {
      row:         share(),
      priority:    0,
      conditional: true,
      children:    vec![share()],
   })
   .map_err(|err| {
      write(
         Level::Info,
         &format!("no Spotify row on people: {}", err.name()),
      )
   })
   .ok()
}

/// Flips whether Spotify account `id`, if still linked, shows as activity, as Discord's
/// own `setShowActivity` does.
async fn toggle_spotify(id: &str) {
   let account =
      STATE.with_borrow(|state| state.spotify.iter().find(|account| account.id == id).cloned());
   let Some(account) = account else {
      return;
   };
   let show = !account.shown;
   STATE.with_borrow_mut(|state| state.spotify_writes = state.spotify_writes.wrapping_add(1));
   let result = send(Write {
      method: WriteMethod::Patch,
      path:   format!("/users/@me/connections/spotify/{}", account.id),
      body:   Some(format!(r#"{{"show_activity":{show}}}"#)),
   })
   .await;
   match result {
      Ok(response) if (200..300).contains(&response.status) => {
         // The update takes a while to come back, so show it now.
         STATE.with_borrow_mut(|state| {
            if let Some(local) = state
               .spotify
               .iter_mut()
               .find(|local| local.id == account.id)
            {
               local.shown = show;
            }
         });
      },
      Ok(response) => {
         toast(&format!(
            "Could not change Spotify activity (HTTP {})",
            response.status
         ))
      },
      Err(err) => toast(&format!("Could not change Spotify activity ({err:?})")),
   }
}

struct GameActivityToggle;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [discord_write, gateway, surfaces],
   description: "Adds a button next to the mic and deafen button to toggle game activity. Right click it, or yourself, to toggle Spotify activity (Desktop)",
   version: "1.3.0",
   author: "yeongaori",
   platform: "desktop",
   // The first loader with the set-game-activity WIT function.
   min_sunbird: "2026.12.14.1516",
   tags: Hook,
)]
impl Plugin for GameActivityToggle {
   async fn init() -> Result<(), String> {
      let node = Node::create(Hook::Press.into(), &button(true))?;
      let mounted = mount(Slot::AccountActions.name(), &node)?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      // Builds without USER_SETTINGS_PROTO_UPDATE only catch outside changes at
      // READY.
      let mut hooks: Vec<Subscription> = [Event::Ready, Event::UserSettingsProtoUpdate]
         .into_iter()
         .filter_map(|event| subscribe(Hook::Refresh.into(), event.name(), all).ok())
         .collect();
      match subscribe(Hook::Connections.into(), CONNECTIONS_UPDATE, all) {
         Ok(hook) => hooks.push(hook),
         Err(err) => {
            write(
               Level::Info,
               &format!("{CONNECTIONS_UPDATE} is not tracked: {err:?}"),
            )
         },
      }
      let (listeners, menu) = match listen_rows() {
         Ok(listeners) => (listeners, None),
         Err(err) => {
            write(
               Level::Info,
               &format!("user menu surface: {}; using a plain row", err.name()),
            );
            (Vec::new(), add_plain_menu())
         },
      };
      STATE.with_borrow_mut(|state| {
         state.button = Some((node, mounted));
         state.hooks = hooks;
         state.menu = menu;
         state.listeners = listeners;
         state._context = listen(
            Hook::Context.into(),
            Surface::Composer.name(),
            ComposerKind::ButtonContext.name(),
            r#"{"place":"account"}"#,
         )
         .ok();
      });
      refresh().await;
      load_spotify().await;
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw();
   }

   async fn gateway_event(tag: Hook, _payload: &Payload) {
      if tag == Hook::Connections {
         load_spotify().await;
      } else {
         refresh().await;
         if tag == Hook::Refresh {
            load_spotify().await;
         }
      }
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      match (tag, &event) {
         (Hook::Share(index), ui_handler::Event::Toggled(_)) => {
            let id = STATE.with_borrow(|state| {
               let (id, _) = state.opened.as_ref()?.rows.get(usize::try_from(index).ok()?)?;
               Some(id.clone())
            });
            if let Some(id) = id {
               toggle_spotify(&id).await;
               redraw_share(&id);
            }
            return;
         },
         (Hook::Menu, ui_handler::Event::Dismissed) => {
            STATE.with_borrow_mut(|state| state.opened = None);
            return;
         },
         _ => {},
      }
      if !matches!(event, ui_handler::Event::Press) || IN_FLIGHT.replace(true) {
         return;
      }
      let prev = SHOWN.get();
      let show = !prev;
      draw(show);
      let written = match set_game_activity(show).await {
         Ok(()) => {
            let seq = WRITE_SEQ.get().wrapping_add(1);
            WRITE_SEQ.set(seq);
            SETTLING.set(true);
            Some(seq)
         },
         Err(err) => {
            draw(prev);
            toast(&format!("Could not change game activity ({err})"));
            None
         },
      };
      IN_FLIGHT.set(false);
      if let Some(seq) = written {
         sleep(CACHE_LAG_MS).await;
         if WRITE_SEQ.get() == seq {
            SETTLING.set(false);
            refresh().await;
         }
      } else if !SETTLING.get() {
         refresh().await;
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::Rows {
         return None;
      }
      on_self(&Value::parse(&payload)?).then(surface_rows)
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag == Hook::Context {
         let mouse = Value::parse(&payload).and_then(|press| press.get("mouse")?.text());
         if mouse.as_deref() == Some("right")
            && let Err(err) = open_menu()
         {
            write(Level::Info, &format!("no Spotify menu: {}", err.name()));
         }
         return;
      }
      if tag != Hook::Pressed {
         return;
      }
      let Some(pressed) = Value::parse(&payload).filter(on_self) else {
         return;
      };
      let Some(account) = pressed.get("id").and_then(|id| id.text()) else {
         return;
      };
      toggle_spotify(&account).await;
   }

   fn menu_action_visible(_tag: Hook, target: MenuTarget, id: u64) -> bool {
      target == MenuTarget::User
         && current_user() == Some(id)
         && STATE.with_borrow(|state| !state.spotify.is_empty())
   }

   fn menu_children(_tag: Hook, target: MenuTarget, _id: u64) -> Vec<Choice> {
      if target == MenuTarget::User {
         spotify_rows()
      } else {
         Vec::new()
      }
   }

   async fn menu_action(_tag: Hook, child: Option<u32>, target: MenuTarget, id: u64) {
      if target != MenuTarget::User || current_user() != Some(id) {
         return;
      }
      let account = STATE.with_borrow(|state| {
         match child {
            Some(child) => state.listed.get(usize::try_from(child).ok()?).cloned(),
            None => state.spotify.first().map(|account| account.id.clone()),
         }
      });
      if let Some(account) = account {
         toggle_spotify(&account).await;
      }
   }
}
