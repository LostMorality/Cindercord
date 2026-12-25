use std::cell::RefCell;

use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   gateway::voice_states,
   host::{
      current_user,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_menu_action,
      choose,
      insert_composer,
   },
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

mod channels;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "marks:waitAfter",
      title = "",
      description = "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20"
   )]
   _wait_after_marks:   (),
   #[setting(
      key = "waitAfter",
      title = "Wait After",
      description = "Amount of API actions to perform before waiting (to avoid rate limits)",
      min = 1.0,
      max = 20.0,
      step = 1.0,
      default = 5.0
   )]
   wait_after:          f64,
   #[setting(
      key = "marks:waitSeconds",
      title = "",
      description = "1,1.5,2,2.5,3,3.5,4,4.5,5,5.5,6,6.5,7,7.5,8,8.5,9,9.5,10"
   )]
   _wait_seconds_marks: (),
   #[setting(
      key = "waitSeconds",
      title = "Wait Seconds",
      description = "Time to wait between each action (in seconds)",
      min = 1.0,
      max = 10.0,
      step = 0.5,
      default = 2.0
   )]
   wait_seconds:        f64,
}

const LABEL: &str = "Voice Tools";
const MOVE_LABEL: &str = "Move all";
/// How often a change Discord limits is sent again.
const RETRIES: u32 = 3;

