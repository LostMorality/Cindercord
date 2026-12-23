//! Keeps others from seeing that you are typing: everywhere, or only in the
//! servers and channels you pick, with a chat bar button to flip it on the
//! spot. Can also hide other people's typing indicators.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      BTreeMap,
      BTreeSet,
   },
};

use exports::sunbird::plugin::{
   discord_write_handler,
   messages_handler::Verdict,
   rewrite_handler,
   ui_handler,
};
use sunbird::plugin::{
   commands::{
      Choice,
      ChoiceValue,
      Command,
      CommandOption,
      CommandShape,
      Invocation,
      OptionKind,
      OptionValue,
      Outcome,
      declare_command,
   },
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::intercept_requests,
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      now,
      running_on,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   plugins::open_settings,
   rewrite::intercept,
   settings::{
      Value as SettingValue,
      set as set_setting,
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
   types::{
      Icon,
      Place,
      Platform,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      mount,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   Event,
   Slot,
   Surface,
};

/// Storage: the chat bar's global flip, while it differs from the setting.
const GLOBAL_KEY: &str = "enabled";
/// Storage: ids the chat bar flipped against the location setting, per mode.
const FLIPPED_HIDDEN_KEY: &str = "flipped_hidden";
const FLIPPED_SHOWN_KEY: &str = "flipped_shown";

const BUTTON_TAG: u32 = 0;
const TYPING_TAG: u32 = 1;
const SEND_TAG: u32 = 2;
const GATEWAY_TAG: u32 = 3;
const OTHERS_TAG: u32 = 4;
const CONTEXT_TAG: u32 = 5;
const COMMAND_TAG: u32 = 6;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Action {
   #[choice(value = "global", label = "Turn it on or off everywhere")]
   Global,
   #[choice(value = "channel", label = "Turn it on or off in this channel")]
   Channel,
   #[choice(value = "guild", label = "Turn it on or off in this server")]
   Guild,
   #[choice(value = "settings", label = "Open the settings")]
   Settings,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "enabled",
      title = "Silent typing",
      description = "Keep others from seeing that you are typing",
      default = true
   )]
   enabled:            bool,
   #[setting(
      key = "defaultHidden",
      title = "Hide everywhere by default",
      description = "On: typing is hidden except in the places under Show typing in. Off: typing shows except in the places under Hide typing in",
      default = true
   )]
   default_hidden:     bool,
   #[setting(
      key = "disabledLocations",
      title = "Show typing in",
      description = "Server, channel and DM ids where typing still shows, comma separated. Used while Hide everywhere by default is on",
      default = ""
   )]
   disabled_locations: String,
   #[setting(
      key = "enabledLocations",
      title = "Hide typing in",
      description = "Server, channel and DM ids where typing is hidden, comma separated. Used while Hide everywhere by default is off",
      default = ""
   )]
   enabled_locations:  String,
   #[setting(
      key = "alwaysEnableInActiveVoiceChat",
      title = "Show in my voice chat",
      description = "Typing always shows in the chat of the voice channel you are in",
      default = false
   )]
   voice_chat:         bool,
   #[setting(
      key = "temporaryEnableThresholdServers",
      title = "Show after sending (servers)",
      description = "Seconds typing shows in a server channel after you send a message there. 0 turns it off",
      default = 0.0
   )]
   after_send_servers: f64,
   #[setting(
      key = "temporaryEnableThresholdDirectMessages",
      title = "Show after sending (DMs)",
      description = "Seconds typing shows in a DM after you send a message there. 0 turns it off",
      default = 0.0
   )]
   after_send_dms:     f64,
   #[setting(
      key = "hideChatBoxTypingIndicators",
      title = "Hide others typing",
      description = "Hides the line above the chat bar that says who is typing",
      default = false
   )]
   hide_chat_bar:      bool,
   #[setting(
      key = "hideMembersListTypingIndicators",
      title = "Hide in member list",
      description = "Hides the typing dots next to people in the member list",
      default = false
   )]
   hide_members:       bool,
   #[setting(
      key = "hideDmListTypingIndicators",
      title = "Hide in DM list",
      description = "Hides the typing dots on conversations in the DM list",
      default = false
   )]
   hide_dm_list:       bool,
   #[setting(
      key = "chatIcon",
      title = "Chat bar button",
      description = "Show the Silent typing button in the chat bar",
      default = true
   )]
   show_button:        bool,
   #[setting(
      key = "chatIconLeftClickAction",
      title = "Button click",
      description = "What clicking the chat bar button does",
      default = Action::Channel
   )]
   click:              Action,
   #[setting(
      key = "chatIconRightClickAction",
      title = "Button right click",
      description = "What right clicking the chat bar button does",
      default = Action::Global
   )]
   right_click:        Action,
   #[setting(
      key = "chatIconMiddleClickAction",
      title = "Button middle click",
      description = "What middle clicking the chat bar button does",
      default = Action::Settings
   )]
   middle_click:       Action,
}

