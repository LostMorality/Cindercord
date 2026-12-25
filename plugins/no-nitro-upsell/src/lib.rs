//! Equicord's NoNitroUpsell: Discord takes the account for one with full
//! Nitro.
//!
//! The original overrides the client's premium type. Phoenix has no such
//! override, so the account's own `premium_type` is raised where the gateway
//! hands it over: in READY and in every USER_UPDATE. Turning the plugin off
//! hands the account over once more as it was.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
};

use exports::sunbird::plugin::rewrite_handler::Verdict;
use sunbird::plugin::{
   discord,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   rewrite::{
      Destination,
      destination_for,
      enqueue_for,
      intercept,
   },
};
use sunbird_sdk::Event;

const READY: u32 = 0;
const USER_UPDATE: u32 = 1;
/// `premium_type` of full Nitro.
const NITRO: u64 = 2;

/// An account as it was before it was raised.
struct Own {
   user:  u64,
   /// Its store, where several accounts are signed in at once.
   store: Option<u64>,
   json:  String,
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   /// How many times each account came by on its way to Discord, so an older
   /// one read over HTTP never replaces it.
   static SEEN: RefCell<HashMap<u64, u64>> = RefCell::default();
   /// Set once the accounts are given back, for a read still on its way.
   static STOPPED: Cell<bool> = const { Cell::new(false) };
   static OWN: RefCell<Vec<Own>> = const { RefCell::new(Vec::new()) };
}

fn has_nitro(user: &Value) -> bool {
   user.get("premium_type").and_then(|kind| kind.unsigned()) == Some(NITRO)
}

/// Puts Nitro on `user`. False when it already has it or is no account.
fn raise(user: &Value) -> bool {
   user.get("id").is_some() && !has_nitro(user) && user.set("premium_type", &NITRO.to_string())
}

fn id_of(user: &Value) -> Option<u64> {
   user.get("id").and_then(|id| id.unsigned())
}

fn seen(user: u64) -> u64 {
   SEEN.with_borrow(|seen| seen.get(&user).copied().unwrap_or(0))
}

fn forget(user: &Value) {
   let id = id_of(user);
   OWN.with_borrow_mut(|own| own.retain(|kept| Some(kept.user) != id));
}

/// Remembers `user`, which is about to be raised, to give it back later.
fn remember(user: &Value, target: Option<Destination>) {
   let Some(id) = id_of(user) else {
      return;
   };
   // An update without the field could leave ours in place.
   if user.get("premium_type").is_none() {
      user.set("premium_type", "0");
   }
   forget(user);
   let own = Own {
      user:  id,
      store: target.and_then(|target| target.store),
      json:  user.to_text(),
   };
   OWN.with_borrow_mut(|all| all.push(own));
}

/// Hands Discord the account as it was before it was raised.
fn give_back(own: &Own) -> Result<(), String> {
   let alone = destination_for(None).filter(|target| target.front == own.user);
   let target = alone
      .or_else(|| {
         Some(Destination {
            front: current_user()?,
            store: Some(own.store?),
         })
      })
      .ok_or("its store isn't known")?;
   enqueue_for(target, Event::UserUpdate.name(), &own.json).map_err(|err| err.name().to_owned())
}

/// Hands Discord the account again with Nitro on it, for a session whose READY
/// went by unchanged.
async fn refresh(target: Destination) {
   let before = seen(target.front);
   let user = match discord::get("/users/@me".to_owned()).await {
      Ok(response) if response.status == 200 => Value::parse(&response.body),
      _ => None,
   };
   let Some(user) = user else {
      write(Level::Info, "the account couldn't be read, waiting for READY");
      return;
   };
   if id_of(&user) != Some(target.front) {
      return;
   }
   if STOPPED.get() || seen(target.front) != before || has_nitro(&user) {
      return;
   }
   remember(&user, Some(target));
   if raise(&user)
      && let Err(err) = enqueue_for(target, Event::UserUpdate.name(), &user.to_text())
   {
      write(Level::Warn, &format!("updating the account: {}", err.name()));
   }
}

struct NoNitroUpsell;

#[sunbird_sdk::plugin(
   grants: [rewrite, discord_read],
   description: "Removes all of Discord's nitro upsells by tricking the client into thinking you have nitro.",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "thororen",
)]
impl Plugin for NoNitroUpsell {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [
         intercept(READY, Event::Ready.name(), all),
         intercept(USER_UPDATE, Event::UserUpdate.name(), all),
         subscribe(READY, Event::Ready.name(), all),
      ];
      let hooks = hooks
         .into_iter()
         .filter_map(|hook| {
            hook
               .inspect_err(|err| write(Level::Warn, &format!("account events: {}", err.name())))
               .ok()
         })
         .collect();
      HOOKS.set(hooks);
      // With several accounts signed in at once nothing here tells whose store
      // the update belongs in, so those wait for their next READY.
      if let Some(target) = destination_for(None) {
         refresh(target).await;
      }
      Ok(())
   }

   fn rewrite(tag: u32, payload: &Payload) -> Verdict {
      let json = payload.json();
      let user = if tag == READY {
         json.get("user")
      } else {
         Some(json)
      };
      let Some(user) = user.filter(|user| user.get("id").is_some()) else {
         return Verdict::Keep;
      };
      if let Some(id) = id_of(&user) {
         SEEN.with_borrow_mut(|seen| *seen.entry(id).or_default() += 1);
      }
      if has_nitro(&user) {
         forget(&user);
         return Verdict::Keep;
      }
      remember(&user, destination_for(Some(payload)));
      raise(&user);
      Verdict::Keep
   }

   fn stopping() {
      STOPPED.set(true);
      // Or it would raise the account again on its way.
      HOOKS.take();
      for own in OWN.take() {
         if let Err(err) = give_back(&own) {
            write(Level::Warn, &format!("giving back the account: {err}"));
         }
      }
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      // A READY the rewrite ran out of time for goes on as it came.
      let Some(user) = payload.json().get("user").filter(|user| !has_nitro(user)) else {
         return;
      };
      let id = id_of(&user);
      if let Some(target) = destination_for(Some(payload))
         && id == Some(target.front)
      {
         refresh(target).await;
      }
   }
}