#[derive(Clone, Copy)]
enum Tool {
   Mention,
   /// The change made to each member, as the API takes it.
   Patch(&'static str),
   Move,
}

const TOOLS: [(&str, Tool); 7] = [
   ("Mention all Users", Tool::Mention),
   ("Disconnect all", Tool::Patch(r#"{"channel_id":null}"#)),
   ("Mute all", Tool::Patch(r#"{"mute":true}"#)),
   ("Unmute all", Tool::Patch(r#"{"mute":false}"#)),
   ("Deafen all", Tool::Patch(r#"{"deaf":true}"#)),
   ("Undeafen all", Tool::Patch(r#"{"deaf":false}"#)),
   (MOVE_LABEL, Tool::Move),
];

#[derive(Default)]
struct State {
   placed: Vec<Listener>,
   menu:   Option<Action>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn row(label: &str) -> Choice {
   Choice {
      label:  label.to_owned(),
      icon:   None,
      danger: false,
   }
}

fn rows() -> Vec<Choice> {
   TOOLS.iter().map(|(label, _)| row(label)).collect()
}

/// The row where the original has it, just above the menu's last group.
fn place_row() -> Option<Vec<Listener>> {
   let on_channels = r#"{"target":"channel"}"#;
   [MenusKind::Rows, MenusKind::Pressed]
      .into_iter()
      .map(|kind| listen(0, Surface::Menus.name(), kind.name(), on_channels).ok())
      .collect()
}

/// `Voice Tools` as the menus surface takes it, each tool under its place in
/// `TOOLS`.
fn placed_row() -> String {
   let children = TOOLS
      .iter()
      .enumerate()
      .map(|(index, (label, _))| format!(r#"{{"id":"{index}","label":"{label}"}}"#))
      .collect::<Vec<_>>()
      .join(",");
   format!(r#"[{{"id":"voice-tools","label":"{LABEL}","alone":true,"children":[{children}]}}]"#)
}

/// The channel a menu surface payload is on.
fn menu_channel(payload: &Value) -> Option<u64> {
   channels::id(&payload.get("context")?, "channel_id")
}

fn users_in(channel: u64) -> Vec<u64> {
   voice_states(Some(channel))
      .into_iter()
      .map(|state| state.user)
      .collect()
}

fn others_in(channel: u64) -> Vec<u64> {
   let me = current_user();
   let mut users = users_in(channel);
   users.retain(|user| Some(*user) != me);
   users
}

/// The server whose call `channel` holds, `None` without one going on.
fn guild_of(channel: u64) -> Option<u64> {
   voice_states(Some(channel))
      .iter()
      .find_map(|state| state.guild)
}

fn mention(channel: u64) {
   let mentions = others_in(channel)
      .iter()
      .map(|user| format!("<@{user}>"))
      .collect::<Vec<_>>();
   if mentions.is_empty() {
      return;
   }
   if let Err(err) = insert_composer(&format!("{} ", mentions.join(" "))) {
      write(Level::Warn, &format!("typing the mentions: {}", err.name()));
   }
}

/// How long Discord wants a limited request to wait.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "clamped to a minute"
)]
fn limited_ms(answer: &str) -> u32 {
   let seconds = Value::parse(answer)
      .and_then(|answer| answer.get("retry_after")?.number())
      .unwrap_or(5.0);
   (seconds.clamp(0.0, 60.0) * 1000.0).ceil() as u32
}

/// Changes one member, waiting out Discord's rate limit.
async fn patch(path: &str, body: &str) -> Result<(), String> {
   let mut retries = RETRIES;
   loop {
      let response = send(Write {
         method: WriteMethod::Patch,
         path:   path.to_owned(),
         body:   Some(body.to_owned()),
      })
      .await
      .map_err(|err| err.name().to_owned())?;
      match response.status {
         200..300 => return Ok(()),
         429 if retries > 0 => {
            retries -= 1;
            sleep(limited_ms(&response.body)).await;
         },
         status => return Err(format!("HTTP {status}")),
      }
   }
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "both are clamped to their slider's range"
)]
async fn patch_all(guild: u64, users: Vec<u64>, body: &str) {
   for (done, user) in users.into_iter().enumerate() {
      // Read each time, as a change to the sliders reaches a run going on.
      let options = Options::load();
      let batch = options.wait_after.clamp(1.0, 20.0) as usize;
      if done > 0 && done % batch == 0 {
         sleep((options.wait_seconds.clamp(1.0, 10.0) * 1000.0) as u32).await;
      }
      if let Err(error) = patch(&format!("/guilds/{guild}/members/{user}"), body).await {
         write(
            Level::Error,
            &format!("VoiceChatUtilities failed to run: {error}"),
         );
      }
   }
}

/// Has you pick where everyone in `channel` goes, you included.
async fn move_all(guild: u64, channel: u64) {
   let mut targets = channels::voice_channels(guild).await;
   targets.retain(|target| target.id != channel);
   if targets.is_empty() {
      return;
   }
   let names = targets.iter().map(|target| row(&target.name)).collect();
   let picked = choose(Some(MOVE_LABEL.to_owned()), None, names).await;
   let target = picked
      .and_then(|index| usize::try_from(index).ok())
      .and_then(|index| targets.get(index));
   if let Some(target) = target {
      let body = format!(r#"{{"channel_id":"{}"}}"#, target.id);
      patch_all(guild, users_in(channel), &body).await;
   }
}

async fn use_tool(index: u32, channel: u64) {
   let tool = usize::try_from(index).ok().and_then(|index| TOOLS.get(index));
   let (Some((_, tool)), Some(guild)) = (tool, guild_of(channel)) else {
      return;
   };
   match tool {
      Tool::Mention => mention(channel),
      Tool::Patch(body) => patch_all(guild, others_in(channel), body).await,
      Tool::Move => move_all(guild, channel).await,
   }
}

struct VoiceChatUtils;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, discord_write, surfaces],
   description: "This plugin allows you to perform multiple actions on an entire channel (move, mute, disconnect, etc.) (originally by dutake)",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "D3SOX, nickwoah",
)]
impl Plugin for VoiceChatUtils {
   async fn init() -> Result<(), String> {
      let placed = place_row();
      let menu = if placed.is_some() {
         None
      } else {
         let added = add_menu_action(0, MenuTarget::Channel, &MenuAction {
            row:         row(LABEL),
            priority:    0,
            conditional: true,
            children:    rows(),
         });
         Some(added.map_err(|err| format!("no menu row on channels: {}", err.name()))?)
      };
      STATE.with_borrow_mut(|state| {
         state.placed = placed.unwrap_or_default();
         state.menu = menu;
      });
      Ok(())
   }

   fn menu_action_visible(_tag: u32, _target: MenuTarget, channel: u64) -> bool {
      // Only voice and stage channels hold a call in a server.
      guild_of(channel).is_some()
   }

   async fn menu_action(_tag: u32, child: Option<u32>, _target: MenuTarget, channel: u64) {
      // Phones press the row itself, as they have no submenus.
      let picked = match child {
         Some(child) => Some(child),
         None => choose(Some(LABEL.to_owned()), None, rows()).await,
      };
      if let Some(picked) = picked {
         use_tool(picked, channel).await;
      }
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      guild_of(menu_channel(&Value::parse(&payload)?)?)?;
      Some(placed_row())
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      let tool = pressed
         .get("child")
         .and_then(|child| child.text()?.parse().ok());
      if let (Some(tool), Some(channel)) = (tool, menu_channel(&pressed)) {
         use_tool(tool, channel).await;
      }
   }
}
