//! Port of Equicord's IRememberYou by zoodogood, Key and _.tt.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/iRememberYou

mod people;
mod view;

use std::{
   cell::RefCell,
   collections::HashSet,
};

use exports::sunbird::plugin::ui_handler::Event;
use people::{
   Collection,
   Person,
   text,
   unsigned,
};
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
      observe,
   },
   entities::Body,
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
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Kind,
      Spec,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      UiError,
      copy,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   Event as Dispatch,
   NoticesOp,
   ProfileOp,
   SettingsPagesKind,
   SettingsPagesOp,
   Surface,
   ToastKind,
   toast_args,
};
use view::{
   Act,
   View,
};

const DATA: &str = "irememberyou.data";
const PAGE_ID: &str = "equicord_i_remember_you";
const OPEN: &str = "open";
const SAVE_EVERY_MS: u32 = 180_000;
/// Discord writes a change to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;
/// Members taken from each server of the user's own.
const MEMBERS: u32 = 1_000;
/// Ids in one query.
const MARKS: usize = 500;

const SAVING: u32 = 1;
const READY: u32 = 2;
const SENT: u32 = 3;
const OPENED: u32 = 4;

#[derive(Default)]
struct State {
   people: Collection,
   /// Whether `people` has something storage lacks.
   fresh:  bool,
   view:   Option<View>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static OBSERVER: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
   static SIGNED_IN: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

async fn rows(query: String, args: Vec<String>) -> Vec<Vec<Cell>> {
   match sql(query, args).await {
      Ok(found) => found.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading the cache: {err}"));
         Vec::new()
      },
   }
}

fn json(cell: Option<&Cell>) -> Option<Value> {
   match cell? {
      Cell::Text(text) => Value::parse(text),
      _ => None,
   }
}

fn key(cell: Option<&Cell>) -> Option<u64> {
   match cell? {
      Cell::Text(text) => text.parse().ok(),
      Cell::Integer(id) => u64::try_from(*id).ok(),
      _ => None,
   }
}

fn remember(server: Option<&(u64, String)>, met: impl IntoIterator<Item = Person>) {
   STATE.with_borrow_mut(|state| {
      for person in met {
         state.people.remember(server, person);
         state.fresh = true;
      }
   });
}

/// The servers the account is in: id, name and the owner's id.
async fn servers() -> Vec<((u64, String), Option<u64>)> {
   let found = rows(
      "SELECT k, json_extract(CAST(v AS TEXT), '$.properties.name'), json_extract(CAST(v AS \
       TEXT), '$.properties.owner_id') FROM guilds"
         .to_owned(),
      Vec::new(),
   )
   .await;
   found
      .iter()
      .filter_map(|row| {
         let name = match row.get(1) {
            Some(Cell::Text(name)) => name.clone(),
            _ => String::new(),
         };
         Some(((key(row.first())?, name), key(row.get(2))))
      })
      .collect()
}

/// Takes in the owners of the account's servers and the members of its own.
async fn scan() {
   let servers = servers().await;
   for (server, owner) in &servers {
      let Some(owner) = owner else {
         continue;
      };
      let found = rows(
         "SELECT CAST(v AS TEXT) FROM users WHERE k = ? LIMIT 1".to_owned(),
         vec![format!("{owner:020}")],
      )
      .await;
      let met = found
         .first()
         .and_then(|row| Person::met(&json(row.first())?, now()))
         .map(|person| {
            Person {
               owner: true,
               ..person
            }
         });
      remember(Some(server), met);
   }
   let Some(me) = current_user() else {
      return;
   };
   for (server, _) in servers.iter().filter(|(_, owner)| *owner == Some(me)) {
      let found = rows(
         format!(
            "SELECT CAST(v AS TEXT) FROM users WHERE k IN (SELECT substr(k, 22) FROM members \
             WHERE k LIKE ? LIMIT {MEMBERS})"
         ),
         vec![format!("{:020}:%", server.0)],
      )
      .await;
      let at = now();
      remember(
         Some(server),
         found
            .iter()
            .filter_map(|row| Person::met(&json(row.first())?, at)),
      );
   }
}

async fn server_of(channel: u64) -> Option<(u64, String)> {
   let found = rows(
      "SELECT json_extract(CAST(v AS TEXT), '$.guild_id') FROM channels WHERE k LIKE ? LIMIT 1"
         .to_owned(),
      vec![format!("%{channel:020}")],
   )
   .await;
   let server = key(found.first()?.first())?;
   let found = rows(
      "SELECT json_extract(CAST(v AS TEXT), '$.properties.name') FROM guilds WHERE k = ? LIMIT 1"
         .to_owned(),
      vec![format!("{server:020}")],
   )
   .await;
   let name = match found.first().and_then(|row| row.first()) {
      Some(Cell::Text(name)) => name.clone(),
      _ => String::new(),
   };
   Some((server, name))
}

/// Takes in whom the user's own message answers and mentions.
async fn sent(message: &Value) {
   let at = now();
   let mut met = Vec::new();
   if let Some(author) = message
      .get("referenced_message")
      .and_then(|answered| answered.get("author"))
   {
      met.extend(Person::met(&author, at));
   }
   let content = text(message, "content").unwrap_or_default();
   let mut mentioned = message
      .get("mentions")
      .map(|mentions| mentions.items())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|user| {
         let id = unsigned(&user, "id")?;
         let place = [format!("<@{id}>"), format!("<@!{id}>")]
            .iter()
            .filter_map(|mention| content.find(mention))
            .min()?;
         Some((place, user))
      })
      .collect::<Vec<_>>();
   mentioned.sort_by_key(|(place, _)| *place);
   met.extend(
      mentioned
         .iter()
         .filter_map(|(_, user)| Person::met(user, at)),
   );
   if met.is_empty() {
      return;
   }
   let server = match unsigned(message, "channel_id") {
      Some(channel) => server_of(channel).await,
      None => None,
   };
   remember(server.as_ref(), met);
}

