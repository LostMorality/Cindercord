use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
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
   stores::{
      Cell,
      sql,
   },
   ui::{
      Panel,
      UserPanel,
      add_user_panel,
   },
};
use sunbird_sdk::Event;

const STREAM_CREATE: &str = "STREAM_CREATE";
const STREAM_UPDATE: &str = "STREAM_UPDATE";
const STREAM_DELETE: &str = "STREAM_DELETE";
/// Names per subtitle line, since the panel cuts text past its width.
const PER_LINE: usize = 3;
const MAX_LINES: usize = 4;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showPanel",
      title = "Show Panel",
      description = "Show spectators in a panel above your account while you stream",
      default = true
   )]
   show_panel: bool,
}

#[derive(Default)]
struct State {
   hooks:   Vec<Subscription>,
   panel:   Option<UserPanel>,
   me:      Option<u64>,
   /// Your live streams by stream key, each with its viewers.
   streams: HashMap<String, Vec<u64>>,
   names:   HashMap<u64, String>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// The streamer in a key like `guild:G:C:U` or `call:C:U`.
fn streamer(key: &str) -> Option<u64> {
   key.rsplit(':').next()?.parse().ok()
}

fn text_of(cell: &Cell) -> Option<String> {
   match cell {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

/// Fills in names for viewers the client has cached; users are keyed by
/// their id zero-padded to 20 digits.
async fn learn_names(ids: &[u64]) {
   let missing = STATE.with_borrow(|state| {
      ids.iter()
         .copied()
         .filter(|id| !state.names.contains_key(id))
         .collect::<Vec<_>>()
   });
   if missing.is_empty() {
      return;
   }
   let marks = vec!["?"; missing.len()].join(",");
   let query = format!("SELECT CAST(v AS TEXT) FROM users WHERE k IN ({marks})");
   let keys = missing.iter().map(|id| format!("{id:020}")).collect();
   let rows = match sql(query, keys).await {
      Ok(rows) => rows,
      Err(err) => {
         write(Level::Warn, &format!("reading cached users: {err}"));
         return;
      },
   };
   let found = rows
      .rows
      .iter()
      .filter_map(|row| Value::parse(&text_of(row.first()?)?))
      .filter_map(|user| {
         let id = user.get("id")?.unsigned()?;
         let name = user
            .get("global_name")
            .and_then(|name| name.text())
            .filter(|name| !name.is_empty())
            .or_else(|| user.get("username").and_then(|name| name.text()))?;
         Some((id, name))
      })
      .collect::<Vec<_>>();
   STATE.with_borrow_mut(|state| state.names.extend(found));
}

fn draw(state: &State) {
   let Some(panel) = &state.panel else {
      return;
   };
   if state.streams.is_empty() || !Options::load().show_panel {
      panel.update(None);
      return;
   }
   let mut viewers = state
      .streams
      .values()
      .flatten()
      .copied()
      .filter(|id| Some(*id) != state.me)
      .collect::<Vec<_>>();
   viewers.sort_unstable();
   viewers.dedup();
   let names = viewers
      .iter()
      .map(|id| {
         state
            .names
            .get(id)
            .cloned()
            .unwrap_or_else(|| format!("User {id}"))
      })
      .collect::<Vec<_>>();
   let title = match names.len() {
      0 => "No spectators".to_owned(),
      count => format!("Spectators - {count}"),
   };
   let mut lines = names
      .chunks(PER_LINE)
      .map(|chunk| chunk.join(", "))
      .collect::<Vec<_>>();
   if lines.len() > MAX_LINES {
      let rest = names.len() - PER_LINE * (MAX_LINES - 1);
      lines.truncate(MAX_LINES - 1);
      lines.push(format!("+{rest} more"));
   }
   panel.update(Some(&Panel {
      image:    None,
      title,
      subtitle: lines.join("\n"),
      progress: None,
      buttons:  Vec::new(),
   }));
}

struct WhosWatching;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway],
   description: "Shows who is watching your stream in a panel above your account (Desktop)",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for WhosWatching {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let panel = add_user_panel(None)?;
      let mut hooks = vec![subscribe(0, Event::Ready.name(), all)?];
      for event in [STREAM_CREATE, STREAM_UPDATE, STREAM_DELETE] {
         match subscribe(0, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event} is not tracked: {err:?}")),
         }
      }
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.panel = Some(panel);
         state.me = current_user();
      });
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      STATE.with_borrow(draw);
   }

   async fn account_switched(user: u64) {
      STATE.with_borrow_mut(|state| {
         state.me = Some(user);
         state.streams.clear();
         draw(state);
      });
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let json = payload.json();
      let event = payload.event();
      if event == Event::Ready.name() {
         let me = json
            .get("user")
            .and_then(|user| user.get("id"))
            .and_then(|id| id.unsigned());
         STATE.with_borrow_mut(|state| {
            state.me = me.or(state.me);
            state.streams.clear();
            draw(state);
         });
         return;
      }
      let Some(key) = json.get("stream_key").and_then(|key| key.text()) else {
         return;
      };
      let mine = STATE.with_borrow(|state| state.me.is_some() && streamer(&key) == state.me);
      if !mine {
         return;
      }
      if event == STREAM_DELETE {
         STATE.with_borrow_mut(|state| {
            state.streams.remove(&key);
            draw(state);
         });
         return;
      }
      let viewers = json
         .get("viewer_ids")
         .map(|ids| {
            ids.items()
               .into_iter()
               .filter_map(|id| id.unsigned())
               .collect::<Vec<_>>()
         })
         .unwrap_or_default();
      learn_names(&viewers).await;
      STATE.with_borrow_mut(|state| {
         state.streams.insert(key, viewers);
         draw(state);
      });
   }
}