// The original's keyboard, struck through in red with a gap cut around the line
// while typing is hidden. The cut goes over the drawing as a whole, since the
// keyboard is moved into place.
fn glyph(struck: bool) -> String {
   let (open, close) = if struck {
      (
         r##"<defs><mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24"><path fill="#fff" d="M0 0h24v24H0Z"/><path stroke="#000" stroke-width="5.99068" d="M0 24 24 0"/></mask></defs><g mask="url(#cut)">"##,
         r##"</g><path class="status-danger" fill="#f23f43" d="m21.178 1.70703 1.414 1.414L4.12103 21.593l-1.414-1.415L21.178 1.70703Z"/>"##,
      )
   } else {
      ("<g>", "</g>")
   };
   format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">{open}<path fill="currentColor" transform="translate(2 3)" d="{KEYBOARD}"/>{close}</svg>"##
   )
}

const KEYBOARD: &str = concat!(
   "M18.333 15.556H1.667a1.667 1.667 0 0 1 -1.667 -1.667v-10a1.667 1.667 0 0 1 1.667 ",
   "-1.667h16.667a1.667 1.667 0 0 1 1.667 1.667v10a1.667 1.667 0 0 1 -1.667 1.667M4.444 ",
   "6.25V4.861a0.417 0.417 0 0 0 -0.417 -0.417H2.639a0.417 0.417 0 0 0 -0.417 ",
   "0.417V6.25a0.417 0.417 0 0 0 0.417 0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m3.333 ",
   "0V4.861a0.417 0.417 0 0 0 -0.417 -0.417H5.973a0.417 0.417 0 0 0 -0.417 0.417V6.25a0.417 ",
   "0.417 0 0 0 0.417 0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m3.333 0V4.861a0.417 0.417 0",
   " 0 0 -0.417 -0.417h-1.389a0.417 0.417 0 0 0 -0.417 0.417V6.25a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m3.333 0V4.861a0.417 0.417 0 0 0 -0.417 ",
   "-0.417h-1.389a0.417 0.417 0 0 0 -0.417 0.417V6.25a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m3.333 0V4.861a0.417 0.417 0 0 0 -0.417 ",
   "-0.417h-1.389a0.417 0.417 0 0 0 -0.417 0.417V6.25a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m-11.667 3.333V8.194a0.417 0.417 0 0 0 -0.417 ",
   "-0.417H4.306a0.417 0.417 0 0 0 -0.417 0.417V9.583a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m3.333 0V8.194a0.417 0.417 0 0 0 -0.417 ",
   "-0.417H7.639a0.417 0.417 0 0 0 -0.417 0.417V9.583a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m3.333 0V8.194a0.417 0.417 0 0 0 -0.417 ",
   "-0.417h-1.389a0.417 0.417 0 0 0 -0.417 0.417V9.583a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m3.333 0V8.194a0.417 0.417 0 0 0 -0.417 ",
   "-0.417h-1.389a0.417 0.417 0 0 0 -0.417 0.417V9.583a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m-11.667 3.333v-1.389a0.417 0.417 0 0 0 -0.417",
   " -0.417H2.639a0.417 0.417 0 0 0 -0.417 0.417V12.917a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417m10 0v-1.389a0.417 0.417 0 0 0 -0.417 ",
   "-0.417H5.973a0.417 0.417 0 0 0 -0.417 0.417V12.917a0.417 0.417 0 0 0 0.417 ",
   "0.417h8.056a0.417 0.417 0 0 0 0.417 -0.417m3.333 0v-1.389a0.417 0.417 0 0 0 -0.417 ",
   "-0.417h-1.389a0.417 0.417 0 0 0 -0.417 0.417V12.917a0.417 0.417 0 0 0 0.417 ",
   "0.417h1.389a0.417 0.417 0 0 0 0.417 -0.417",
);


