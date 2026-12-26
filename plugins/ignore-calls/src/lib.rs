use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::{
   commands_handler::Outcome,
   rewrite_handler::Verdict,
   ui_handler::Event as UiEvent,
};
use sunbird::plugin::{
   commands::{
      Choice as OptionChoice,
      ChoiceValue,
      Command,
      CommandOption,
      CommandShape,
      declare_command,
   },
   gateway::{
      Filter,
      GatewayError,
      Payload,
      Subscription,
      subscribe as listen,
   },
   host::{
      current_user,
      defer,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   rewrite::{
      enqueue,
      intercept,
      set_raw_json,
   },
   settings::{
      self,
      Value as SettingValue,
   },
   storage,
   stores::{
      self,
      sql,
   },
   surfaces::call,
   types::Place,
   ui::{
      Action,
      Choice,
      Decorator,
      Glyph,
      GlyphArt,
      MenuAction,
      MenuTarget,
      Piece,
      Rendered,
      UiError,
      add_menu_action,
      decorate,
      toast,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationsOp,
   Detail,
   Event,
   PieceDetail,
   Surface,
};

/// The SDK names no `CALL_UPDATE`, which carries the rings Discord sends again
/// into a call already going.
const CALL_UPDATE: &str = "CALL_UPDATE";
/// Discord's own deafen icon.
const DEAFEN: &str = concat!(
   r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d=""#,
   "M22.7 2.7a1 1 0 0 0-1.4-1.4l-20 20a1 1 0 1 0 1.4 1.4l20-20ZM17.06 2.94a.48.48 0 0 0-.11-.77A",
   "11 11 0 0 0 2.18 16.94c.14.3.53.35.76.12l3.2-3.2c.25-.25.15-.68-.2-.76a5 5 0 0 0-1.02-.1H3.0",
   "5a9 9 0 0 1 12.66-9.2c.2.09.44.05.59-.1l.76-.76ZM20.2 8.28a.52.52 0 0 1 .1-.58l.76-.76a.48.4",
   "8 0 0 1 .77.11 11 11 0 0 1-4.5 14.57c-1.27.71-2.73.23-3.55-.74a3.1 3.1 0 0 1-.17-3.78l1.38-1",
   ".97a5 5 0 0 1 4.1-2.13h1.86a9.1 9.1 0 0 0-.75-4.72ZM10.1 17.9c.25-.25.65-.18.74.14a3.1 3.1 0",
   " 0 1-.62 2.84 2.85 2.85 0 0 1-3.55.74.16.16 0 0 1-.04-.25l3.48-3.48Z",
   r#""/></svg>"#
);
/// The setting that holds who is ignored for good.
const IDS: &str = "ids";
/// Where older versions kept what the menu and `/ignorecalls` added.
const OLD_IGNORED: &str = "ignored";
/// Added to a reply when an addition couldn't be saved.
const UNSAVED: &str = " (couldn't save it, so it lasts until Discord restarts)";
/// Said when a removal couldn't be saved, which leaves the list as it was.
const KEPT: &str = "Couldn't save the ignore list";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "all",
      title = "Ignore every call",
      description = "Never ring for any incoming call. Calls still show in their DM, where you \
                     can join them",
      default = false
   )]
   all:           bool,
   #[setting(
      key = "ids",
      title = "Permanently Ignored Users",
      description = "User IDs (comma + space) who should be permanetly ignored",
      default = ""
   )]
   ids:           String,
   #[setting(
      key = "notice",
      title = "Show a notice",
      description = "Show a toast when a call is silenced, so it isn't missed entirely",
      default = true
   )]
   notice:        bool,
   #[setting(
      key = "until_restart",
      title = "Show Until Restart option",
      description = "Include an Until Restart option in the Ignore Calls menu on Desktop",
      default = true
   )]
   until_restart: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   CallCreate,
   CallUpdate,
   CallDelete,
   Voice,
   Command,
   IgnoreMenu,
   Ignore,
   Unignore,
   Ready,
   ReadySupplemental,
   ChannelCreate,
   Notice,
   /// The button on an incoming call.
   Button,
}

#[derive(sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Saved {
   ids: Vec<String>,
}