fn save() {
   STATE.with_borrow_mut(|state| {
      if !state.fresh {
         return;
      }
      match storage::set(DATA, &state.people.write()) {
         Ok(()) => state.fresh = false,
         Err(err) => write(Level::Warn, &format!("saving: {}", err.name())),
      }
   });
}

/// Adds the page to the sidebar of Discord's settings.
fn add_page() -> Result<Listener, UiError> {
   let area = Surface::SettingsPages.name();
   let listener = listen(OPENED, area, SettingsPagesKind::PageOpened.name(), "null")?;
   let args = format!(
      r#"{{"id":"{PAGE_ID}","title":"{}","icon":"Eye"}}"#,
      view::TITLE
   );
   call(area, SettingsPagesOp::AddPage.name(), &args)?;
   Ok(listener)
}

/// Those of everyone remembered whom Discord has loaded.
async fn known() -> HashSet<u64> {
   let ids = STATE.with_borrow(|state| {
      state
         .people
         .0
         .iter()
         .flat_map(|group| &group.list)
         .map(|person| person.id)
         .collect::<HashSet<_>>()
   });
   let ids = ids.iter().map(|id| format!("{id:020}")).collect::<Vec<_>>();
   let mut known = HashSet::new();
   for part in ids.chunks(MARKS) {
      let marks = vec!["?"; part.len()].join(",");
      let found = rows(
         format!("SELECT k FROM users WHERE k IN ({marks})"),
         part.to_vec(),
      )
      .await;
      known.extend(found.iter().filter_map(|row| key(row.first())));
   }
   known
}

async fn open() {
   let known = known().await;
   let old = STATE.with_borrow_mut(|state| state.view.take());
   drop(old);
   STATE.with_borrow_mut(|state| {
      match View::open(&state.people, known) {
         Ok(view) => state.view = Some(view),
         Err(err) => write(Level::Warn, &format!("opening the page: {}", err.name())),
      }
   });
}

/// Says `text` in Discord's green toast.
fn told(text: &str) {
   let args = toast_args(text, ToastKind::Success);
   if call(Surface::Notices.name(), NoticesOp::Toast.name(), &args).is_err() {
      toast(text);
   }
}

fn act(act: Act, id: u64) {
   match act {
      Act::Profile => {
         if let Err(err) = call(
            Surface::Profile.name(),
            ProfileOp::Open.name(),
            &format!(r#"{{"user":"{id}"}}"#),
         ) {
            write(Level::Warn, &format!("opening a profile: {}", err.name()));
         }
      },
      Act::CopyUser => {
         copy(&id.to_string());
         told("User ID copied to clipboard");
      },
      Act::CopyServer => {
         copy(&id.to_string());
         told("Server ID copied to clipboard");
      },
   }
}

struct IRememberYou;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_read, surfaces],
   description: "Locally saves everyone you've been communicating with (including servers), in case of lose",
   version: "1.0.1",
   author: "zoodogood, Key, _.tt",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for IRememberYou {
   async fn init() -> Result<(), String> {
      let people = storage::get(DATA)
         .map(|saved| Collection::read(&saved))
         .unwrap_or_default();
      STATE.with_borrow_mut(|state| state.people = people);
      match add_page() {
         Ok(listener) => LISTENER.set(Some(listener)),
         Err(err) => {
            write(
               Level::Info,
               &format!("no page in the sidebar ({}), a button opens it", err.name()),
            );
            settings::define(&[Spec {
               key:         OPEN.to_owned(),
               title:       view::TITLE.to_owned(),
               description: None,
               kind:        Kind::Button(None),
            }]);
         },
      }
      OBSERVER.set(Some(observe(SENT, &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      })));
      let signed_in = subscribe(READY, Dispatch::Ready.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })?;
      SIGNED_IN.set(Some(signed_in));
      scan().await;
      defer(SAVING, 0);
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == READY {
         sleep(CACHE_LAG_MS).await;
         scan().await;
         return;
      }
      loop {
         sleep(SAVE_EVERY_MS).await;
         save();
      }
   }

   async fn gateway_event(_tag: u32, _payload: &Payload) {
      defer(READY, 0);
   }

   async fn discord_response(_tag: u32, _request: Request, status: u16, body: &Body) {
      if (200..300).contains(&status)
         && let Some(message) = body.json()
      {
         sent(&message).await;
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let page = Value::parse(&payload).and_then(|page| text(&page, "id"));
      if page.as_deref() == Some(PAGE_ID) {
         open().await;
      }
   }

   async fn setting_pressed(key: String) {
      if key == OPEN {
         open().await;
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (view::PAGE, Event::Dismissed) => {
            let old = STATE.with_borrow_mut(|state| state.view.take());
            drop(old);
         },
         (view::SEARCH, Event::Input(query) | Event::Submit(query)) => {
            redraw(|view, people| view.search(query, people));
         },
         (view::MORE, Event::Press) => redraw(View::more),
         (tag, Event::Press) => {
            let found = STATE.with_borrow(|state| state.view.as_ref()?.act(tag));
            if let Some((kind, id)) = found {
               act(kind, id);
            }
         },
         _ => {},
      }
   }
}

fn redraw(change: impl FnOnce(&mut View, &Collection) -> Result<(), UiError>) {
   STATE.with_borrow_mut(|state| {
      if let Some(view) = &mut state.view
         && let Err(err) = change(view, &state.people)
      {
         write(Level::Warn, &format!("drawing the page: {}", err.name()));
      }
   });
}