/// What the plugin knows beyond its settings.
#[derive(Default)]
struct State {
   options:   Option<Options>,
   /// The chat bar's global flip, when it differs from the setting.
   global:    Option<bool>,
   /// Ids the chat bar flipped against the location setting, per mode.
   flipped:   [BTreeSet<u64>; 2],
   /// The server of each channel seen, for channels outside any server `None`.
   guild_of:  BTreeMap<u64, Option<u64>>,
   /// When you last sent a message in each channel, in Unix milliseconds.
   sent_at:   BTreeMap<u64, u64>,
   /// The voice channel you are connected to.
   voice:     Option<u64>,
   button:    Option<Toggle>,
   _typing:   Option<Interceptor>,
   _send:     Option<SendHook>,
   _gateway:  Vec<Subscription>,
   _others:   Option<Subscription>,
   _context:  Option<Listener>,
   _command:  Option<Command>,
}

/// The composer button and the mount that keeps it drawn.
struct Toggle {
   node:     Node,
   _mounted: Mounted,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   /// The channel the button last drew for.
   static SHOWN_FOR: Cell<Option<u64>> = const { Cell::new(None) };
}

fn ids(list: &str) -> BTreeSet<u64> {
   list
      .split(|c: char| c == ',' || c.is_whitespace())
      .filter_map(|id| id.trim().trim_matches('"').parse().ok())
      .collect()
}

fn load_ids(key: &str) -> BTreeSet<u64> {
   storage::get(key).map(|text| ids(&text)).unwrap_or_default()
}

fn save_ids(key: &str, set: &BTreeSet<u64>) {
   let text = set.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
   let saved = if set.is_empty() {
      storage::delete(key);
      Ok(())
   } else {
      storage::set(key, &text.to_json())
   };
   if let Err(err) = saved {
      write(Level::Warn, &format!("saving {key}: {}", err.name()));
   }
}

impl State {
   fn options(&self) -> &Options {
      self.options.as_ref().expect("init loads the options first")
   }

   fn enabled(&self) -> bool {
      self.global.unwrap_or(self.options().enabled)
   }

   fn mode(&self) -> usize {
      usize::from(!self.options().default_hidden)
   }

   /// The ids that go against the default: the setting's list with the chat
   /// bar's flips applied.
   fn listed(&self) -> BTreeSet<u64> {
      let options = self.options();
      let setting = if options.default_hidden {
         &options.disabled_locations
      } else {
         &options.enabled_locations
      };
      ids(setting)
         .symmetric_difference(&self.flipped[self.mode()])
         .copied()
         .collect()
   }

   /// Whether the settings and lists hide typing in `channel`, the way the
   /// button shows it.
   fn hidden_in(&self, channel: u64) -> bool {
      if !self.enabled() {
         return false;
      }
      let listed = self.listed();
      let guild = self.guild_of.get(&channel).copied().flatten();
      let in_list = listed.contains(&channel) || guild.is_some_and(|guild| listed.contains(&guild));
      self.options().default_hidden != in_list
   }

   /// Why typing shows in `channel` despite being hidden there, if it does.
   fn shown_anyway(&self, channel: u64) -> Option<&'static str> {
      let options = self.options();
      if options.voice_chat && self.voice == Some(channel) {
         return Some("Typing shows: voice chat");
      }
      let seconds = match self.guild_of.get(&channel) {
         Some(None) => options.after_send_dms,
         _ => options.after_send_servers,
      };
      if seconds <= 0.0 {
         return None;
      }
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a positive setting in seconds"
      )]
      let window = (seconds.min(86_400.0) * 1000.0) as u64;
      let sent = self.sent_at.get(&channel)?;
      (now() < sent.saturating_add(window)).then_some("Typing shows: just sent")
   }

   fn hides(&self, channel: u64) -> bool {
      self.hidden_in(channel) && self.shown_anyway(channel).is_none()
   }

   /// The button's look for `channel`, struck through while typing is hidden.
   fn look(&self, channel: Option<u64>) -> Component {
      let (label, struck) = match channel {
         _ if !self.enabled() => ("Typing shows (all)", false),
         None => ("Typing hidden", true),
         Some(channel) => {
            match (self.hidden_in(channel), self.shown_anyway(channel)) {
               (true, Some(why)) => (why, false),
               (true, None) => ("Typing hidden here", true),
               (false, _) => ("Typing shows here", false),
            }
         },
      };
      Component::Button(Button {
         label:    label.to_owned(),
         icon:     Some(Icon::Svg(glyph(struck))),
         style:    ButtonStyle::Icon,
         active:   struck,
         disabled: false,
      })
   }

   /// Redraws the button for the channel it last drew for.
   fn refresh(&self) {
      if let Some(button) = &self.button {
         let _ = button.node.update(&self.look(SHOWN_FOR.get()));
      }
   }

   fn learn_channel(&mut self, channel: Option<u64>, guild: Option<u64>) {
      if let Some(channel) = channel {
         if guild.is_some() || !self.guild_of.contains_key(&channel) {
            self.guild_of.insert(channel, guild);
         }
      }
   }
}