/// What the plugin holds. Dropping it takes the hooks, command and rows down.
struct Held {
   _hooks:   Vec<Subscription>,
   _command: Option<Command>,
   _rows:    Vec<Action>,
   _button:  Option<Decorator>,
}

#[derive(Default)]
struct State {
   /// Users and groups ignored from the menu until Discord restarts, never
   /// saved.
   for_now: Vec<u64>,
   /// The account's group DMs, since the channel menu also opens on a
   /// server's channels, which have no calls to ignore.
   groups:  HashSet<u64>,
   /// Who else is in each ongoing call, from `CALL_CREATE` and later voice
   /// state updates, since `CALL_UPDATE` carries no voice states.
   callers: HashMap<u64, Vec<u64>>,
   /// Calls already announced, so each repeated ring doesn't toast again.
   noticed: HashSet<u64>,
   /// The last ring of each call, as the `CALL_UPDATE` that ends it here.
   rings:   HashMap<u64, String>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// The IDs and mentions in `text`, separated by commas or spaces. Anything
/// else is skipped, so a pasted message link doesn't add its guild, channel and
/// message IDs.
fn typed_ids(text: &str) -> Vec<u64> {
   text
      .split(|c: char| c == ',' || c.is_whitespace())
      .filter_map(|word| {
         let id = word
            .strip_prefix("<@!")
            .or_else(|| word.strip_prefix("<@"))
            .or_else(|| word.strip_prefix("<#"))
            .and_then(|mention| mention.strip_suffix('>'))
            .unwrap_or(word);
         if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
         }
         id.parse().ok()
      })
      .collect()
}

/// Who is ignored for good.
fn listed() -> Vec<u64> {
   typed_ids(&Options::load().ids)
}

/// False when the list couldn't be saved.
fn save(ignored: &[u64]) -> bool {
   let text = ignored
      .iter()
      .map(u64::to_string)
      .collect::<Vec<_>>()
      .join(", ");
   let saved = settings::set(IDS, &SettingValue::Text(text));
   if !saved {
      write(Level::Warn, "ignore-calls: the ignore list wasn't saved");
   }
   saved
}

/// Moves the list older versions kept for themselves into the setting.
fn adopt_old() {
   let Some(text) = storage::get(OLD_IGNORED) else {
      return;
   };
   let Some(saved) = Saved::parse(&text) else {
      write(
         Level::Warn,
         &format!("ignore-calls: unreadable {OLD_IGNORED}, left as it is"),
      );
      return;
   };
   let mut ignored = listed();
   let before = ignored.len();
   for id in saved.ids.iter().filter_map(|id| id.parse().ok()) {
      if !ignored.contains(&id) {
         ignored.push(id);
      }
   }
   if ignored.len() == before || save(&ignored) {
      storage::delete(OLD_IGNORED);
   }
}

fn unsaved(saved: bool) -> &'static str {
   if saved { "" } else { UNSAVED }
}

fn ignored(id: u64) -> bool {
   STATE.with_borrow(|state| state.for_now.contains(&id)) || listed().contains(&id)
}

/// Puts `id` on the saved list, or takes it off both lists, false when the
/// list couldn't be saved: one added is then ignored until restart. Repeating
/// it changes nothing more.
fn set_ignored(id: u64, on: bool) -> bool {
   let mut ignored = listed();
   let known = ignored.contains(&id);
   if on && !known {
      ignored.push(id);
   } else if !on {
      ignored.retain(|&known| known != id);
   }
   let saved = known == on || save(&ignored);
   STATE.with_borrow_mut(|state| {
      if saved || !on {
         state.for_now.retain(|&known| known != id);
      } else if !state.for_now.contains(&id) {
         state.for_now.push(id);
      }
   });
   saved
}

