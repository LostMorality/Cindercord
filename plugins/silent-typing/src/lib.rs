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
      defer,
      now,
      running_on,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
      is_preview,
   },
   plugins::open_settings,
   rewrite::intercept,
   settings::{
      Value as SettingValue,
      get as get_setting,
      set as set_setting,
   },
   storage,
   stores::{
      self,
      sql,
   },
   surfaces::{
      Listener,
      call,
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
      current_place,
      mount,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   Event,
   MenusKind,
   SettingsPagesOp,
   Slot,
   Surface,
};

/// Where the chat bar button kept its flips before it changed the settings
/// themselves: the global one, and the ids flipped against the location list
/// of each mode, by that list's setting.
const OLD_GLOBAL: &str = "enabled";
const OLD_FLIPPED: [(&str, &str); 2] = [
   ("flipped_hidden", DISABLED_LOCATIONS),
   ("flipped_shown", ENABLED_LOCATIONS),
];

const ENABLED: &str = "enabled";
const DISABLED_LOCATIONS: &str = "disabledLocations";
const ENABLED_LOCATIONS: &str = "enabledLocations";

const BUTTON_TAG: u32 = 0;
const TYPING_TAG: u32 = 1;
const SEND_TAG: u32 = 2;
const GATEWAY_TAG: u32 = 3;
const OTHERS_TAG: u32 = 4;
const CONTEXT_TAG: u32 = 5;
const COMMAND_TAG: u32 = 6;
const DRAFT_TAG: u32 = 7;
const MENU_TAG: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Action {
   #[choice(value = "global", label = "Toggle Typing Globally")]
   Global,
   #[choice(value = "channel", label = "Toggle Typing in Channel")]
   Channel,
   #[choice(value = "guild", label = "Toggle Typing in Guild")]
   Guild,
   #[choice(value = "settings", label = "Open Plugin Settings")]
   Settings,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "enabled",
      title = "Enabled Globally",
      description = "Toggle functionality of your own typing indicator globally.",
      default = true
   )]
   enabled:            bool,
   #[setting(
      key = "hideChatBoxTypingIndicators",
      title = "Hide Chat Box Typing Indicators",
      description = "Hide other users' typing indicators from above the chat bar.",
      default = false
   )]
   hide_chat_bar:      bool,
   #[setting(
      key = "hideMembersListTypingIndicators",
      title = "Hide Members List Typing Indicators",
      description = "Hide other users' typing indicators from the members list.",
      default = false
   )]
   hide_members:       bool,
   #[setting(
      key = "hideDmListTypingIndicators",
      title = "Hide Dm List Typing Indicators",
      description = "Hide typing indicators on conversations in the Direct Messages list.",
      default = false
   )]
   hide_dm_list:       bool,
   #[setting(
      key = "chatIcon",
      title = "Chat Icon",
      description = "Show an icon in the chat bar for modifying the plugin on the go.",
      default = true
   )]
   show_button:        bool,
   #[setting(
      key = "chatIconLeftClickAction",
      title = "Chat Icon Left Click Action",
      description = "What to do when left clicking the chat icon.",
      default = Action::Channel
   )]
   click:              Action,
   #[setting(
      key = "chatIconMiddleClickAction",
      title = "Chat Icon Middle Click Action",
      description = "What to do when middle clicking the chat icon.",
      default = Action::Settings
   )]
   middle_click:       Action,
   #[setting(
      key = "chatIconRightClickAction",
      title = "Chat Icon Right Click Action",
      description = "What to do when right clicking the chat icon.",
      default = Action::Global
   )]
   right_click:        Action,
   #[setting(
      key = "chatContextMenu",
      title = "Chat Context Menu",
      description = "Show a dropdown in the chat context menu to modify plugin settings on the go.",
      default = true
   )]
   show_menu:          bool,
   #[setting(
      key = "defaultHidden",
      title = "Default Hidden",
      description = "If enabled, the plugin will hide your typing from others in any \
                     DMs/channels/guilds not listed in \"Disabled Locations\" below. If disabled, \
                     the plugin will show your typing to others for any DMs/channels/guilds not \
                     listed in \"Enabled Locations\" below.",
      default = true
   )]
   default_hidden:     bool,
   #[setting(
      key = "alwaysEnableInActiveVoiceChat",
      title = "Always Enable In Active Voice Chat",
      description = "Always allow your typing indicator to show when typing in a voice channel \
                     you are connected to.",
      default = false
   )]
   voice_chat:         bool,
   #[setting(
      key = "temporaryEnableThresholdServers",
      title = "Temporary Enable Threshold Servers",
      description = "Temporarily allow your typing indicator to show for this many seconds after \
                     sending a message in a server channel. If the typing indicator is already \
                     visible in the channel, this setting will have no effect.",
      default = 0.0
   )]
   after_send_servers: f64,
   #[setting(
      key = "temporaryEnableThresholdDirectMessages",
      title = "Temporary Enable Threshold Direct Messages",
      description = "Temporarily allow your typing indicator to show for this many seconds after \
                     sending a message in a DM or Group DM. If the typing indicator is already \
                     visible in the channel, this setting will have no effect.",
      default = 0.0
   )]
   after_send_dms:     f64,
   #[setting(
      key = "enabledLocations",
      title = "Enabled Locations",
      description = "Enable functionality for these IDs. Accepts a comma separated list of DM \
                     IDs, channel IDs, and guild IDs. Only used if \"Default Hidden\" is disabled.",
      default = ""
   )]
   enabled_locations:  String,
   #[setting(
      key = "disabledLocations",
      title = "Disabled Locations",
      description = "Disable functionality for these IDs. Accepts a comma separated list of DM \
                     IDs, channel IDs, and guild IDs. Only used if \"Default Hidden\" is enabled.",
      default = ""
   )]
   disabled_locations: String,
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
   options:  Option<Options>,
   /// The server of each channel seen, for channels outside any server `None`.
   guild_of: BTreeMap<u64, Option<u64>>,
   /// When you last sent a message in each channel, in Unix milliseconds.
   sent_at:  BTreeMap<u64, u64>,
   /// The channels a [`Plugin::deferred`] waits on to draw the button again.
   waiting:  BTreeMap<u64, u64>,
   /// The voice channel you are connected to.
   voice:    Option<u64>,
   button:   Option<Toggle>,
   _typing:  Option<Interceptor>,
   _send:    Option<SendHook>,
   _gateway: Vec<Subscription>,
   _others:  Option<Subscription>,
   _context: Option<Listener>,
   _drafts:  Option<Listener>,
   _menu:    Vec<Listener>,
   _command: Option<Command>,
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

