//! Port of Equicord's CopyProfileColors.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/copyProfileColors

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Route,
      get,
      observe,
   },
   entities::Body,
   host::current_user,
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
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_menu_action,
      copy,
      current_place,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   ProfileKind,
   ProfileOp,
   Surface,
   ToJson as _,
};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M17,4H15.82A3,3,0,0,0,13,2H11A3,3,0,0,0,8.18,4H7A3,3,0,0,0,4,7V19a3,3,0,0,0,3,3H17a3,3,0,0,0,3-3V7A3,3,0,0,0,17,4ZM10,5a1,1,0,0,1,1-1h2a1,1,0,0,1,1,1V6H10Zm8,14a1,1,0,0,1-1,1H7a1,1,0,0,1-1-1V7A1,1,0,0,1,7,6H8V7A1,1,0,0,0,9,8h6a1,1,0,0,0,1-1V6h1a1,1,0,0,1,1,1Z"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Profile,
   Saved,
   CopyColors,
   CopyServerColors,
   MoreMenu,
}

/// The rows' ids and labels, in the profile's More menu as in the menu on a
/// person.
const COPY: (&str, &str) = ("CopyProfileColors", "Copy Profile Colors");
const COPY_SERVER: (&str, &str) = ("CopyServerProfileColors", "Copy Server Profile Colors");

/// A profile's primary and accent color, or `None` for a profile without them.
type Colors = Option<(u64, u64)>;

#[derive(Default)]
struct State {
   /// The colors of each profile Discord loaded, by user and, for a server
   /// profile, server.
   profiles:  HashMap<(u64, Option<u64>), Colors>,
   actions:   Vec<Action>,
   observers: Vec<Interceptor>,
   listeners: Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn theme_colors(profile: &Value) -> Colors {
   let colors = profile.get("theme_colors")?.items();
   Some((colors.first()?.unsigned()?, colors.get(1)?.unsigned()?))
}

fn remember(user: u64, body: &Value) {
   STATE.with_borrow_mut(|state| {
      if let Some(profile) = body.get("user_profile") {
         state.profiles.insert((user, None), theme_colors(&profile));
      }
      if let Some(profile) = body.get("guild_member_profile")
         && let Some(guild) = profile.get("guild_id").and_then(|id| id.unsigned())
      {
         state
            .profiles
            .insert((user, Some(guild)), theme_colors(&profile));
      }
   });
   refresh(user);
}

/// Has the host ask for `user`'s rows again, which it keeps meanwhile.
fn refresh(user: u64) {
   if STATE.with_borrow(|state| !state.listeners.is_empty()) {
      // Refused only where the More menu takes no rows.
      let _ = call(
         Surface::Profile.name(),
         ProfileOp::Refresh.name(),
         &format!("{{\"user\":\"{user}\"}}"),
      );
   }
}

/// Keeps the colors the user just saved on a profile of their own, whose
/// answer is that profile alone.
fn remember_saved(path: &str, profile: &Value) {
   let Some(user) = current_user() else {
      return;
   };
   if profile.get("theme_colors").is_none() {
      return;
   }
   let guild = match path.strip_prefix("/guilds/") {
      Some(rest) => {
         let Some(guild) = rest.split('/').next().and_then(|id| id.parse().ok()) else {
            return;
         };
         Some(guild)
      },
      None => None,
   };
   STATE.with_borrow_mut(|state| {
      state.profiles.insert((user, guild), theme_colors(profile));
   });
   refresh(user);
}

fn known(user: u64, guild: Option<u64>) -> Option<Colors> {
   STATE.with_borrow(|state| state.profiles.get(&(user, guild)).copied())
}

/// Reads a profile Discord has not loaded since the plugin started.
async fn load(user: u64) -> Result<(), String> {
   let mut path = format!("/users/{user}/profile?with_mutual_guilds=false");
   if let Some(guild) = current_place().guild {
      path.push_str(&format!("&guild_id={guild}"));
   }
   let response = get(path).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   let body = Value::parse(&response.body).ok_or("the profile is not JSON")?;
   remember(user, &body);
   Ok(())
}

async fn copy_colors(user: u64, guild: Option<u64>) {
   if known(user, guild).is_none()
      && let Err(err) = load(user).await
   {
      write(
         Level::Error,
         &format!("Failed to get profile colors: {err}"),
      );
   }
   let Some((primary, secondary)) = known(user, guild).flatten() else {
      toast("No profile colors found!");
      return;
   };
   copy(&format!(
      "Primary-color #{primary:06x}, Secondary-Color #{secondary:06x}"
   ));
   toast("Profile colors copied to clipboard!");
}

fn add_row(hook: Hook, label: &str) -> Result<Action, String> {
   let action = MenuAction {
      row:         Choice {
         label:  label.to_owned(),
         icon:   Some(Icon::Svg(ICON.to_owned())),
         danger: false,
      },
      priority:    0,
      conditional: hook == Hook::CopyServerColors,
      children:    Vec::new(),
   };
   add_menu_action(hook.into(), MenuTarget::User, &action).map_err(|err| err.name().to_owned())
}

fn has_server_colors(user: u64) -> bool {
   current_place()
      .guild
      .is_some_and(|guild| known(user, Some(guild)).flatten().is_some())
}

/// The same rows in a profile's More menu, where the host has one to add to.
fn add_profile_rows() -> Vec<Listener> {
   let mut held = Vec::new();
   for kind in [ProfileKind::OverflowRows, ProfileKind::Pressed] {
      match listen(Hook::MoreMenu.into(), Surface::Profile.name(), kind.name(), "null") {
         Ok(listener) => held.push(listener),
         Err(err) => {
            write(
               Level::Warn,
               &format!("no rows in the profile's More menu: {}", err.name()),
            );
            return Vec::new();
         },
      }
   }
   held
}

async fn run(row: Hook, user: u64) {
   match row {
      Hook::CopyColors => copy_colors(user, None).await,
      Hook::CopyServerColors => {
         if let Some(guild) = current_place().guild {
            copy_colors(user, Some(guild)).await;
         }
      },
      Hook::Profile | Hook::Saved | Hook::MoreMenu => {},
   }
}

struct CopyProfileColors;

#[sunbird_sdk::plugin(
   tags: Hook,
   grants: [discord_read, surfaces],
   description: "A plugin to copy people's profile gradient colors to clipboard.",
   version: "1.0.1",
   min_sunbird: "2026.12.25.1200",
   author: "Crxa, Cortex, gir0fa",
   platform: "desktop",
)]
impl Plugin for CopyProfileColors {
   async fn init() -> Result<(), String> {
      let actions = vec![
         add_row(Hook::CopyColors, COPY.1)?,
         add_row(Hook::CopyServerColors, COPY_SERVER.1)?,
      ];
      let own_server_profile = Endpoint::Path(Pattern {
         prefix: "/guilds/".to_owned(),
         suffix: Some("/profile/@me".to_owned()),
      });
      let observers = [
         (Hook::Profile, Method::Get, Api::Profile.into()),
         (Hook::Saved, Method::Patch, Api::Profile.into()),
         (Hook::Saved, Method::Patch, own_server_profile),
      ]
      .into_iter()
      .map(|(hook, method, endpoint)| {
         observe(hook.into(), &Route {
            method: Some(method),
            endpoint,
         })
      })
      .collect();
      let listeners = add_profile_rows();
      STATE.with_borrow_mut(|state| {
         state.actions = actions;
         state.observers = observers;
         state.listeners = listeners;
      });
      Ok(())
   }