async fn named(id: u64) -> String {
   let query = format!(
      "WITH people AS (SELECT k, coalesce(json_extract(CAST(v AS TEXT), '$.global_name'), \
       json_extract(CAST(v AS TEXT), '$.username')) AS name FROM users) SELECT coalesce((SELECT \
       name FROM people WHERE k = '{id:020}'), (SELECT coalesce(nullif(json_extract(CAST(c.v AS \
       TEXT), '$.name'), ''), (SELECT group_concat(people.name, ' & ') FROM json_each(CAST(c.v AS \
       TEXT), '$.recipient_ids') AS other JOIN people ON people.k = printf('%020d', \
       other.value))) FROM channels c WHERE c.k LIKE '%{id:020}'))"
   );
   let rows = match sql(query, Vec::new()).await {
      Ok(rows) => rows.rows,
      Err(err) => {
         write(Level::Warn, &format!("ignore-calls: reading a name: {err}"));
         Vec::new()
      },
   };
   match rows.as_slice() {
      [row] if let [stores::Cell::Text(name)] = row.as_slice() => format!("{name} ({id})"),
      _ => id.to_string(),
   }
}

/// What else still silences calls once the saved list no longer does.
fn still_silenced() -> &'static str {
   if Options::load().all {
      ". Ignore every call is still on"
   } else {
      ""
   }
}

/// Follows people into and out of the calls `callers` knows, so a ring from
/// someone who joined after `CALL_CREATE` is still matched.
fn track(json: &Value, me: u64) {
   if json.kind() == Kind::Array {
      for item in json.items() {
         track(&item, me);
      }
      return;
   }
   let Some(user) = json.get("user_id").and_then(|id| id.unsigned()) else {
      return;
   };
   if user == me {
      return;
   }
   let channel = json.get("channel_id").and_then(|id| id.unsigned());
   STATE.with_borrow_mut(|state| {
      for (&call, users) in &mut state.callers {
         if Some(call) == channel {
            if !users.contains(&user) {
               users.push(user);
            }
         } else {
            users.retain(|&known| known != user);
         }
      }
   });
}

fn ids(value: Option<Value>) -> Vec<u64> {
   value.map_or_else(Vec::new, |list| {
      list.items().iter().filter_map(Value::unsigned).collect()
   })
}

/// Takes `me` out of the call's `ringing`, which is what makes Discord ring
/// and open its incoming call screen. The call itself stays, so it can still be
/// joined from its DM.
fn unring(payload: &Payload, json: &Value, me: u64, ringing: &[u64]) -> Result<(), String> {
   let kept = ringing
      .iter()
      .filter(|&&id| id != me)
      .map(|id| format!("\"{id}\""))
      .collect::<Vec<_>>()
      .join(",");
   let copy = Value::parse(&json.to_text()).ok_or("unreadable payload")?;
   if !copy.set("ringing", &format!("[{kept}]")) {
      return Err("payload is no object".to_owned());
   }
   set_raw_json(payload, &copy.to_text()).map_err(|err| err.name().to_owned())
}

/// The `CALL_UPDATE` that goes on with the call in `json` without ringing
/// `me`.
fn quiet(json: &Value, me: u64) -> String {
   let without_me = |key: &str| {
      let list = json.get(key)?;
      let kept = list
         .items()
         .iter()
         .filter(|id| id.unsigned() != Some(me))
         .map(Value::to_text)
         .collect::<Vec<_>>()
         .join(",");
      Some(format!("[{kept}]"))
   };
   let same = |key: &str| json.get(key).map(|value| value.to_text());
   let fields = [
      ("channel_id", same("channel_id")),
      ("guild_id", same("guild_id")),
      ("message_id", same("message_id")),
      ("region", same("region")),
      ("ringing", without_me("ringing")),
      ("ongoing_rings", without_me("ongoing_rings")),
   ];
   let fields = fields
      .into_iter()
      .filter_map(|(key, value)| Some(format!("\"{key}\":{}", value?)))
      .collect::<Vec<_>>()
      .join(",");
   format!("{{{fields}}}")
}

/// Puts the button on incoming calls, where the client has a place for it.
fn add_button() -> Option<Decorator> {
   let button = decorate(Hook::Button.into(), Decoration::IncomingCall.name(), 0).ok()?;
   button.set_pressable(true).ok()?;
   Some(button)
}