fn ids(list: &str) -> Vec<u64> {
   list
      .split(|c: char| c == ',' || c.is_whitespace())
      .filter_map(|id| id.trim().trim_matches('"').parse().ok())
      .collect()
}

/// `list` with `id` taken out, or added at its end.
fn toggled(mut list: Vec<u64>, id: u64) -> Vec<u64> {
   let before = list.len();
   list.retain(|listed| *listed != id);
   if list.len() == before {
      list.push(id);
   }
   list
}

fn save_list(key: &str, list: &[u64]) {
   let text = list
      .iter()
      .map(u64::to_string)
      .collect::<Vec<_>>()
      .join(", ");
   if !set_setting(key, &SettingValue::Text(text)) {
      write(Level::Warn, &format!("{key} was not saved"));
   }
}

/// Moves the flips the button kept to itself into the settings.
fn adopt_flips() {
   if let Some(on) = storage::get(OLD_GLOBAL) {
      if set_setting(ENABLED, &SettingValue::Switch(on == "true")) {
         storage::delete(OLD_GLOBAL);
      }
   }
   for (old, key) in OLD_FLIPPED {
      let Some(flips) = storage::get(old) else {
         continue;
      };
      let listed = match get_setting(key) {
         SettingValue::Text(list) => ids(&list),
         _ => Vec::new(),
      };
      save_list(key, &ids(&flips).into_iter().fold(listed, toggled));
      storage::delete(old);
   }
}

impl State {
   fn options(&self) -> &Options {
      self.options.as_ref().expect("init loads the options first")
   }

   /// The ids that go against the default.
   fn listed(&self) -> Vec<u64> {
      let options = self.options();
      ids(if options.default_hidden {
         &options.disabled_locations
      } else {
         &options.enabled_locations
      })
   }

