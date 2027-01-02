use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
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
   surfaces::call,
   types::{
      Icon,
      Place,
   },
   ui::{
      Panel,
      PanelButton,
      UserPanel,
      add_user_panel,
   },
};
use sunbird_sdk::{
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Event,
   ProfileOp,
   Surface,
   WindowOp,
};

const STREAM_CREATE: &str = "STREAM_CREATE";
const STREAM_UPDATE: &str = "STREAM_UPDATE";
const STREAM_DELETE: &str = "STREAM_DELETE";
/// The most avatars, as the original's.
const MAX_SHOWN: usize = 12;
/// Viewers with a button of their own that are remembered.
const MAX_KEPT: usize = 256;
/// What tells how many have no avatar in the panel. Viewers' tags follow.
const MORE: u32 = 0;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showPanel",
      title = "Show Panel",
      description = "Show spectators under screenshare panel",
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
   people:  HashMap<(Option<u64>, u64), Person>,
   /// Who had an avatar in the panel last, each with their button's tag. None
   /// is given twice, so a press always opens who was pressed.
   shown:   Vec<(u64, u32)>,
   /// The last tag given.
   given:   u32,
   /// Whether a button's tooltip is the rest of its label.
   tips:    bool,
}

/// A viewer in Discord's cache.
#[derive(Clone)]
struct Person {
   name:   String,
   /// As the client shows them: your nickname for them, or their display name.
   shown:  String,
   avatar: String,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// The streamer in a key like `guild:G:C:U` or `call:C:U`.
fn streamer(key: &str) -> Option<u64> {
   key.rsplit(':').next()?.parse().ok()
}

/// The server in a key like `guild:G:C:U`.
fn server(key: &str) -> Option<u64> {
   key.strip_prefix("guild:")?.split(':').next()?.parse().ok()
}

/// The avatar with `hash` in `folder`, moving when it can.
fn picture(folder: &str, hash: &str) -> String {
   let kind = if hash.starts_with("a_") {
      "gif"
   } else {
      "webp"
   };
   format!("https://cdn.discordapp.com/{folder}/{hash}.{kind}?size=80")
}

fn text_of(cell: &Cell) -> Option<String> {
   match cell {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

/// Looks up the viewers the client has cached, as `guild` shows them. Users
/// are keyed by their id zero-padded to 20 digits, members by the server's
/// before it.
async fn learn(guild: Option<u64>, ids: &[u64]) {
   let missing = STATE.with_borrow(|state| {
      ids.iter()
         .copied()
         .filter(|id| !state.people.contains_key(&(guild, *id)))
         .collect::<Vec<_>>()
   });
   if missing.is_empty() {
      return;
   }
   let server = guild.unwrap_or(0);
   for part in missing.chunks(100) {
      let marks = vec!["?"; part.len()].join(",");
      let query = format!(
         "SELECT CAST(u.v AS TEXT), CAST(m.v AS TEXT), CAST(r.v AS TEXT) FROM users u LEFT \
          JOIN members m ON m.k = '{server:020}:' || u.k LEFT JOIN relationships r ON r.k = u.k \
          WHERE u.k IN ({marks})"
      );
      let keys = part.iter().map(|id| format!("{id:020}")).collect();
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
         .filter_map(|row| {
            let user = Value::parse(&text_of(row.first()?)?)?;
            let other = |at: usize| Value::parse(&text_of(row.get(at)?)?);
            person(guild, &user, other(1).as_ref(), other(2).as_ref())
         })
         .collect::<Vec<_>>();
      STATE.with_borrow_mut(|state| state.people.extend(found));
   }
}

fn person(
   guild: Option<u64>,
   user: &Value,
   member: Option<&Value>,
   bond:   Option<&Value>,
) -> Option<((Option<u64>, u64), Person)> {
   let field = |of: &Value, key: &str| {
      of.get(key)
         .and_then(|value| value.text())
         .filter(|text| !text.is_empty())
   };
   let id = user.get("id")?.unsigned()?;
   let name = field(user, "username")?;
   let shown = bond
      .and_then(|bond| field(bond, "nickname"))
      .or_else(|| field(user, "global_name"))
      .unwrap_or_else(|| name.clone());
   let own = guild
      .zip(member.and_then(|member| field(member, "avatar")))
      .map(|(guild, hash)| picture(&format!("guilds/{guild}/users/{id}/avatars"), &hash));
   let avatar = own
      .or_else(|| field(user, "avatar").map(|hash| picture(&format!("avatars/{id}"), &hash)))
      .unwrap_or_else(|| {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (id >> 22) % 6
         )
      });
   Some(((guild, id), Person { name, shown, avatar }))
}

fn draw(state: &mut State) {
   let Some(panel) = &state.panel else {
      return;
   };
   if state.streams.is_empty() || !Options::load().show_panel {
      panel.update(None);
      return;
   }
   let mut viewers = state
      .streams
      .iter()
      .flat_map(|(key, viewers)| viewers.iter().map(|id| (server(key), *id)))
      .filter(|(_, id)| Some(*id) != state.me)
      .collect::<Vec<_>>();
   viewers.sort_unstable_by_key(|(_, id)| *id);
   viewers.dedup_by_key(|(_, id)| *id);
   let known = viewers
      .iter()
      .filter_map(|viewer| Some((viewer.1, state.people.get(viewer)?)));
   let mut buttons = Vec::new();
   for (id, person) in known.take(MAX_SHOWN) {
      let had = state.shown.iter().find(|(one, _)| *one == id);
      let Some(tag) = had
         .map(|(_, tag)| *tag)
         .or_else(|| state.given.checked_add(1))
      else {
         write(Level::Warn, "no tag is left for a viewer");
         break;
      };
      if tag > state.given {
         state.given = tag;
         state.shown.push((id, tag));
      }
      buttons.push(PanelButton {
         tag,
         label: person.name.clone(),
         icon: Some(Icon::Url(person.avatar.clone())),
         active: false,
      });
   }
   if state.shown.len() > MAX_KEPT {
      let old = state.shown.len() - MAX_KEPT;
      let shown = |tag: u32| buttons.iter().any(|button| button.tag == tag);
      let mut at = 0;
      state.shown.retain(|(_, tag)| {
         at += 1;
         at > old || shown(*tag)
      });
   }
   let title = format!("SPECTATORS - {}", viewers.len());
   let more = viewers.len() - buttons.len();
   if more > 0 {
      let mut label = format!("+{more}");
      if state.tips {
         let names = viewers
            .iter()
            .filter_map(|viewer| Some(state.people.get(viewer)?.shown.as_str()))
            .collect::<Vec<_>>();
         let missing = viewers.len() - names.len();
         label = [label.as_str(), &title]
            .into_iter()
            .chain(names)
            .collect::<Vec<_>>()
            .join("\n");
         if missing > 0 {
            label.push_str(&format!("\n+{missing} users"));
         }
      }
      buttons.push(PanelButton {
         tag:    MORE,
         label,
         icon:   None,
         active: false,
      });
   }
   panel.update(Some(&Panel {
      image: None,
      title,
      subtitle: if viewers.is_empty() {
         "No spectators".to_owned()
      } else {
         String::new()
      },
      progress: None,
      buttons,
   }));
}

struct WhosWatching;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, surfaces],
   description: "Hover over the screenshare icon to view what users are watching your stream",
   version: "0.4.0",
   min_sunbird: "2026.12.24.0100",
   author: "Cindercord",
)]
impl Plugin for WhosWatching {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      // Under your stream as the original's, or in a card of its own on a
      // client that can't put it there.
      if let Err(err) = call(
         Surface::Window.name(),
         WindowOp::PanelsUnderActivity.name(),
         "null",
      ) {
         write(
            Level::Warn,
            &format!("spectators get a card of their own: {}", err.name()),
         );
      }
      let panel = add_user_panel(None)?;
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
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
         state.tips = parts.has(DecorationPart::PanelTooltip);
         state.me = current_user();
      });
      Ok(())
   }

   async fn ui_event(tag: u32, event: UiEvent, _place: Place) {
      let user = STATE.with_borrow(|state| {
         let shown = state.shown.iter().find(|(_, one)| *one == tag);
         shown.map(|(user, _)| *user)
      });
      if let (UiEvent::Press, Some(user)) = (event, user)
         && let Err(err) = call(
            Surface::Profile.name(),
            ProfileOp::Open.name(),
            &format!("{{\"user\":\"{user}\"}}"),
         )
      {
         write(Level::Warn, &format!("opening a profile: {}", err.name()));
      }
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      STATE.with_borrow_mut(draw);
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
      learn(server(&key), &viewers).await;
      STATE.with_borrow_mut(|state| {
         state.streams.insert(key, viewers);
         draw(state);
      });
   }
}
