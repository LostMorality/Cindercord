use std::{
   cell::RefCell,
   collections::HashSet,
};

use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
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
   json::Value as Json,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_menu_action,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   ProfileKind,
   Surface,
   Tweak,
};

/// Discord's relationship type for a friend request the user sent.
const OUTGOING_REQUEST: i64 = 4;

/// The id of the button and overflow row this plugin adds to a profile.
const CANCEL_ID: &str = "cancel-friend-request";

/// The button's JSON, as the `profile/buttons` filter answers it.
const PROFILE_BUTTONS: &str = r#"[{"id":"cancel-friend-request","label":"Cancel Friend Request"}]"#;

/// The row's JSON, as the `profile/overflow-rows` filter answers it.
const OVERFLOW_ROWS: &str =
   r#"[{"id":"cancel-friend-request","label":"Cancel Outgoing Friend Request"}]"#;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Cancel,
   Ready,
   RelationshipAdd,
   RelationshipUpdate,
   RelationshipRemove,
   ProfileButtons,
   ProfileRows,
   ProfilePressed,
}

#[derive(Default)]
struct State {
   outgoing:  HashSet<u64>,
   in_flight: HashSet<u64>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static SUBSCRIPTIONS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// The `profile/buttons` listener, taken again to redraw open profiles.
   static BUTTONS: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

/// The user a `profile` surface payload is about.
fn payload_user(payload: &str) -> Option<u64> {
   Json::parse(payload)?
      .get("user")?
      .unsigned()
      .filter(|&id| id != 0)
}

fn is_outgoing(user: u64) -> bool {
   STATE.with_borrow(|state| state.outgoing.contains(&user))
}

fn listen_buttons() -> Result<Listener, String> {
   listen(
      Hook::ProfileButtons.into(),
      Surface::Profile.name(),
      ProfileKind::Buttons.name(),
      "null",
   )
   .map_err(|err| err.name().to_owned())
}

/// Adds a Cancel Friend Request button under the profile of anyone with an
/// outgoing request, and the overflow row where the host has that menu. The
/// user context menu action works either way, so a host without the profile
/// surface only logs.
fn listen_profile() {
   let area = Surface::Profile.name();
   let buttons = match listen_buttons() {
      Ok(listener) => listener,
      Err(err) => {
         write(
            Level::Info,
            &format!("Profile button not added here: {err}"),
         );
         return;
      },
   };
   let pressed = match listen(
      Hook::ProfilePressed.into(),
      area,
      ProfileKind::Pressed.name(),
      "null",
   ) {
      Ok(listener) => listener,
      Err(err) => {
         write(
            Level::Info,
            &format!("Profile button not added here: {}", err.name()),
         );
         return;
      },
   };
   let mut held = vec![pressed];
   // Optional: the desktop host has no overflow rows yet, and the button
   // already covers the profile.
   if let Ok(rows) = listen(
      Hook::ProfileRows.into(),
      area,
      ProfileKind::OverflowRows.name(),
      "null",
   ) {
      held.push(rows);
   }
   BUTTONS.set(Some(buttons));
   LISTENERS.set(held);
}

/// Redraws open profiles after the outgoing requests changed: the host keeps
/// what plugins answered per user until a `buttons` listener comes or goes.
fn refresh_profiles() {
   if BUTTONS.with_borrow(Option::is_none) {
      return;
   }
   match listen_buttons() {
      Ok(fresh) => drop(BUTTONS.replace(Some(fresh))),
      Err(err) => {
         write(Level::Warn, &format!("could not redraw profiles: {err}"));
      },
   }
}

/// Changes the outgoing set with `change`, redrawing profiles when it moved.
fn update_outgoing(change: impl FnOnce(&mut HashSet<u64>) -> bool) {
   if STATE.with_borrow_mut(|state| change(&mut state.outgoing)) {
      refresh_profiles();
   }
}

fn relationship_user(entry: &Json) -> Option<u64> {
   entry
      .get("id")
      .or_else(|| entry.get("user_id"))
      .or_else(|| entry.get("user").and_then(|user| user.get("id")))
      .and_then(|id| id.unsigned())
      .filter(|&id| id != 0)
}

fn relationship_type(entry: &Json) -> Option<i64> {
   entry.get("type").and_then(|kind| kind.integer())
}

fn replace_outgoing(list: &Json) {
   let outgoing = list
      .items()
      .iter()
      .filter(|entry| relationship_type(entry) == Some(OUTGOING_REQUEST))
      .filter_map(relationship_user)
      .collect::<HashSet<_>>();
   update_outgoing(|current| {
      let changed = *current != outgoing;
      *current = outgoing;
      changed
   });
}

async fn load_relationships() {
   match get("/users/@me/relationships".to_owned()).await {
      Ok(response) if response.status == 200 => {
         if let Some(list) = Json::parse(&response.body) {
            replace_outgoing(&list);
         }
      },
      Ok(response) => {
         write(
            Level::Warn,
            &format!("could not list relationships: HTTP {}", response.status),
         );
      },
      // READY reloads the list once the session is up.
      Err(RequestError::NoSessionYet) => {},
      Err(err) => {
         write(
            Level::Warn,
            &format!("could not list relationships: {}", err.name()),
         )
      },
   }
}

fn apply_relationship(entry: &Json) {
   let Some(user) = relationship_user(entry) else {
      return;
   };
   let outgoing = relationship_type(entry) == Some(OUTGOING_REQUEST);
   update_outgoing(|current| {
      if outgoing {
         current.insert(user)
      } else {
         current.remove(&user)
      }
   });
}

async fn cancel(user: u64) {
   let started =
      STATE.with_borrow_mut(|state| state.outgoing.contains(&user) && state.in_flight.insert(user));
   if !started {
      return;
   }
   let result = send(Write {
      method: WriteMethod::Delete,
      path:   format!("/users/@me/relationships/{user}"),
      body:   None,
   })
   .await;
   STATE.with_borrow_mut(|state| {
      state.in_flight.remove(&user);
   });
   match result {
      Ok(response) if (200..300).contains(&response.status) => {
         update_outgoing(|current| current.remove(&user));
         toast("Friend request cancelled");
      },
      Ok(response) if response.status == 404 => {
         update_outgoing(|current| current.remove(&user));
         toast("That request no longer exists");
      },
      Ok(response) => toast(&format!("Couldn't cancel (HTTP {})", response.status)),
      Err(err) => {
         write(
            Level::Warn,
            &format!("cancel friend request failed: {}", err.name()),
         );
         toast("Couldn't reach Discord");
      },
   }
}

struct CancelFriendRequest;

#[sunbird_sdk::plugin(
   tags: Hook,
   grants: [gateway, discord_write, surfaces],
   description: "Adds a way to cancel outgoing friend requests from profiles",
   version: "0.1.0",
   author: "Cindercord",
   platform: "desktop",
)]
impl Plugin for CancelFriendRequest {
   async fn init() -> Result<(), String> {
      // Turns the profile's Pending button into a cancel button where the
      // build has one to patch; the menu action below works either way.
      match take(Tweak::CancelFriendRequest.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Info,
               &format!("Profile Pending button not patched here: {}", err.name()),
            );
         },
      }
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::with_capacity(4);
      hooks.push(subscribe(Hook::Ready.into(), Event::Ready.name(), all)?);
      hooks.push(subscribe(
         Hook::RelationshipAdd.into(),
         Event::RelationshipAdd.name(),
         all,
      )?);
      hooks.push(subscribe(
         Hook::RelationshipUpdate.into(),
         Event::RelationshipUpdate.name(),
         all,
      )?);
      hooks.push(subscribe(
         Hook::RelationshipRemove.into(),
         Event::RelationshipRemove.name(),
         all,
      )?);
      SUBSCRIPTIONS.set(hooks);

      let action = add_menu_action(Hook::Cancel.into(), MenuTarget::User, &MenuAction {
         row:         Choice {
            label:  "Cancel Outgoing Friend Request".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })?;
      ACTION.set(Some(action));
      listen_profile();

      load_relationships().await;
      Ok(())
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| state.in_flight.clear());
      update_outgoing(|current| {
         let changed = !current.is_empty();
         current.clear();
         changed
      });
      load_relationships().await;
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      match tag {
         Hook::Ready => {
            if let Some(list) = json.get("relationships") {
               replace_outgoing(&list);
            } else {
               load_relationships().await;
            }
         },
         Hook::RelationshipAdd | Hook::RelationshipUpdate => apply_relationship(&json),
         Hook::RelationshipRemove => {
            if let Some(user) = relationship_user(&json) {
               update_outgoing(|current| current.remove(&user));
            }
         },
         Hook::Cancel | Hook::ProfileButtons | Hook::ProfileRows | Hook::ProfilePressed => {},
      }
   }

   fn menu_action_visible(tag: Hook, target: MenuTarget, id: u64) -> bool {
      tag == Hook::Cancel
         && matches!(target, MenuTarget::User)
         && STATE.with_borrow(|state| state.outgoing.contains(&id))
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, target: MenuTarget, id: u64) {
      if tag == Hook::Cancel && matches!(target, MenuTarget::User) {
         cancel(id).await;
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      let answer = match tag {
         Hook::ProfileButtons => PROFILE_BUTTONS,
         Hook::ProfileRows => OVERFLOW_ROWS,
         _ => return None,
      };
      payload_user(&payload)
         .is_some_and(is_outgoing)
         .then(|| answer.to_owned())
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::ProfilePressed {
         return;
      }
      let Some(json) = Json::parse(&payload) else {
         return;
      };
      let what = json.get("what").and_then(|what| what.text());
      let ours = json.get("id").and_then(|id| id.text()).as_deref() == Some(CANCEL_ID);
      if matches!(what.as_deref(), Some("button" | "overflow"))
         && ours
         && let Some(user) = json.get("user").and_then(|user| user.unsigned())
      {
         cancel(user).await;
      }
   }
}