   /// What lists `channel`, as the button's tooltip names it.
   fn location(&self, channel: Option<u64>) -> &'static str {
      let listed = self.listed();
      let guild = channel.and_then(|channel| self.guild_of.get(&channel).copied().flatten());
      if guild.is_some_and(|guild| listed.contains(&guild)) {
         "Guild"
      } else if channel.is_some_and(|channel| listed.contains(&channel)) {
         "Channel"
      } else {
         "Global"
      }
   }

   /// Whether the settings hide typing in `channel`.
   fn hidden_in(&self, channel: Option<u64>) -> bool {
      let options = self.options();
      options.enabled && options.default_hidden == (self.location(channel) == "Global")
   }

   /// Why typing shows in `channel` whatever is listed, if it does.
   fn shown_anyway(&self, channel: u64) -> Option<&'static str> {
      let options = self.options();
      if options.voice_chat && self.voice == Some(channel) {
         return Some("Typing Always Visible In The Connected Voice Channel Chat");
      }
      let sent = self.sent_at.get(&channel)?;
      (now() < sent.saturating_add(self.after_send(channel)))
         .then_some("Typing Temporarily Visible In This Channel Due To A Recent Message")
   }

   /// For how many milliseconds typing shows in `channel` after a message.
   fn after_send(&self, channel: u64) -> u64 {
      let options = self.options();
      let seconds = match self.guild_of.get(&channel) {
         Some(None) => options.after_send_dms,
         _ => options.after_send_servers,
      };
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a setting in seconds, held to a day"
      )]
      let window = (seconds.clamp(0.0, 86_400.0) * 1000.0) as u64;
      window
   }

   fn hides(&self, channel: u64) -> bool {
      self.hidden_in(Some(channel)) && self.shown_anyway(channel).is_none()
   }

   /// The button's look for `channel`, struck through while typing is hidden.
   fn look(&self, channel: Option<u64>) -> Component {
      let hidden = self.hidden_in(channel);
      let anyway = channel.and_then(|channel| self.shown_anyway(channel));
      let label = match anyway {
         _ if !self.options().enabled => "Typing Visible (Global)".to_owned(),
         Some(why) => why.to_owned(),
         None if hidden => format!("Typing Hidden ({})", self.location(channel)),
         None => format!("Typing Visible ({})", self.location(channel)),
      };
      Component::Button(Button {
         label,
         icon: Some(Icon::Svg(glyph(hidden && anyway.is_none()))),
         style: ButtonStyle::Icon,
         active: false,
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

/// Takes `id` out of the current mode's list, or adds it.
fn flip(state: &State, id: u64) {
   let key = if state.options().default_hidden {
      DISABLED_LOCATIONS
   } else {
      ENABLED_LOCATIONS
   };
   save_list(key, &toggled(state.listed(), id));
}

fn act(action: Action, place: &Place) {
   if action == Action::Settings {
      let page = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::Open.name(),
         r#"{"own":true}"#,
      );
      if page.is_err()
         && let Err(err) = open_settings()
      {
         write(Level::Warn, &format!("opening settings: {err}"));
      }
      return;
   }
   STATE.with_borrow_mut(|state| {
      state.learn_channel(place.channel, place.guild);
      match action {
         Action::Global => {
            set_setting(ENABLED, &SettingValue::Switch(!state.options().enabled));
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
      apply(state, Options::load());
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
const COMMAND_SWITCHES: [(&str, &str, &str); 6] = [
   (
      "chat-bar-indicators",
      "hideChatBoxTypingIndicators",
      "Hide other users' typing indicators from above the chat bar.",
   ),
   (
      "members-list-indicators",
      "hideMembersListTypingIndicators",
      "Hide other users' typing indicators from the members list.",
   ),
   (
      "dm-list-indicators",
      "hideDmListTypingIndicators",
      "Hide typing indicators on conversations in the Direct Messages list.",
   ),
   (
      "chat-icon",
      "chatIcon",
      "Show an icon in the chat bar for toggling the plugin on the go.",
   ),
   (
      "chat-context-menu",
      "chatContextMenu",
      "Show a dropdown in the chat context menu to toggle plugin settings on the go.",
   ),
   (
      "default-hidden",
      "defaultHidden",
      "Whether to hide typing in DMs/channels/guilds by default or not.",
   ),
];

/// The message box menu's Silent Typing row, whose switches carry their
/// setting's key.
fn menu_row(options: &Options) -> String {
   let switches = [
      ("enabled", "Enabled", options.enabled),
      ("hideChatBoxTypingIndicators", "Chat Bar Indicators", options.hide_chat_bar),
      ("hideMembersListTypingIndicators", "Members List Indicators", options.hide_members),
      ("hideDmListTypingIndicators", "DM List Indicators", options.hide_dm_list),
      ("chatIcon", "Chat Icon", options.show_button),
      ("defaultHidden", "Default Hidden", options.default_hidden),
   ]
   .map(|(id, label, checked)| format!(r#"{{"id":"{id}","label":"{label}","checked":{checked}}}"#))
   .join(",");
   format!(
      r#"[{{"id":"vc-silent-typing","label":"Silent Typing","before":"submit-button","children":[{switches}]}}]"#
   )
}

/// Turns over the switch pressed in the message box's menu.
fn press_switch(pressed: &Value) {
   let Some(key) = pressed.get("child").and_then(|child| child.text()) else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      let options = state.options();
      let on = match key.as_str() {
         "enabled" => options.enabled,
         "hideChatBoxTypingIndicators" => options.hide_chat_bar,
         "hideMembersListTypingIndicators" => options.hide_members,
         "hideDmListTypingIndicators" => options.hide_dm_list,
         "chatIcon" => options.show_button,
         "defaultHidden" => options.default_hidden,
         _ => return,
      };
      if set_setting(&key, &SettingValue::Switch(!on)) {
         apply(state, Options::load());
      }
   });
}

fn command_shape() -> CommandShape {
   let place = |name: &str, value: &str| Choice {
      name:  name.to_owned(),
      value: ChoiceValue::Text(value.to_owned()),
   };
   let mut options = vec![CommandOption {
      name: "toggle".to_owned(),
      description: "Toggle functionality globally, for the channel, or for the guild.".to_owned(),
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
   description: "Hide that you are typing",
   version: "2.1.1",
   author: "mantikafasi, TANK-49",
)]
impl Plugin for SilentTyping {
   async fn init() -> Result<(), String> {
      adopt_flips();
      let options = Options::load();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      // Turned on with a channel open, which no switch tells of.
      let place = current_place();
      SHOWN_FOR.set(place.channel);
      STATE.with_borrow_mut(|state| {
         if place.guild.is_some() {
            state.learn_channel(place.channel, place.guild);
         }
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
         match listen(DRAFT_TAG, Surface::Composer.name(), ComposerKind::DraftChanged.name(), "null") {
            Ok(listener) => state._drafts = Some(listener),
            Err(err) => write(Level::Info, &format!("no channel changes: {}", err.name())),
         }
         for kind in [MenusKind::Rows, MenusKind::Pressed] {
            match listen(MENU_TAG, Surface::Menus.name(), kind.name(), r#"{"target":"textarea"}"#) {
               Ok(listener) => state._menu.push(listener),
               Err(err) => {
                  write(Level::Info, &format!("no chat bar menu: {}", err.name()));
                  break;
               },
            }
         }
         match declare_command(
            COMMAND_TAG,
            "silent-typing",
            "Hide your typing indicator from chat.",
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
            return state.hidden_in(None);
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
      if is_preview() {
         return Verdict::Keep;
      }
      STATE.with_borrow_mut(|state| {
         state.learn_channel(place.channel, place.guild);
         if let Some(channel) = place.channel {
            state.sent_at.insert(channel, now());
            if state.after_send(channel) > 0 {
               state.refresh();
               let due = now().saturating_add(state.after_send(channel));
               // One wait a channel, unless this one ends before it does.
               if state.waiting.get(&channel).is_none_or(|old| due < *old) {
                  state.waiting.insert(channel, due);
                  defer(BUTTON_TAG, channel);
               }
            }
         }
      });
      Verdict::Keep
   }

   /// Draws the button again once typing no longer shows after the last message
   /// in `channel`.
   async fn deferred(_tag: u32, channel: u64) {
      let mut mine = STATE.with_borrow(|state| state.waiting.get(&channel).copied());
      // A wait that ends sooner replaces this one.
      while STATE.with_borrow(|state| state.waiting.get(&channel).copied()) == mine {
         let left = STATE.with_borrow_mut(|state| {
            let sent = state.sent_at.get(&channel).copied().unwrap_or(0);
            let due = sent.saturating_add(state.after_send(channel));
            let left = due.saturating_sub(now());
            if left == 0 {
               state.waiting.remove(&channel);
               state.refresh();
            } else {
               state.waiting.insert(channel, due);
               mine = Some(due);
            }
            left
         });
         if left == 0 {
            return;
         }
         // In steps, since the setting can change meanwhile.
         sleep(u32::try_from(left.min(60_000)).unwrap_or(60_000) + 25).await;
      }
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

   async fn setting_changed(_key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| apply(state, options));
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, _payload: String) -> Option<String> {
      if tag != MENU_TAG {
         return None;
      }
      STATE.with_borrow(|state| {
         let options = state.options();
         options.show_menu.then(|| menu_row(options))
      })
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      if tag == MENU_TAG {
         if let Some(pressed) = Value::parse(&payload) {
            press_switch(&pressed);
         }
         return;
      }
      if tag == DRAFT_TAG {
         let channel = Value::parse(&payload)
            .and_then(|draft| draft.get("channel")?.unsigned())
            .filter(|channel| SHOWN_FOR.get() != Some(*channel));
         if channel.is_some() {
            SHOWN_FOR.set(channel);
            let place = current_place();
            STATE.with_borrow_mut(|state| {
               if place.channel == channel {
                  state.learn_channel(channel, place.guild);
               }
               state.refresh();
            });
         }
         return;
      }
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