fn mount_button(state: &mut State) {
   if !matches!(
      running_on(),
      Platform::Windows | Platform::Linux | Platform::Macos
   ) {
      return;
   }
   let node = match Node::create(BUTTON_TAG, &state.look(SHOWN_FOR.get())) {
      Ok(node) => node,
      Err(err) => {
         write(Level::Info, &format!("no composer button: {}", err.name()));
         return;
      },
   };
   match mount(Slot::ComposerActions.name(), &node) {
      Ok(mounted) => {
         state.button = Some(Toggle {
            node,
            _mounted: mounted,
         });
      },
      Err(err) => write(Level::Info, &format!("no composer button: {}", err.name())),
   }
}

/// Flips `id` against the current mode's list.
fn flip(state: &mut State, id: u64) {
   let mode = state.mode();
   if !state.flipped[mode].remove(&id) {
      state.flipped[mode].insert(id);
   }
   let key = if mode == 0 {
      FLIPPED_HIDDEN_KEY
   } else {
      FLIPPED_SHOWN_KEY
   };
   save_ids(key, &state.flipped[mode]);
}

fn act(action: Action, place: &Place) {
   if action == Action::Settings {
      if let Err(err) = open_settings() {
         write(Level::Warn, &format!("opening settings: {err}"));
      }
      return;
   }
   STATE.with_borrow_mut(|state| {
      state.learn_channel(place.channel, place.guild);
      match action {
         Action::Global => {
            let on = !state.enabled();
            state.global = (on != state.options().enabled).then_some(on);
            let saved = match state.global {
               Some(on) => storage::set(GLOBAL_KEY, if on { "true" } else { "false" }),
               None => {
                  storage::delete(GLOBAL_KEY);
                  Ok(())
               },
            };
            if let Err(err) = saved {
               write(Level::Warn, &format!("saving {GLOBAL_KEY}: {}", err.name()));
            }
         },
         Action::Channel => {
            if let Some(channel) = place.channel {
               flip(state, channel);
            }
         },
         Action::Guild => {
            if let Some(guild) = place.guild {
               flip(state, guild);
            }
         },
         Action::Settings => {},
      }
      if place.channel.is_some() {
         SHOWN_FOR.set(place.channel);
      }
      state.refresh();
   });
}

/// Takes freshly loaded `options`: the typing hooks, the button and its look.
fn apply(state: &mut State, options: Options) {
   let show_button = options.show_button;
   state.options = Some(options);
   sync_others(state);
   if show_button && state.button.is_none() {
      mount_button(state);
   } else if !show_button {
      state.button = None;
   }
   state.refresh();
}

/// The original's switches `/silent-typing` sets, by option name.
const COMMAND_SWITCHES: [(&str, &str, &str); 5] = [
   (
      "chat-bar-indicators",
      "hideChatBoxTypingIndicators",
      "Hide other users' typing indicators from above the chat bar",
   ),
   (
      "members-list-indicators",
      "hideMembersListTypingIndicators",
      "Hide other users' typing indicators from the members list",
   ),
   (
      "dm-list-indicators",
      "hideDmListTypingIndicators",
      "Hide typing indicators on conversations in the DM list",
   ),
   ("chat-icon", "chatIcon", "Show the Silent typing button in the chat bar"),
   (
      "default-hidden",
      "defaultHidden",
      "Whether to hide typing in DMs, channels and servers by default",
   ),
];

fn command_shape() -> CommandShape {
   let place = |name: &str, value: &str| Choice {
      name:  name.to_owned(),
      value: ChoiceValue::Text(value.to_owned()),
   };
   let mut options = vec![CommandOption {
      name: "toggle".to_owned(),
      description: "Toggle it globally, for the channel, or for the server".to_owned(),
      kind: OptionKind::Text,
      required: false,
      choices: vec![
         place("Global", "global"),
         place("Channel", "channel"),
         place("Guild", "guild"),
      ],
      ..Default::default()
   }];
   options.extend(COMMAND_SWITCHES.iter().map(|(name, _, description)| {
      CommandOption {
         name: (*name).to_owned(),
         description: (*description).to_owned(),
         kind: OptionKind::Boolean,
         required: false,
         ..Default::default()
      }
   }));
   CommandShape::Options(options)
}