fn subscribe(hooks: &mut Vec<Subscription>, tag: Hook, event: &str) -> Result<(), String> {
   let all = Filter {
      channel: None,
      guild:   None,
      author:  None,
   };
   match intercept(tag.into(), event, all) {
      Ok(hook) => {
         hooks.push(hook);
         Ok(())
      },
      Err(GatewayError::NotInThisBuild) if event == CALL_UPDATE => {
         write(
            Level::Warn,
            "ignore-calls: no CALL_UPDATE in this build, rings into ongoing calls stay",
         );
         Ok(())
      },
      Err(GatewayError::NotInThisBuild) if tag == Hook::Voice => {
         write(
            Level::Warn,
            &format!(
               "ignore-calls: no {event} in this build, people joining a call later aren't matched"
            ),
         );
         Ok(())
      },
      Err(err) => Err(format!("{event}: {}", err.name())),
   }
}

fn note_group(channel: &Value) {
   if channel.get("type").and_then(|kind| kind.unsigned()) == Some(3)
      && let Some(id) = channel.get("id").and_then(|id| id.unsigned())
   {
      STATE.with_borrow_mut(|state| state.groups.insert(id));
   }
}

async fn load_groups() {
   let query = "SELECT json_extract(CAST(v AS TEXT), '$.id') FROM channels WHERE \
                json_extract(CAST(v AS TEXT), '$.type') = 3";
   match sql(query.to_owned(), Vec::new()).await {
      Ok(rows) => {
         let known = rows.rows.iter().filter_map(|row| {
            match row.first() {
               Some(stores::Cell::Text(id)) => id.parse::<u64>().ok(),
               _ => None,
            }
         });
         STATE.with_borrow_mut(|state| state.groups.extend(known));
      },
      Err(err) => write(Level::Warn, &format!("ignore-calls: reading groups: {err}")),
   }
}

fn choice(label: &str) -> Choice {
   Choice {
      label:  label.to_owned(),
      icon:   None,
      danger: false,
   }
}

fn row(tag: Hook, target: MenuTarget, label: &str, children: &[&str]) -> Option<Action> {
   let action = MenuAction {
      row:         choice(label),
      priority:    0,
      conditional: true,
      children:    children.iter().map(|label| choice(label)).collect(),
   };
   match add_menu_action(tag.into(), target, &action) {
      Ok(row) => Some(row),
      // Phones have neither menu, so they use the command alone.
      Err(UiError::NotOnThisPlatform) => None,
      Err(err) => {
         write(
            Level::Warn,
            &format!("ignore-calls: no {label} row: {}", err.name()),
         );
         None
      },
   }
}

