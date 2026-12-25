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
   surfaces::{
      Listener,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      UiError,
      add_menu_action,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   MenusKind,
   Surface,
};

/// The SDK names no `CALL_UPDATE`, which carries the rings Discord sends again
/// into a call already going.
const CALL_UPDATE: &str = "CALL_UPDATE";
const TEMPORARY: &str = "Temporarily Ignore Calls";
const PERMANENT: &str = "Permanently Ignore Calls";
/// The rows' ids on the `menus` surface.
const TEMPORARY_ROW: &str = "ignore-calls-temp";
const PERMANENT_ROW: &str = "ignore-calls-perm";
/// The setting that holds who is ignored for good.
const IDS: &str = "ids";
/// Where versions before 0.2 kept what the menu and `/ignorecalls` added.
const OLD_IGNORED: &str = "ignored";
/// Said when a change couldn't be saved.
const UNSAVED: &str = "Couldn't save the ignore list";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "ids",
      title = "Permanently Ignored Users",
      description = "User IDs (comma + space) who should be permanetly ignored",
      default = ""
   )]
   ids:    String,
   #[setting(
      key = "all",
      title = "Ignore every call",
      description = "Never ring for any incoming call. Calls still show in their DM, where you \
                     can join them",
      default = false
   )]
   all:    bool,
   #[setting(
      key = "notice",
      title = "Show a notice",
      description = "Show a toast when a call is silenced, so it isn't missed entirely",
      default = true
   )]
   notice: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   CallCreate,
   CallUpdate,
   CallDelete,
   Voice,
   Command,
   Temporary,
   Permanent,
   Rows,
   Pressed,
   Notice,
}

#[derive(sunbird_sdk::FromJson)]
struct Saved {
   ids: Vec<String>,
}

/// What the plugin holds. Dropping it takes the hooks, command and rows down.
struct Held {
   _hooks:     Vec<Subscription>,
   _command:   Option<Command>,
   _rows:      Vec<Action>,
   _listeners: Vec<Listener>,
}