fn run_command(invocation: &Invocation, place: &Place) -> String {
   let mut updated = false;
   for argument in &invocation.arguments {
      match (argument.name.as_str(), &argument.value) {
         ("toggle", OptionValue::Text(location)) => {
            let action = match location.as_str() {
               "global" => Action::Global,
               "guild" => Action::Guild,
               _ => Action::Channel,
            };
            act(action, place);
            updated = true;
         },
         (name, OptionValue::Boolean(on)) => {
            if let Some((_, key, _)) = COMMAND_SWITCHES.iter().find(|(option, ..)| *option == name)
               && set_setting(key, &SettingValue::Switch(*on))
            {
               updated = true;
            }
         },
         _ => {},
      }
   }
   if updated {
      STATE.with_borrow_mut(|state| apply(state, Options::load()));
      "Silent typing settings updated.".to_owned()
   } else {
      "No changes made to silent typing settings.".to_owned()
   }
}

/// The server and channel ids Discord already cached.
async fn seed_channels() {
   let query = "SELECT k, json_extract(CAST(v AS TEXT), '$.guild_id') FROM channels";
   let Ok(rows) = sql(query.to_owned(), Vec::new()).await else {
      return;
   };
   let id = |cell: Option<stores::Cell>| {
      match cell {
         Some(stores::Cell::Integer(id)) => u64::try_from(id).ok(),
         Some(stores::Cell::Text(id)) => id.parse().ok(),
         _ => None,
      }
   };
   STATE.with_borrow_mut(|state| {
      for row in rows.rows {
         let mut cells = row.into_iter();
         if let Some(channel) = id(cells.next()) {
            let guild = id(cells.next());
            state.guild_of.entry(channel).or_insert(guild);
         }
      }
   });
}

fn learn_ready(state: &mut State, json: &Value) {
   let me = current_user();
   for guild in json.get("guilds").map(|guilds| guilds.items()).unwrap_or_default() {
      let Some(id) = guild.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      for list in ["channels", "threads"] {
         for channel in guild.get(list).map(|list| list.items()).unwrap_or_default() {
            if let Some(channel) = channel.get("id").and_then(|id| id.unsigned()) {
               state.guild_of.insert(channel, Some(id));
            }
         }
      }
      for voice in guild.get("voice_states").map(|list| list.items()).unwrap_or_default() {
         if me.is_some() && voice.get("user_id").and_then(|id| id.unsigned()) == me {
            state.voice = voice.get("channel_id").and_then(|id| id.unsigned());
         }
      }
   }
   for channel in json.get("private_channels").map(|list| list.items()).unwrap_or_default() {
      if let Some(channel) = channel.get("id").and_then(|id| id.unsigned()) {
         state.guild_of.insert(channel, None);
      }
   }
}

fn sync_others(state: &mut State) {
   let options = state.options();
   let wanted = options.hide_chat_bar || options.hide_members || options.hide_dm_list;
   if wanted && state._others.is_none() {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      match intercept(OTHERS_TAG, Event::TypingStart.name(), all) {
         Ok(subscription) => state._others = Some(subscription),
         Err(err) => write(Level::Warn, &format!("hiding typing: {err:?}")),
      }
   } else if !wanted {
      state._others = None;
   }
}