   async fn discord_response(tag: Hook, request: Request, status: u16, body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      let Some(body) = body.json() else {
         return;
      };
      if tag == Hook::Saved {
         remember_saved(&request.path, &body);
      } else if let Some(user) = request.user {
         remember(user, &body);
      }
   }

   fn menu_action_visible(tag: Hook, _target: MenuTarget, id: u64) -> bool {
      tag == Hook::CopyColors || has_server_colors(id)
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      run(tag, id).await;
   }

   fn surface_filter(_tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      let user = Value::parse(&payload)?.get("user")?.unsigned()?;
      let mut rows = vec![COPY];
      if has_server_colors(user) {
         rows.push(COPY_SERVER);
      }
      let rows = rows
         .iter()
         .map(|(id, label)| {
            format!(
               r#"{{"id":"{id}","label":"{label}","icon":{}}}"#,
               ICON.to_json()
            )
         })
         .collect::<Vec<_>>();
      Some(format!("[{}]", rows.join(",")))
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      let text = |key| json.get(key).and_then(|value| value.text());
      if text("what").as_deref() != Some("overflow") {
         return;
      }
      let Some(user) = json.get("user").and_then(|user| user.unsigned()) else {
         return;
      };
      match text("id").as_deref() {
         Some(id) if id == COPY.0 => run(Hook::CopyColors, user).await,
         Some(id) if id == COPY_SERVER.0 => run(Hook::CopyServerColors, user).await,
         _ => {},
      }
   }
}
