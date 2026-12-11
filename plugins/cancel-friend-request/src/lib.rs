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
   Tweak,
};

/// Discord's relationship type for a friend request the user sent.
const OUTGOING_REQUEST: i64 = 4;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Cancel,
   Ready,
   RelationshipAdd,
   RelationshipUpdate,
   RelationshipRemove,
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
   STATE.with_borrow_mut(|state| state.outgoing = outgoing);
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
   STATE.with_borrow_mut(|state| {
      if outgoing {
         state.outgoing.insert(user);
      } else {
         state.outgoing.remove(&user);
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
         STATE.with_borrow_mut(|state| {
            state.outgoing.remove(&user);
         });
         toast("Friend request cancelled");
      },
      Ok(response) if response.status == 404 => {
         STATE.with_borrow_mut(|state| {
            state.outgoing.remove(&user);
         });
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
   grants: [gateway, discord_write],
   description: "Adds a way to cancel outgoing friend requests from a user's context menu",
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
            label:  "Cancel Friend Request".to_owned(),
            icon:   None,
            danger: true,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })?;
      ACTION.set(Some(action));

      load_relationships().await;
      Ok(())
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| {
         state.outgoing.clear();
         state.in_flight.clear();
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
               STATE.with_borrow_mut(|state| {
                  state.outgoing.remove(&user);
               });
            }
         },
         Hook::Cancel => {},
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
}