struct SilentTyping;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [discord_write, gateway, rewrite, messages, plugins, surfaces],
   description: "Hide that you are typing, everywhere or in the places you pick",
   version: "2.0.2",
   author: "mantikafasi, TANK-49",
)]
impl Plugin for SilentTyping {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      STATE.with_borrow_mut(|state| {
         state.global = storage::get(GLOBAL_KEY)
            .map(|text| text == "true")
            .filter(|on| *on != options.enabled);
         state.flipped = [load_ids(FLIPPED_HIDDEN_KEY), load_ids(FLIPPED_SHOWN_KEY)];
         let show_button = options.show_button;
         state.options = Some(options);
         if show_button {
            mount_button(state);
         }
         state._typing = Some(intercept_requests(TYPING_TAG, &Route {
            method:   Some(Method::Post),
            endpoint: Api::Typing.into(),
         }));
         state._send = Some(hook_send(SEND_TAG));
         state._gateway = [Event::Ready, Event::ChannelCreate, Event::VoiceStateUpdate]
            .into_iter()
            .filter_map(|event| subscribe(GATEWAY_TAG, event.name(), all).ok())
            .collect();
         sync_others(state);
         match listen(CONTEXT_TAG, Surface::Composer.name(), ComposerKind::ButtonContext.name(), "null") {
            Ok(listener) => state._context = Some(listener),
            Err(err) => write(Level::Info, &format!("no button right click: {}", err.name())),
         }
         match declare_command(
            COMMAND_TAG,
            "silent-typing",
            "Hide your typing indicator from chat",
            None,
            &command_shape(),
         ) {
            Ok(command) => state._command = Some(command),
            Err(err) => write(Level::Info, &format!("no /silent-typing: {err:?}")),
         }
      });
      seed_channels().await;
      Ok(())
   }

   fn discord_request(
      _tag: u32,
      request: Request,
      _body: &Body,
   ) -> discord_write_handler::RequestVerdict {
      let hide = STATE.with_borrow_mut(|state| {
         let Some(channel) = request.channel else {
            return state.enabled() && state.options().default_hidden;
         };
         state.learn_channel(Some(channel), request.guild);
         state.hides(channel)
      });
      if hide {
         discord_write_handler::RequestVerdict::Drop
      } else {
         discord_write_handler::RequestVerdict::Keep
      }
   }

   fn send(_tag: u32, _text: String, place: Place) -> Verdict {
      STATE.with_borrow_mut(|state| {
         state.learn_channel(place.channel, place.guild);
         if let Some(channel) = place.channel {
            state.sent_at.insert(channel, now());
            if SHOWN_FOR.get() == Some(channel) {
               state.refresh();
            }
         }
      });
      Verdict::Keep
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let json = payload.json();
      STATE.with_borrow_mut(|state| {
         match payload.event().as_str() {
            "READY" => learn_ready(state, &json),
            "CHANNEL_CREATE" => {
               let channel = json.get("id").and_then(|id| id.unsigned());
               let guild = json.get("guild_id").and_then(|id| id.unsigned());
               state.learn_channel(channel, guild);
            },
            "VOICE_STATE_UPDATE" => {
               let me = current_user();
               if me.is_some() && json.get("user_id").and_then(|id| id.unsigned()) == me {
                  state.voice = json.get("channel_id").and_then(|id| id.unsigned());
                  state.refresh();
               }
            },
            _ => {},
         }
      });
   }

   fn rewrite(_tag: u32, payload: &Payload) -> rewrite_handler::Verdict {
      let json = payload.json();
      let in_server = json.get("guild_id").and_then(|id| id.unsigned()).is_some();
      let hide = STATE.with_borrow(|state| {
         let options = state.options();
         if in_server {
            options.hide_chat_bar || options.hide_members
         } else {
            options.hide_chat_bar || options.hide_dm_list
         }
      });
      if hide {
         rewrite_handler::Verdict::Drop
      } else {
         rewrite_handler::Verdict::Keep
      }
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| {
         if matches!(key, OptionsKey::Enabled) {
            state.global = None;
            storage::delete(GLOBAL_KEY);
         }
         apply(state, options);
      });
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      if tag != CONTEXT_TAG || kind != ComposerKind::ButtonContext.name() {
         return;
      }
      let Some(payload) = Value::parse(&payload) else { return };
      if payload.get("tag").and_then(|tag| tag.unsigned()) != Some(u64::from(BUTTON_TAG)) {
         return;
      }
      let channel = payload
         .get("channel")
         .and_then(|channel| channel.text())
         .and_then(|channel| channel.parse::<u64>().ok());
      let (action, guild) = STATE.with_borrow(|state| {
         let options = state.options();
         let action = match payload.get("mouse").and_then(|mouse| mouse.text()).as_deref() {
            Some("right") => Some(options.right_click),
            Some("middle") => Some(options.middle_click),
            _ => None,
         };
         (action, channel.and_then(|channel| state.guild_of.get(&channel).copied().flatten()))
      });
      if let Some(action) = action {
         act(action, &Place { channel, guild });
      }
   }

   async fn invoked(_tag: u32, invocation: Invocation, place: Place) -> Outcome {
      Outcome::Reply(run_command(&invocation, &place))
   }

   async fn ui_event(tag: u32, event: ui_handler::Event, place: Place) {
      if tag != BUTTON_TAG || !matches!(event, ui_handler::Event::Press) {
         return;
      }
      let action = STATE.with_borrow(|state| state.options().click);
      act(action, &place);
   }
}