struct IgnoreCalls;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [rewrite, surfaces],
   description: "Allows you to ignore calls from specific users or dm groups.",
   version: "0.3.0",
   author: "Prarambha369, rainyyyz, based on Equicord's IgnoreCalls by TheArmagan and thororen",
)]
impl Plugin for IgnoreCalls {
   async fn init() -> Result<(), String> {
      adopt_old();
      let mut hooks = Vec::new();
      subscribe(&mut hooks, Hook::CallCreate, Event::CallCreate.name())?;
      subscribe(&mut hooks, Hook::CallUpdate, CALL_UPDATE)?;
      subscribe(&mut hooks, Hook::CallDelete, Event::CallDelete.name())?;
      subscribe(&mut hooks, Hook::Voice, Event::VoiceStateUpdate.name())?;
      subscribe(&mut hooks, Hook::Voice, Event::VoiceStateUpdateBatch.name())?;
      let command = declare_command(
         Hook::Command.into(),
         "ignorecalls",
         "Ignore calls in this DM, or stop",
         None,
         // Desktop passes on only what a declared option holds.
         &CommandShape::Options(vec![CommandOption {
            name: "action".to_owned(),
            description: "See or empty the ignore list instead".to_owned(),
            choices: ["list", "clear"]
               .map(|action| {
                  OptionChoice {
                     name:  action.to_owned(),
                     value: ChoiceValue::Text(action.to_owned()),
                  }
               })
               .into(),
            ..Default::default()
         }]),
      )
      .map_err(|err| write(Level::Warn, &format!("ignore-calls: no command: {err:?}")))
      .ok();
      for (tag, event) in [
         (Hook::Ready, Event::Ready),
         (Hook::ReadySupplemental, Event::ReadySupplemental),
         (Hook::ChannelCreate, Event::ChannelCreate),
      ] {
         let all = Filter {
            channel: None,
            guild:   None,
            author:  None,
         };
         match listen(tag.into(), event.name(), all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!(
                     "ignore-calls: {}: {}, new groups get their rows after a restart",
                     event.name(),
                     err.name()
                  ),
               );
            },
         }
      }
      let rows = [MenuTarget::User, MenuTarget::Channel]
         .into_iter()
         .flat_map(|target| {
            [
               row(Hook::IgnoreMenu, target, "Ignore Calls", &[
                  "Permanently",
                  "Until Restart",
               ]),
               row(Hook::Ignore, target, "Ignore Calls", &[]),
               row(Hook::Unignore, target, "Stop Ignoring Calls", &[]),
            ]
         })
         .flatten()
         .collect();
      HELD.set(Some(Held {
         _hooks:   hooks,
         _command: command,
         _rows:    rows,
         _button:  add_button(),
      }));
      load_groups().await;
      Ok(())
   }

   async fn account_switched(_user: u64) {
      load_groups().await;
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      match tag {
         // Discord can send a group in either before caching it.
         Hook::Ready | Hook::ReadySupplemental => {
            for key in ["private_channels", "lazy_private_channels"] {
               if let Some(channels) = json.get(key) {
                  channels.items().iter().for_each(note_group);
               }
            }
            // The cache may not have been ready when the plugin started.
            if tag == Hook::Ready {
               load_groups().await;
            }
         },
         Hook::ChannelCreate => note_group(&json),
         _ => {},
      }
   }

   fn rewrite(tag: Hook, payload: &Payload) -> Verdict {
      let json = payload.json();
      if tag == Hook::Voice {
         if let Some(me) = current_user()
            && STATE.with_borrow(|state| !state.callers.is_empty())
         {
            track(&json, me);
         }
         return Verdict::Keep;
      }
      let Some(channel) = payload
         .channel()
         .or_else(|| json.get("channel_id").and_then(|id| id.unsigned()))
      else {
         return Verdict::Keep;
      };
      if tag == Hook::CallDelete {
         STATE.with_borrow_mut(|state| {
            state.callers.remove(&channel);
            state.noticed.remove(&channel);
            state.rings.remove(&channel);
         });
         return Verdict::Keep;
      }
      let Some(me) = current_user() else {
         return Verdict::Keep;
      };
      if let Some(states) = json.get("voice_states") {
         let users = states
            .items()
            .iter()
            .filter_map(|state| state.get("user_id").and_then(|id| id.unsigned()))
            .filter(|&id| id != me)
            .collect::<Vec<_>>();
         STATE.with_borrow_mut(|state| state.callers.insert(channel, users));
      }
      let ringing = ids(json.get("ringing"));
      if !ringing.contains(&me) {
         return Verdict::Keep;
      }
      let options = Options::load();
      let silence = options.all
         || ignored(channel)
         || STATE.with_borrow(|state| {
            state
               .callers
               .get(&channel)
               .is_some_and(|users| users.iter().any(|&id| ignored(id)))
         });
      if !silence {
         let ends = quiet(&json, me);
         STATE.with_borrow_mut(|state| state.rings.insert(channel, ends));
         return Verdict::Keep;
      }
      if let Err(err) = unring(payload, &json, me, &ringing) {
         write(Level::Warn, &format!("ignore-calls: {err}"));
         return Verdict::Keep;
      }
      if options.notice && STATE.with_borrow_mut(|state| state.noticed.insert(channel)) {
         defer(Hook::Notice.into(), channel);
      }
      Verdict::Keep
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag == Hook::Notice {
         toast("Silenced an incoming call");
      }
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      if tag != Hook::Button || ignored(id) {
         return None;
      }
      let detail = Detail {
         pieces: &[PieceDetail {
            tooltip: Some("Ignore"),
            ..PieceDetail::default()
         }],
         ..Detail::default()
      };
      let _ = call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      );
      Some(Rendered {
         pieces: vec![Piece {
            text:  String::new(),
            color: Some(0xffffffff),
            icons: vec![Glyph {
               art:   GlyphArt::Svg(DEAFEN.to_owned()),
               color: Some(0xffffffff),
               uri:   None,
            }],
         }],
         tint:   None,
      })
   }

   async fn ui_event(tag: Hook, event: UiEvent, place: Place) {
      if tag != Hook::Button || !matches!(event, UiEvent::Press) {
         return;
      }
      let ring = place
         .channel
         .and_then(|channel| STATE.with_borrow_mut(|state| state.rings.remove(&channel)));
      if let Some(ring) = ring
         && let Err(err) = enqueue(CALL_UPDATE, &ring)
      {
         write(Level::Warn, &format!("ignore-calls: {}", err.name()));
      }
   }

   async fn command(_tag: Hook, args: String, place: Place) -> Outcome {
      match args.as_str() {
         "list" => {
            let saved = listed();
            let for_now = STATE.with_borrow(|state| state.for_now.clone());
            if saved.is_empty() && for_now.is_empty() {
               return Outcome::Reply("No calls are ignored from here yet".to_owned());
            }
            let mut names = Vec::with_capacity(saved.len() + for_now.len());
            for id in saved {
               names.push(named(id).await);
            }
            for id in for_now {
               names.push(format!("{} until restart", named(id).await));
            }
            Outcome::Reply(format!("Ignoring calls from {}", names.join(", ")))
         },
         "clear" => {
            let saved = listed();
            if !saved.is_empty() && !save(&[]) {
               return Outcome::Reply(KEPT.to_owned());
            }
            let for_now = STATE.with_borrow_mut(|state| std::mem::take(&mut state.for_now));
            Outcome::Reply(format!(
               "Cleared the ignore list, {} removed{}",
               saved.len() + for_now.len(),
               still_silenced()
            ))
         },
         _ => {
            match (place.guild, place.channel) {
               (None, Some(channel)) => {
                  let now = !ignored(channel);
                  let saved = set_ignored(channel, now);
                  if !now && !saved {
                     return Outcome::Reply(KEPT.to_owned());
                  }
                  let reply = if now {
                     "Added this DM to the ignore list, so its calls won't ring"
                  } else {
                     "Took this DM off the ignore list"
                  };
                  let after = if now { "" } else { still_silenced() };
                  Outcome::Reply(format!("{reply}{}{after}", unsaved(saved)))
               },
               _ => Outcome::Reply("Open a DM or group DM to ignore its calls".to_owned()),
            }
         },
      }
   }

   fn menu_action_visible(tag: Hook, target: MenuTarget, id: u64) -> bool {
      if target == MenuTarget::Channel && !STATE.with_borrow(|state| state.groups.contains(&id)) {
         return false;
      }
      match tag {
         Hook::IgnoreMenu => !ignored(id) && Options::load().until_restart,
         Hook::Ignore => !ignored(id) && !Options::load().until_restart,
         Hook::Unignore => ignored(id),
         _ => false,
      }
   }

   async fn menu_action(tag: Hook, child: Option<u32>, target: MenuTarget, id: u64) {
      let (whom, whose) = if target == MenuTarget::Channel {
         ("this group", "its")
      } else {
         ("them", "their")
      };
      let text = match (tag, child) {
         (Hook::Ignore, _) | (Hook::IgnoreMenu, Some(0)) => {
            let saved = set_ignored(id, true);
            format!(
               "Added {whom} to the ignore list, so {whose} calls won't ring{}",
               unsaved(saved)
            )
         },
         (Hook::IgnoreMenu, Some(1)) => {
            // A row drawn before the id was saved can still be pressed.
            let already_saved = listed().contains(&id);
            STATE.with_borrow_mut(|state| {
               if !already_saved && !state.for_now.contains(&id) {
                  state.for_now.push(id);
               }
            });
            if already_saved {
               format!("Already ignoring {whom}")
            } else {
               format!("Ignoring {whom} until Discord restarts, so {whose} calls won't ring")
            }
         },
         (Hook::Unignore, _) => {
            if set_ignored(id, false) {
               format!("Took {whom} off the ignore list{}", still_silenced())
            } else {
               KEPT.to_owned()
            }
         },
         _ => return,
      };
      toast(&text);
   }
}