#[derive(Default)]
struct State {
   /// Users and channels ignored until Discord restarts.
   temporary: HashSet<u64>,
   /// Who else is in each ongoing call, from `CALL_CREATE` and later voice
   /// state updates, since `CALL_UPDATE` carries no voice states.
   callers:   HashMap<u64, Vec<u64>>,
   /// Calls already announced, so each repeated ring doesn't toast again.
   noticed:   HashSet<u64>,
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

fn ignored(id: u64) -> bool {
   listed().contains(&id)
}

fn temporarily(id: u64) -> bool {
   STATE.with_borrow(|state| state.temporary.contains(&id))
}

/// Puts `id` on the saved list or takes it off, false when the list couldn't
/// be saved. Repeating it changes nothing more.
fn set_ignored(id: u64, on: bool) -> bool {
   let mut ignored = listed();
   if ignored.contains(&id) == on {
      return true;
   }
   if on {
      ignored.push(id);
   } else {
      ignored.retain(|&known| known != id);
   }
   save(&ignored)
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

/// Has the `menus` surface ask for rows on `target`, and tell of presses on
/// them.
fn listen_rows(target: &str) -> Result<[Listener; 2], UiError> {
   let menus = Surface::Menus.name();
   let options = format!(r#"{{"target":"{target}"}}"#);
   Ok([
      listen(Hook::Rows.into(), menus, MenusKind::Rows.name(), &options)?,
      listen(
         Hook::Pressed.into(),
         menus,
         MenusKind::Pressed.name(),
         &options,
      )?,
   ])
}

/// The person or group DM a `menus` surface payload is about.
fn menu_id(payload: &Value) -> Option<u64> {
   let context = payload.get("context")?;
   ["user_id", "channel_id"]
      .iter()
      .find_map(|key| context.get(key)?.unsigned())
}

fn surface_rows(id: u64) -> String {
   format!(
      r#"[{{"id":"{TEMPORARY_ROW}","label":"{TEMPORARY}","apart":true,"checked":{}}},{{"id":"{PERMANENT_ROW}","label":"{PERMANENT}","checked":{}}}]"#,
      temporarily(id),
      ignored(id)
   )
}

/// Flips one of the two rows for `id`. The row's checkbox tells the state, so
/// only a failure says something.
fn toggle(tag: Hook, id: u64) {
   match tag {
      Hook::Temporary => {
         STATE.with_borrow_mut(|state| {
            if !state.temporary.remove(&id) {
               state.temporary.insert(id);
            }
         });
      },
      Hook::Permanent => {
         if !set_ignored(id, !ignored(id)) {
            toast(UNSAVED);
         }
      },
      _ => {},
   }
}

fn row(tag: Hook, label: &str) -> Option<Action> {
   let action = MenuAction {
      row:         Choice {
         label:  label.to_owned(),
         icon:   None,
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   };
   match add_menu_action(tag.into(), MenuTarget::User, &action) {
      Ok(row) => Some(row),
      // Phones have no person menu, so they use the command alone.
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
   version: "0.2.0",
   author: "Prarambha369, based on Equicord's IgnoreCalls by TheArmagan and thororen",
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
      let surface =
         listen_rows("user").and_then(|people| listen_rows("gdm").map(|groups| (people, groups)));
      let (listeners, rows) = match surface {
         Ok((people, groups)) => (people.into_iter().chain(groups).collect(), Vec::new()),
         Err(_) => {
            let rows = [
               row(Hook::Temporary, TEMPORARY),
               row(Hook::Permanent, PERMANENT),
            ];
            (Vec::new(), rows.into_iter().flatten().collect())
         },
      };
      HELD.set(Some(Held {
         _hooks:     hooks,
         _command:   command,
         _rows:      rows,
         _listeners: listeners,
      }));
      Ok(())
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
      let permanent = typed_ids(&options.ids);
      let listed = |id: u64| permanent.contains(&id) || temporarily(id);
      let silence = options.all
         || listed(channel)
         || STATE.with_borrow(|state| {
            state
               .callers
               .get(&channel)
               .is_some_and(|users| users.iter().any(|&id| listed(id)))
         });
      if !silence {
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

   async fn command(_tag: Hook, args: String, place: Place) -> Outcome {
      match args.as_str() {
         "list" => {
            let mut ignored_ids = listed();
            STATE.with_borrow(|state| {
               for &id in &state.temporary {
                  if !ignored_ids.contains(&id) {
                     ignored_ids.push(id);
                  }
               }
            });
            if ignored_ids.is_empty() {
               return Outcome::Reply("No calls are ignored from here yet".to_owned());
            }
            let mut listed = Vec::with_capacity(ignored_ids.len());
            for id in ignored_ids {
               listed.push(named(id).await);
            }
            Outcome::Reply(format!("Ignoring calls from {}", listed.join(", ")))
         },
         "clear" => {
            let mut ignored = listed();
            if !ignored.is_empty() && !save(&[]) {
               return Outcome::Reply(UNSAVED.to_owned());
            }
            let temporary = STATE.with_borrow_mut(|state| std::mem::take(&mut state.temporary));
            for id in temporary {
               if !ignored.contains(&id) {
                  ignored.push(id);
               }
            }
            Outcome::Reply(format!(
               "Cleared the ignore list, {} removed{}",
               ignored.len(),
               still_silenced()
            ))
         },
         _ => {
            match (place.guild, place.channel) {
               (None, Some(channel)) => {
                  let now = !ignored(channel);
                  if !set_ignored(channel, now) {
                     return Outcome::Reply(UNSAVED.to_owned());
                  }
                  let reply = if now {
                     "Added this DM to the ignore list, so its calls won't ring"
                  } else {
                     "Took this DM off the ignore list"
                  };
                  let after = if now { "" } else { still_silenced() };
                  Outcome::Reply(format!("{reply}{after}"))
               },
               _ => Outcome::Reply("Open a DM or group DM to ignore its calls".to_owned()),
            }
         },
      }
   }

   fn menu_action_visible(tag: Hook, _target: MenuTarget, _id: u64) -> bool {
      matches!(tag, Hook::Temporary | Hook::Permanent)
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      toggle(tag, id);
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::Rows {
         return None;
      }
      menu_id(&Value::parse(&payload)?).map(surface_rows)
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::Pressed {
         return;
      }
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      let row = match pressed.get("id").and_then(|id| id.text()).as_deref() {
         Some(TEMPORARY_ROW) => Hook::Temporary,
         Some(PERMANENT_ROW) => Hook::Permanent,
         _ => return,
      };
      if let Some(id) = menu_id(&pressed) {
         toggle(row, id);
      }
   }
}
