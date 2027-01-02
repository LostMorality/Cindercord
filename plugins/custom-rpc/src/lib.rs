//! Equicord's CustomRPC with CustomRPCShare folded in: profiles of a fully
//! custom rich presence, edited on its settings page with the original's fields
//! and checks, and shared as `RPC1.` codes or `.customrpc.json` files.
//!
//! The activity rides on the presence updates (op 3) the client sends, which
//! `gateway-send` rewrites on every build. Hosts with the `presence` surface
//! also push it at once; others show it with the next presence update the
//! client sends (a status change, a game starting or stopping).

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   gateway_send_handler::Verdict as FrameVerdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   discord::get,
   discord_write::{
      Write,
      WriteMethod,
      command,
      send,
      set_account_switch,
   },
   files::save,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   gateway_send::{
      SendHook,
      intercept,
   },
   host::{
      current_user,
      defer,
      local_offset,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   settings::{
      self,
      Field as SettingsField,
      FieldKind,
      Value as SettingValue,
      define_page,
   },
   storage,
   stores::{
      Cell as SqlCell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Align,
      BoxHover,
      BoxStyle,
      Button,
      ButtonStyle,
      Component,
      Dialog,
      DialogSize,
      Image,
      Input,
      InputStyle,
      Justify,
      Label,
      Layer,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Space,
      Stack,
      Toggle,
      UiError,
      copy,
      mount,
      open_dialog,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   AccountSwitch,
   Event as GatewayEvent,
   PluginStoreKind,
   SettingsPagesKind,
   PluginStoreOp,
   PresenceOp,
   Slot,
   Surface,
   USER_SETTINGS,
   UserSettings,
};

const PRESENCE_OP: u32 = 3;
/// The details of the status Phoenix sets for a moment to send its presence
/// again, which nobody is to see.
const REFRESH: &str = "presence-refresh";
const PROFILES_KEY: &str = "profiles";
const SELECTED_KEY: &str = "selectedProfileId";
/// The entry of the profile picker that adds one.
const ADD: &str = "add";

const TAG_PAGE: u32 = 0;
const TAG_PROFILE: u32 = 1;
const TAG_ENABLE: u32 = 2;
const TAG_DUPLICATE: u32 = 3;
const TAG_DELETE: u32 = 4;
const TAG_TYPE: u32 = 5;
const TAG_TIMESTAMP: u32 = 6;
const TAG_EXPORT: u32 = 7;
const TAG_EXPORT_ALL: u32 = 8;
const TAG_IMPORT_TEXT: u32 = 9;
const TAG_IMPORT: u32 = 10;
const TAG_REPLACE: u32 = 11;
const TAG_FRAME: u32 = 12;
const TAG_SHARING: u32 = 13;
const TAG_LABEL: u32 = 14;
const TAG_APPLY: u32 = 15;
const TAG_LOOP: u32 = 16;
const TAG_NOW: u32 = 17;
const TAG_CONFIRM: u32 = 18;
const TAG_CANCEL: u32 = 19;
const TAG_CONFIRMED: u32 = 20;
const TAG_LINK: u32 = 21;
const TAG_SECOND_LINK: u32 = 22;
const TAG_TOOLBOX: u32 = 23;
const TAG_OPENED: u32 = 24;
const TAG_CLOSED: u32 = 25;
const TAG_TICK: u32 = 26;
const TAG_FIELD: u32 = 100;

const FORMAT: &str = "cordmuffin.customRpcPresets";
const VERSION: u64 = 1;
const CODE_PREFIX: &str = "RPC1.";
const MAX_TEXT: usize = 500_000;
const MAX_PRESETS: usize = 200;
const NAME_MAX: usize = 200;
const DEFAULT_NAME: &str = "Imported preset";
const TOKEN: &str = r"(?:mfa\.[\w-]{60,})|(?:[\w-]{23,28}\.[\w-]{6,7}\.[\w-]{25,})";
const STREAM: &str = r"https?:\/\/(www\.)?(twitch\.tv|youtube\.com)\/\w+";
const DISCORD_LINK: &str = r"https?:\/\/(cdn|media)\.discordapp\.(com|net)\/";
const IMGUR_PAGE: &str = r"https?:\/\/(?!i\.)?imgur\.com\/";
const TENOR_PAGE: &str = r"https?:\/\/(?!media\.)?tenor\.com\/";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "enablePresence",
      title = "Enable Presence",
      description = "Whether to show the presence",
      default = true
   )]
   enable_presence: bool,
}

fn define_settings() {
   let place = |key: &str| {
      SettingsField {
         key:         key.to_owned(),
         title:       String::new(),
         description: None,
         kind:        FieldKind::Notice(false),
      }
   };
   let mut page = vec![place(ABOUT)];
   page.extend(Options::specs().into_iter().map(|spec| {
      SettingsField {
         key:         spec.key,
         title:       spec.title,
         description: spec.description,
         kind:        FieldKind::Basic(spec.kind),
      }
   }));
   page.push(place(PROFILES));
   define_page(&page);
}

/// One profile, saved under CustomRPC's own key names.
#[derive(Clone, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Profile {
   #[json(default)]
   id:                  String,
   #[json(default)]
   label:               String,
   #[json(default, rename = "appID")]
   app_id:              String,
   #[json(default, rename = "appName")]
   app_name:            String,
   #[json(default)]
   details:             String,
   #[json(default, rename = "detailsURL")]
   details_url:         String,
   #[json(default)]
   state:               String,
   #[json(default, rename = "stateURL")]
   state_url:           String,
   #[json(default, rename = "type")]
   kind:                u64,
   #[json(default, rename = "streamLink")]
   stream_link:         String,
   #[json(default, rename = "timestampMode")]
   timestamp_mode:      u64,
   #[json(default, rename = "startTime")]
   start_time:          u64,
   #[json(default, rename = "endTime")]
   end_time:            u64,
   #[json(default, rename = "imageBig")]
   image_big:           String,
   #[json(default, rename = "imageBigURL")]
   image_big_url:       String,
   #[json(default, rename = "imageBigTooltip")]
   image_big_tooltip:   String,
   #[json(default, rename = "imageSmall")]
   image_small:         String,
   #[json(default, rename = "imageSmallURL")]
   image_small_url:     String,
   #[json(default, rename = "imageSmallTooltip")]
   image_small_tooltip: String,
   #[json(default, rename = "buttonOneText")]
   button_one_text:     String,
   #[json(default, rename = "buttonOneURL")]
   button_one_url:      String,
   #[json(default, rename = "buttonTwoText")]
   button_two_text:     String,
   #[json(default, rename = "buttonTwoURL")]
   button_two_url:      String,
   #[json(default, rename = "partySize")]
   party_size:          u64,
   #[json(default, rename = "partyMaxSize")]
   party_max_size:      u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
   Text(usize),
   Required(usize),
   Url,
   AppId,
   Image,
   Stream,
   Int,
}

/// The fields the page edits as text. `type` and `timestampMode` are dropdowns
/// and not listed.
const FIELDS: &[(&str, &str, Rule)] = &[
   ("appName", "Application Name", Rule::Required(128)),
   ("appID", "Application ID (optional)", Rule::AppId),
   ("details", "Detail (line 1)", Rule::Text(128)),
   ("detailsURL", "Detail URL", Rule::Url),
   ("state", "State (line 2)", Rule::Text(128)),
   ("stateURL", "State URL", Rule::Url),
   (
      "streamLink",
      "Stream Link (Twitch or YouTube, only if activity type is Streaming)",
      Rule::Stream,
   ),
   ("partySize", "Party Size", Rule::Int),
   ("partyMaxSize", "Maximum Party Size", Rule::Int),
   ("startTime", "Start Timestamp (in milliseconds)", Rule::Int),
   ("endTime", "End Timestamp (in milliseconds)", Rule::Int),
   ("imageBig", "Large Image URL/Key", Rule::Image),
   ("imageBigURL", "Large Image clickable URL", Rule::Url),
   ("imageBigTooltip", "Large Image Text", Rule::Text(128)),
   ("imageSmall", "Small Image URL/Key", Rule::Image),
   ("imageSmallURL", "Small Image clickable URL", Rule::Url),
   ("imageSmallTooltip", "Small Image Text", Rule::Text(128)),
   ("buttonOneText", "Button1 Text", Rule::Text(31)),
   ("buttonOneURL", "Button1 URL", Rule::Url),
   ("buttonTwoText", "Button2 Text", Rule::Text(31)),
   ("buttonTwoURL", "Button2 URL", Rule::Url),
];

const TYPES: &[(u64, &str)] =
   &[(0, "Playing"), (1, "Streaming"), (2, "Listening"), (3, "Watching"), (5, "Competing")];
const TIMESTAMPS: &[(u64, &str)] = &[
   (0, "None"),
   (1, "Since discord open"),
   (2, "Same as your current time (not reset after 24h)"),
   (3, "Custom"),
];

impl Profile {
   fn text(&self, key: &str) -> String {
      let number = |value: u64| if value == 0 { String::new() } else { value.to_string() };
      match key {
         "appID" => self.app_id.clone(),
         "appName" => self.app_name.clone(),
         "details" => self.details.clone(),
         "detailsURL" => self.details_url.clone(),
         "state" => self.state.clone(),
         "stateURL" => self.state_url.clone(),
         "streamLink" => self.stream_link.clone(),
         "startTime" => number(self.start_time),
         "endTime" => number(self.end_time),
         "imageBig" => self.image_big.clone(),
         "imageBigURL" => self.image_big_url.clone(),
         "imageBigTooltip" => self.image_big_tooltip.clone(),
         "imageSmall" => self.image_small.clone(),
         "imageSmallURL" => self.image_small_url.clone(),
         "imageSmallTooltip" => self.image_small_tooltip.clone(),
         "buttonOneText" => self.button_one_text.clone(),
         "buttonOneURL" => self.button_one_url.clone(),
         "buttonTwoText" => self.button_two_text.clone(),
         "buttonTwoURL" => self.button_two_url.clone(),
         "partySize" => number(self.party_size),
         "partyMaxSize" => number(self.party_max_size),
         _ => String::new(),
      }
   }

   fn number_mut(&mut self, key: &str) -> Option<&mut u64> {
      Some(match key {
         "startTime" => &mut self.start_time,
         "endTime" => &mut self.end_time,
         "partySize" => &mut self.party_size,
         "partyMaxSize" => &mut self.party_max_size,
         "type" => &mut self.kind,
         "timestampMode" => &mut self.timestamp_mode,
         _ => return None,
      })
   }

   fn text_mut(&mut self, key: &str) -> Option<&mut String> {
      Some(match key {
         "appID" => &mut self.app_id,
         "appName" => &mut self.app_name,
         "details" => &mut self.details,
         "detailsURL" => &mut self.details_url,
         "state" => &mut self.state,
         "stateURL" => &mut self.state_url,
         "streamLink" => &mut self.stream_link,
         "imageBig" => &mut self.image_big,
         "imageBigURL" => &mut self.image_big_url,
         "imageBigTooltip" => &mut self.image_big_tooltip,
         "imageSmall" => &mut self.image_small,
         "imageSmallURL" => &mut self.image_small_url,
         "imageSmallTooltip" => &mut self.image_small_tooltip,
         "buttonOneText" => &mut self.button_one_text,
         "buttonOneURL" => &mut self.button_one_url,
         "buttonTwoText" => &mut self.button_two_text,
         "buttonTwoURL" => &mut self.button_two_url,
         _ => return None,
      })
   }

   /// The preset fields alone, as CustomRPCShare shares them.
   fn config_json(&self) -> String {
      let mut out = String::from("{");
      let mut first = true;
      let mut push = |key: &str, json: String| {
         if !first {
            out.push(',');
         }
         first = false;
         out.push_str(&key.to_json());
         out.push(':');
         out.push_str(&json);
      };
      for (key, _, rule) in FIELDS {
         if *rule == Rule::Int {
            let value = match *key {
               "startTime" => self.start_time,
               "endTime" => self.end_time,
               "partySize" => self.party_size,
               _ => self.party_max_size,
            };
            push(key, value.to_string());
         } else {
            push(key, self.text(key).to_json());
         }
      }
      push("type", self.kind.to_string());
      push("timestampMode", self.timestamp_mode.to_string());
      out.push('}');
      out
   }
}

fn pattern(source: &str) -> Option<Pattern> {
   Pattern::parse(source, PatternFlags::empty()).ok()
}

fn matches(source: &str, text: &str) -> bool {
   pattern(source).is_some_and(|pattern| !pattern.find(text).is_empty())
}

fn length(text: &str) -> usize {
   text.encode_utf16().count()
}

fn is_url(text: &str) -> bool {
   ["http://", "https://"]
      .iter()
      .any(|scheme| {
         text.len() > scheme.len()
            && text
               .get(..scheme.len())
               .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
      })
}

/// What is wrong with `value` for a field with `rule`, in the editor's words,
/// or None.
fn editor_problem(rule: Rule, value: &str) -> Option<String> {
   match rule {
      Rule::Required(_) if value.is_empty() => Some("This field is required.".to_owned()),
      Rule::Text(max) | Rule::Required(max) if length(value) > max => {
         Some(format!("Must be not longer than {max} characters."))
      },
      Rule::AppId
         if !value.is_empty()
            && (!(16..=21).contains(&value.len())
               || !value.bytes().all(|byte| byte.is_ascii_digit())) =>
      {
         Some("Must be a valid Discord ID.".to_owned())
      },
      Rule::Url if !value.is_empty() && !is_url(value) => Some("Must be a valid URL.".to_owned()),
      Rule::Stream if !matches(STREAM, value) => {
         Some("Streaming link must be a valid URL.".to_owned())
      },
      Rule::Stream if length(value) > 512 => {
         Some("Streaming link must be not longer than 512 characters.".to_owned())
      },
      Rule::Image if matches(DISCORD_LINK, value) => {
         Some("Don't use a Discord link. Use an Imgur image link instead.".to_owned())
      },
      Rule::Image if matches(IMGUR_PAGE, value) => Some(
         "Imgur link must be a direct link to the image (e.g. https://i.imgur.com/...). Right \
          click the image and click 'Copy image address'"
            .to_owned(),
      ),
      Rule::Image if matches(TENOR_PAGE, value) => Some(
         "Tenor link must be a direct link to the image (e.g. https://media.tenor.com/...). Right \
          click the GIF and click 'Copy image address'"
            .to_owned(),
      ),
      Rule::Int if !value.is_empty() => {
         match whole_number(value) {
            None => Some("Must be a number.".to_owned()),
            Some(number) if number < 0 => Some("Must be a positive number.".to_owned()),
            Some(_) => None,
         }
      },
      _ => None,
   }
}

/// What of `profile` Discord would refuse. Only one saved before the editor
/// held these back has any.
fn first_problem(profile: &Profile) -> Option<String> {
   FIELDS
      .iter()
      .filter(|(_, _, rule)| matches!(rule, Rule::Text(_) | Rule::Required(_) | Rule::AppId))
      .find_map(|(key, title, rule)| {
         editor_problem(*rule, &profile.text(key)).map(|problem| format!("{title}: {problem}"))
      })
}

#[derive(Default)]
struct State {
   profiles:  Vec<Profile>,
   selected:  String,
   frames:    Option<SendHook>,
   sharing:   Option<Subscription>,
   /// The presses of this plugin's rows in the toolbox.
   presses:   Option<Listener>,
   /// This plugin's own page opening and closing.
   seen:      Vec<Listener>,
   page:      Option<Page>,
   /// The activity put into presence updates, as JSON.
   activity:  Option<String>,
   /// The selected profile's, as the page previews it.
   preview:   Option<String>,
   /// Resolved image keys by `appID` and key.
   assets:    Vec<(String, String, String)>,
   /// The looping custom timestamps' start, and the times it loops over.
   loop_from: Option<(u64, u64, u64)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static REVISION: Cell<u64> = const { Cell::new(0) };
   static LOOP: Cell<u64> = const { Cell::new(0) };
   /// Counts the page's openings and closings, so only the last one's preview
   /// ticks.
   static SEEN: Cell<u64> = const { Cell::new(0) };
   static WARNED: Cell<bool> = const { Cell::new(false) };
   /// Turned off, so nothing is shown any more.
   static STOPPED: Cell<bool> = const { Cell::new(false) };
   /// Whether the account shares what it plays.
   static SHARED: Cell<bool> = const { Cell::new(true) };
}

fn new_id() -> String {
   let seed = now() ^ u64::from(REVISION.get() as u32).rotate_left(32);
   format!("{seed:x}-{:x}", STATE.with_borrow(|state| state.profiles.len()))
}

fn load() {
   let profiles = storage::get(PROFILES_KEY)
      .and_then(|text| Vec::<Profile>::parse(&text))
      .unwrap_or_default();
   let selected = storage::get(SELECTED_KEY)
      .and_then(|text| String::parse(&text))
      .unwrap_or_default();
   STATE.with_borrow_mut(|state| {
      state.profiles = profiles;
      state.selected = selected;
   });
}

fn store() {
   let (profiles, selected) =
      STATE.with_borrow(|state| (state.profiles.to_json(), state.selected.to_json()));
   if let Err(err) = storage::set(PROFILES_KEY, &profiles) {
      write(Level::Warn, &format!("saving profiles: {err:?}"));
   }
   let _ = storage::set(SELECTED_KEY, &selected);
   offer();
}

/// The toolbox's rows: the switch and, once there are profiles, which one is
/// shown.
const SHOW_ROW: &str = "show";
const PROFILE_ROW: &str = "profile-";
/// Under the host's limit on a plugin's rows and the length of one.
const MAX_ROWS: usize = 250;
const MAX_ROW: usize = 120;

fn toolbox_args(state: &State, on: bool) -> String {
   let selected = selected_index(state);
   let rows = state
      .profiles
      .iter()
      .take(MAX_ROWS)
      .enumerate()
      .map(|(at, profile)| {
         let label = shown_label(profile).chars().take(MAX_ROW).collect::<String>();
         format!(
            "{{\"id\":{},\"label\":{},\"kind\":\"radio\",\"checked\":{}}}",
            format!("{PROFILE_ROW}{}", profile.id).to_json(),
            label.to_json(),
            selected == Some(at)
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   let mut items = format!(
      "{{\"id\":\"{SHOW_ROW}\",\"label\":\"Show Custom RPC\",\"kind\":\"check\",\"checked\":{on}}}"
   );
   if !rows.is_empty() {
      items.push_str(&format!(
         ",{{\"id\":\"profiles\",\"label\":\"RPC profile\",\"children\":[{rows}]}}"
      ));
   }
   format!("{{\"items\":[{items}]}}")
}

/// Puts the rows of now into the toolbox, and shares the application ID for
/// IgnoreActivities to import. A host without either has neither.
fn offer() {
   let on = Options::load().enable_presence;
   let (rows, app) = STATE.with_borrow(|state| {
      let app = selected_index(state).map(|index| state.profiles[index].text("appID"));
      (toolbox_args(state, on), app.unwrap_or_default())
   });
   let share = format!("{{\"key\":\"appID\",\"value\":{}}}", app.to_json());
   for (op, args) in [
      (PluginStoreOp::SetToolbox, rows),
      (PluginStoreOp::Share, share),
   ] {
      let _ = call(Surface::PluginStore.name(), op.name(), &args);
   }
}

/// The selected profile's index, or the first one's, as the original picks it.
fn selected_index(state: &State) -> Option<usize> {
   state
      .profiles
      .iter()
      .position(|profile| profile.id == state.selected)
      .or(if state.profiles.is_empty() { None } else { Some(0) })
}

fn selected_profile() -> Option<Profile> {
   STATE.with_borrow(|state| selected_index(state).map(|index| state.profiles[index].clone()))
}

/// The id of image `key`, from what is known alone unless it may `ask` Discord.
async fn asset(app_id: &str, key: &str, ask: bool) -> Option<String> {
   if let Some(found) = STATE.with_borrow(|state| {
      state
         .assets
         .iter()
         .find(|(app, name, _)| app == app_id && name == key)
         .map(|(_, _, id)| id.clone())
   }) {
      return Some(found);
   }
   if !ask {
      return None;
   }
   let resolved = if is_url(key) {
      let body = format!("{{\"urls\":[{}]}}", key.to_json());
      let response = send(Write {
         method: WriteMethod::Post,
         path:   format!("/applications/{app_id}/external-assets"),
         body:   Some(body),
      })
      .await
      .ok()?;
      if response.status != 200 {
         write(Level::Warn, &format!("external asset: HTTP {}", response.status));
         return None;
      }
      let path = Value::parse(&response.body)?
         .items()
         .into_iter()
         .next()?
         .get("external_asset_path")?
         .text()?;
      format!("mp:{path}")
   } else {
      let response = get(format!("/oauth2/applications/{app_id}/assets")).await.ok()?;
      if response.status != 200 {
         return None;
      }
      Value::parse(&response.body)?
         .items()
         .into_iter()
         .find(|item| item.get("name").and_then(|name| name.text()).as_deref() == Some(key))?
         .get("id")?
         .text()?
   };
   STATE.with_borrow_mut(|state| {
      state
         .assets
         .push((app_id.to_owned(), key.to_owned(), resolved.clone()));
   });
   Some(resolved)
}

fn start_of_today(at: u64) -> u64 {
   let offset = i64::from(local_offset(at).unwrap_or(0)) * 1000;
   let local = i64::try_from(at).unwrap_or(i64::MAX).saturating_add(offset);
   at.saturating_sub(u64::try_from(local.rem_euclid(86_400_000)).unwrap_or(0))
}

/// The custom timestamps' loop start for `profile`, started now when it changed.
fn loop_anchor(profile: &Profile) -> Option<u64> {
   if profile.timestamp_mode != 3
      || profile.start_time == 0
      || profile.end_time <= profile.start_time
   {
      STATE.with_borrow_mut(|state| state.loop_from = None);
      LOOP.set(LOOP.get() + 1);
      return None;
   }
   let (anchor, fresh) = STATE.with_borrow_mut(|state| {
      match state.loop_from {
         Some((anchor, start, end)) if start == profile.start_time && end == profile.end_time => {
            (anchor, false)
         },
         _ => {
            let anchor = now();
            state.loop_from = Some((anchor, profile.start_time, profile.end_time));
            (anchor, true)
         },
      }
   });
   if fresh {
      LOOP.set(LOOP.get() + 1);
      defer(TAG_LOOP, LOOP.get());
   }
   Some(anchor)
}

async fn build(profile: &Profile, ask: bool) -> Option<String> {
   if profile.app_name.is_empty() {
      return None;
   }
   let app_id = if profile.app_id.is_empty() { "0" } else { profile.app_id.as_str() };
   let mut parts = vec![
      format!("\"application_id\":{}", app_id.to_json()),
      format!("\"name\":{}", profile.app_name.to_json()),
      format!("\"type\":{}", profile.kind),
      "\"flags\":1".to_owned(),
   ];
   let mut text = |key: &str, value: &str| {
      if !value.is_empty() {
         parts.push(format!("{}:{}", key.to_json(), value.to_json()));
      }
   };
   text("state", &profile.state);
   text("details", &profile.details);
   if profile.kind == 1 {
      text("url", &profile.stream_link);
   }
   text("details_url", &profile.details_url);
   text("state_url", &profile.state_url);
   let at = now();
   let stamps = match profile.timestamp_mode {
      1 => Some((Some(at), None)),
      2 => Some((Some(start_of_today(at)), None)),
      3 if profile.start_time != 0 || profile.end_time != 0 => {
         Some(match loop_anchor(profile) {
            Some(anchor) => (Some(anchor), Some(anchor + (profile.end_time - profile.start_time))),
            None => {
               (
                  (profile.start_time != 0).then_some(profile.start_time),
                  (profile.end_time != 0).then_some(profile.end_time),
               )
            },
         })
      },
      _ => None,
   };
   if profile.timestamp_mode != 3 {
      loop_anchor(profile);
   }
   if let Some((start, end)) = stamps {
      let mut stamp = Vec::new();
      if let Some(start) = start {
         stamp.push(format!("\"start\":{start}"));
      }
      if let Some(end) = end {
         stamp.push(format!("\"end\":{end}"));
      }
      parts.push(format!("\"timestamps\":{{{}}}", stamp.join(",")));
   }
   if !profile.button_one_text.is_empty() {
      let labels = [&profile.button_one_text, &profile.button_two_text]
         .into_iter()
         .filter(|text| !text.is_empty())
         .map(|text| text.to_json())
         .collect::<Vec<_>>();
      let urls = [&profile.button_one_url, &profile.button_two_url]
         .into_iter()
         .filter(|text| !text.is_empty())
         .map(|text| text.to_json())
         .collect::<Vec<_>>();
      parts.push(format!("\"buttons\":[{}]", labels.join(",")));
      parts.push(format!("\"metadata\":{{\"button_urls\":[{}]}}", urls.join(",")));
   }
   let mut assets = Vec::new();
   for (key, url, tip, prefix) in [
      (&profile.image_big, &profile.image_big_url, &profile.image_big_tooltip, "large"),
      (&profile.image_small, &profile.image_small_url, &profile.image_small_tooltip, "small"),
   ] {
      if key.is_empty() {
         continue;
      }
      match asset(app_id, key, ask).await {
         Some(id) => assets.push(format!("\"{prefix}_image\":{}", id.to_json())),
         None if !ask => continue,
         None => write(Level::Warn, &format!("couldn't resolve the {prefix} image")),
      }
      if !tip.is_empty() {
         assets.push(format!("\"{prefix}_text\":{}", tip.to_json()));
      }
      if !url.is_empty() {
         assets.push(format!("\"{prefix}_url\":{}", url.to_json()));
      }
   }
   if !assets.is_empty() {
      parts.push(format!("\"assets\":{{{}}}", assets.join(",")));
   }
   if profile.party_size != 0 && profile.party_max_size != 0 {
      parts.push(format!(
         "\"party\":{{\"size\":[{},{}]}}",
         profile.party_size, profile.party_max_size
      ));
   }
   Some(format!("{{{}}}", parts.join(",")))
}

/// Builds the selected profile's activity and puts it up, or takes it down.
/// `edited` as the page is open, whose preview needs its images.
async fn apply(edited: bool) {
   let revision = REVISION.get();
   let enabled = Options::load().enable_presence;
   let (built, activity) = match selected_profile() {
      Some(profile) => {
         let built = build(&profile, enabled || edited).await;
         let problem = first_problem(&profile).filter(|_| enabled && built.is_some());
         if let Some(problem) = &problem {
            write(Level::Warn, &format!("not shown: {problem}"));
         }
         let shown = enabled && problem.is_none();
         (built.clone(), built.filter(|_| shown))
      },
      None => (None, None),
   };
   if revision != REVISION.get() || STOPPED.get() {
      return;
   }
   let args = format!(
      "{{\"activity\":{}}}",
      activity.as_deref().unwrap_or("null")
   );
   let app = activity
      .as_deref()
      .and_then(Value::parse)
      .and_then(|value| value.get("application_id"))
      .and_then(|app| app.text())
      .unwrap_or_default();
   let old = STATE.with_borrow_mut(|state| {
      state.preview = built;
      std::mem::replace(&mut state.activity, activity)
   });
   redraw_preview();
   if STATE.with_borrow(|state| state.activity == old) {
      return;
   }
   match call(Surface::Presence.name(), PresenceOp::SetActivity.name(), &args) {
      Ok(_) => {},
      // Desktop has no presence surface, and it needs a grant this plugin
      // lacks. Have the client send its presence again so `gateway_send`
      // adds the activity to it now.
      Err(UiError::NotFoundInThisBuild | UiError::Refused) => republish(&app).await,
      Err(err) => write(Level::Warn, &format!("set-activity: {}", err.name())),
   }
}

async fn republish(app: &str) {
   let args = format!("{{\"application_id\":{}}}", app.to_json());
   if let Err(err) = command("publish_presence".to_owned(), args).await
      && !WARNED.replace(true)
   {
      write(Level::Warn, &format!("publish_presence: {err}"));
      toast("CustomRPC: shows with your next presence update");
   }
}

/// Applies after the typing stops for a moment, as the original debounces.
fn apply_soon() {
   REVISION.set(REVISION.get() + 1);
   defer(TAG_APPLY, REVISION.get());
}

fn with_activity(data: &str) -> Option<String> {
   let value = Value::parse(data)?;
   let mut items = value
      .get("activities")
      .map(|list| list.items())
      .unwrap_or_default();
   let all = items.len();
   items.retain(|item| {
      item.get("details").and_then(|details| details.text()).as_deref() != Some(REFRESH)
   });
   let refresh = items.len() != all;
   let put = |items: &[Value]| {
      let list = items.iter().map(Value::to_text).collect::<Vec<_>>().join(",");
      value.set("activities", &format!("[{list}]")).then(|| value.to_text())
   };
   let ours = STATE.with_borrow(|state| state.activity.as_deref().and_then(Value::parse));
   let Some(ours) = ours else {
      return refresh.then(|| put(&items)).flatten();
   };
   let name = ours.get("name").and_then(|name| name.text());
   let app = ours.get("application_id").and_then(|app| app.text());
   if items.iter().any(|item| {
      item.get("name").and_then(|name| name.text()) == name
         && item.get("application_id").and_then(|app| app.text()) == app
   }) {
      return refresh.then(|| put(&items)).flatten();
   }
   items.push(ours);
   put(&items)
}

// Page.

/// The notices of the settings page that the nodes are drawn in place of.
const ABOUT: &str = "about";
const PROFILES: &str = "config";

const PLAIN: BoxStyle = BoxStyle {
   row:          false,
   gap:          8,
   align:        Align::Stretch,
   justify:      Justify::Start,
   wrap:         false,
   fill:         true,
   width:        None,
   min_width:    None,
   max_width:    None,
   height:       None,
   padding:      (0, 0),
   margin:       (0, 0),
   background:   None,
   border:       None,
   border_width: 0,
   radius:       0,
   opacity:      1.0,
   hover:        None,
   pressable:    false,
};

const DISABLED: f32 = 0.5;

/// How the editor lays the fields out. A pair stands side by side.
enum Line {
   One(&'static str),
   Pair(&'static str, &'static str),
   Divider,
}

const LINES: &[Line] = &[
   Line::Pair("appID", "appName"),
   Line::Pair("details", "detailsURL"),
   Line::Pair("state", "stateURL"),
   Line::One("streamLink"),
   Line::Pair("partySize", "partyMaxSize"),
   Line::Divider,
   Line::Pair("imageBig", "imageBigTooltip"),
   Line::One("imageBigURL"),
   Line::Pair("imageSmall", "imageSmallTooltip"),
   Line::One("imageSmallURL"),
   Line::Divider,
   Line::Pair("buttonOneText", "buttonOneURL"),
   Line::Pair("buttonTwoText", "buttonTwoURL"),
   Line::Divider,
];
/// After the timestamp mode.
const TIMES: Line = Line::Pair("startTime", "endTime");

/// Whether the choices of `profile` leave the field `key` without a use.
fn disabled(profile: &Profile, key: &str) -> bool {
   match key {
      "streamLink" => profile.kind != 1,
      "partySize" | "partyMaxSize" => profile.kind != 0,
      "startTime" | "endTime" => profile.timestamp_mode != 3,
      _ => false,
   }
}

/// A part of the page that is drawn anew in its place.
struct Part {
   around: Node,
   held:   Option<Node>,
}

impl Part {
   fn new(style: &BoxStyle) -> Result<Self, UiError> {
      Ok(Self {
         around: boxed(style)?,
         held:   None,
      })
   }

   fn put(&mut self, new: Option<Node>) {
      if let Some(old) = self.held.take() {
         self.around.remove(&old);
      }
      if let Some(new) = &new {
         self.around.insert(new, None);
      }
      self.held = new;
   }
}

struct Field {
   index: usize,
   part:  Part,
   /// None while the field is disabled.
   input: Option<Node>,
   error: Option<Part>,
   off:   bool,
}

impl Field {
   fn new(key: &str) -> Result<Self, UiError> {
      Ok(Self {
         index: FIELDS.iter().position(|field| field.0 == key).unwrap_or(0),
         part:  Part::new(&PLAIN)?,
         input: None,
         error: None,
         off:   false,
      })
   }

   fn draw(&mut self, profile: &Profile) -> Result<(), UiError> {
      let (key, title, rule) = FIELDS[self.index];
      let value = profile.text(key);
      self.off = disabled(profile, key);
      let around = boxed(&BoxStyle {
         opacity: if self.off { DISABLED } else { 1.0 },
         ..PLAIN
      })?;
      around.insert(&heading(title)?, None);
      if self.off {
         around.insert(&still_input(&value)?, None);
         self.input = None;
         self.error = None;
      } else {
         let tag = TAG_FIELD + u32::try_from(self.index).unwrap_or(0);
         let input = input(tag, &value, "Enter a value", false)?;
         around.insert(&input, None);
         self.input = Some(input);
         let mut error = Part::new(&PLAIN)?;
         // One saved before the editor held these back.
         if !value.is_empty() {
            error.put(problem_node(editor_problem(rule, &value).as_deref())?);
         }
         around.insert(&error.around, None);
         self.error = Some(error);
      }
      self.part.put(Some(around));
      Ok(())
   }
}

/// The card of the selected profile.
struct Form {
   fields:  Vec<Field>,
   preview: Part,
   /// The line of the preview that says how long.
   time:    Option<Node>,
}

/// What this draws on the settings page.
struct Page {
   _mounted: [Mounted; 2],
   notes:    Part,
   profile:  Part,
   select:   Option<Node>,
   form:     Option<Form>,
   status:   Node,
   import:   String,
   replace:  bool,
   confirm:  Option<Confirm>,
}

struct Confirm {
   _dialog: Mounted,
   _root:   Node,
   _footer: Node,
   profile: String,
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(TAG_PAGE, style)
}

fn words(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_PAGE, &Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   })
}

fn heading(text: &str) -> Result<Node, UiError> {
   words(text, 16, 500, "text-default")
}

fn row(gap: Space) -> Result<Node, UiError> {
   Node::create(
      TAG_PAGE,
      &Component::Row(Stack {
         gap,
         align: Align::Center,
         wrap: true,
      }),
   )
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Button(Button {
         label: label.to_owned(),
         icon: None,
         style,
         active: false,
         disabled: false,
      }),
   )
}

fn input(tag: u32, initial: &str, placeholder: &str, multiline: bool) -> Result<Node, UiError> {
   Node::create(
      tag,
      &Component::Input(Input {
         initial: initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style: InputStyle::Plain,
         multiline,
      }),
   )
}

/// A box that looks like an `input` and takes no typing.
fn still_input(value: &str) -> Result<Node, UiError> {
   let around = boxed(&BoxStyle {
      padding: (12, 10),
      background: Some("input-background-default".to_owned()),
      border: Some("input-border-default".to_owned()),
      border_width: 1,
      radius: 8,
      ..PLAIN
   })?;
   let (text, color) = if value.is_empty() {
      ("Enter a value", "input-placeholder-text-default")
   } else {
      (value, "input-text-default")
   };
   let label = Node::create_label(TAG_PAGE, &Label {
      text:    text.to_owned(),
      size:    16,
      weight:  400,
      color:   Some(color.to_owned()),
      opacity: 1.0,
      clip:    true,
   })?;
   around.insert(&label, None);
   Ok(around)
}

fn problem_node(problem: Option<&str>) -> Result<Option<Node>, UiError> {
   problem
      .map(|text| words(text, 14, 400, "text-feedback-critical"))
      .transpose()
}

/// Equicord's card, in the colors of `look`: a warning's, a danger's or its
/// plain one.
fn card(look: Option<&str>) -> Result<Node, UiError> {
   boxed(&BoxStyle {
      padding: (16, 16),
      background: Some(look.map_or_else(
         || "card-background-default".to_owned(),
         |look| format!("background-feedback-mod-{look}"),
      )),
      border: Some(look.map_or_else(
         || "border-subtle".to_owned(),
         |look| format!("background-feedback-{look}"),
      )),
      border_width: 1,
      radius: 8,
      ..PLAIN
   })
}

/// Equicord's `overlayPrimary` button.
fn overlay_button(tag: u32, label: &str) -> Result<Node, UiError> {
   let line = boxed(&BoxStyle { row: true, ..PLAIN })?;
   let button = Node::create_box(tag, &BoxStyle {
      row: true,
      align: Align::Center,
      fill: false,
      padding: (16, 8),
      background: Some("control-overlay-primary-background-default".to_owned()),
      border: Some("control-overlay-primary-border-default".to_owned()),
      border_width: 1,
      radius: 8,
      hover: Some(BoxHover {
         background: Some("control-overlay-primary-background-hover".to_owned()),
         border:     None,
         opacity:    1.0,
      }),
      pressable: true,
      ..PLAIN
   })?;
   button.insert(
      &words(label, 14, 500, "control-overlay-primary-text-default")?,
      None,
   );
   line.insert(&button, None);
   Ok(line)
}

/// A warning with a button that puts it right.
fn off_card(look: &str, title: &str, text: &str, tag: u32, label: &str) -> Result<Node, UiError> {
   let card = card(Some(look))?;
   let color = format!("text-feedback-{look}");
   card.insert(&words(title, 16, 700, &color)?, None);
   card.insert(&words(text, 14, 400, &color)?, None);
   card.insert(&overlay_button(tag, label)?, None);
   Ok(card)
}

fn list(lines: &[&str]) -> Result<Node, UiError> {
   let list = boxed(&BoxStyle {
      gap: 0,
      padding: (8, 0),
      margin: (4, 4),
      ..PLAIN
   })?;
   for (number, line) in (1..).zip(lines) {
      let item = boxed(&BoxStyle {
         row: true,
         gap: 6,
         align: Align::Start,
         ..PLAIN
      })?;
      let mark = boxed(&BoxStyle {
         fill: false,
         ..PLAIN
      })?;
      mark.insert(
         &words(&format!("{number}."), 14, 400, "text-default")?,
         None,
      );
      item.insert(&mark, None);
      let text = boxed(&PLAIN)?;
      text.insert(&Node::create_markup(TAG_PAGE, line)?, None);
      item.insert(&text, None);
      list.insert(&item, None);
   }
   Ok(list)
}

/// The cards over the settings that never change.
fn about() -> Result<Node, UiError> {
   let all = boxed(&PLAIN)?;
   let images = card(None)?;
   let plain = |text: &str| words(text, 14, 400, "text-default");
   images.insert(&heading("Images")?, None);
   images.insert(
      &plain("To use an image link, you need to upload it to imgur first:")?,
      None,
   );
   images.insert(
      &list(&[
         "Go to [Imgur](https://imgur.com/upload) and upload your image.",
         "Once uploaded, right-click the image and click \"Copy image address\".",
         "Use the copied link as your image link.",
      ])?,
      None,
   );
   images.insert(&plain("To use application assets:")?, None);
   images.insert(
      &list(&[
         "Go to the [Discord Developer Portal](https://discord.com/developers/applications) to \
          create an application and get the application ID.",
         "Navigate to the \"Rich Presence\" tab and upload your images.",
      ])?,
      None,
   );
   all.insert(&images, None);
   let warning = card(Some("warning"))?;
   for (text, size, weight) in [
      ("Warning", 16, 500),
      (
         "You can't see your own buttons on your profile, but everyone else can see them fine.",
         14,
         400,
      ),
      (
         "Some weird unicode text (\"fonts\" \u{1D591}\u{1D58E}\u{1D590}\u{1D58A} \
          \u{1D599}\u{1D58D}\u{1D58E}\u{1D598}) may cause the rich presence to not show up, try \
          using normal letters instead.",
         14,
         400,
      ),
   ] {
      warning.insert(&words(text, size, weight, "text-feedback-warning")?, None);
   }
   all.insert(&warning, None);
   Ok(all)
}

/// The cards that say why no one sees the presence, none while they do.
fn notes() -> Result<Option<Node>, UiError> {
   let presence = Options::load().enable_presence;
   let shared = SHARED.get();
   if presence && shared {
      return Ok(None);
   }
   let all = boxed(&BoxStyle {
      margin: (0, 8),
      ..PLAIN
   })?;
   if !presence {
      all.insert(
         &off_card(
            "warning",
            "Custom RPC disabled",
            "The \"Enable Presence\" setting is disabled, so your presence won't show. If this \
             was unintentional, enable it below.",
            TAG_ENABLE,
            "Enable Presence",
         )?,
         None,
      );
   }
   if !shared {
      all.insert(
         &off_card(
            "critical",
            "Activity Sharing disabled",
            "Activity Sharing isn't enabled, so people won't be able to see your custom rich \
             presence!",
            TAG_SHARING,
            "Enable Activity Sharing",
         )?,
         None,
      );
   }
   Ok(Some(all))
}

/// Reads whether the account shares what it plays from Discord's cache.
async fn read_sharing() {
   let Ok(rows) = sql(USER_SETTINGS.to_owned(), Vec::new()).await else {
      return;
   };
   let Some(SqlCell::Blob(proto)) = rows.rows.first().and_then(|row| row.first()) else {
      return;
   };
   let shared = UserSettings::new(proto)
      .shows_current_game()
      .unwrap_or(true);
   if SHARED.replace(shared) != shared {
      redraw_notes();
   }
}

fn drawn<T>(result: Result<T, UiError>) -> Option<T> {
   result
      .inspect_err(|err| write(Level::Warn, &format!("settings page: {}", err.name())))
      .ok()
}

fn redraw_notes() {
   STATE.with_borrow_mut(|state| {
      if let Some(page) = &mut state.page
         && let Some(notes) = drawn(notes())
      {
         page.notes.put(notes);
      }
   });
}

fn shown_label(profile: &Profile) -> String {
   if profile.label.is_empty() {
      "Unnamed profile".to_owned()
   } else {
      profile.label.clone()
   }
}

fn profile_select(state: &State) -> Select {
   Select {
      entries:  state
         .profiles
         .iter()
         .map(|profile| {
            SelectEntry {
               value: profile.id.clone(),
               label: shown_label(profile),
            }
         })
         .chain([SelectEntry {
            value: ADD.to_owned(),
            label: "Add profile".to_owned(),
         }])
         .collect(),
      selected: selected_index(state).map(|index| state.profiles[index].id.clone()),
   }
}

fn choice_select(list: &[(u64, &str)], selected: u64) -> Select {
   Select {
      entries:  list
         .iter()
         .map(|(value, label)| {
            SelectEntry {
               value: value.to_string(),
               label: (*label).to_owned(),
            }
         })
         .collect(),
      selected: Some(selected.to_string()),
   }
}

fn choice(tag: u32, title: &str, list: &[(u64, &str)], selected: u64) -> Result<Node, UiError> {
   let around = boxed(&PLAIN)?;
   around.insert(&heading(title)?, None);
   around.insert(
      &Node::create_select(tag, &choice_select(list, selected))?,
      None,
   );
   Ok(around)
}

impl Form {
   /// The card of `profile` and what of it changes.
   fn open(profile: &Profile) -> Result<(Node, Self), UiError> {
      let card = card(None)?;
      card.insert(&heading("Profile name")?, None);
      card.insert(&input(TAG_LABEL, &profile.label, "", false)?, None);
      let preview = Part::new(&BoxStyle { gap: 0, ..PLAIN })?;
      card.insert(&preview.around, None);
      card.insert(
         &choice(TAG_TYPE, "Activity Type", TYPES, profile.kind)?,
         None,
      );
      let mut form = Self {
         fields: Vec::with_capacity(FIELDS.len()),
         preview,
         time: None,
      };
      for line in LINES {
         form.line(&card, line, profile)?;
      }
      card.insert(
         &choice(
            TAG_TIMESTAMP,
            "Timestamp Mode",
            TIMESTAMPS,
            profile.timestamp_mode,
         )?,
         None,
      );
      form.line(&card, &TIMES, profile)?;
      card.insert(
         &button(TAG_DELETE, "Delete profile", ButtonStyle::Danger)?,
         None,
      );
      Ok((card, form))
   }

   fn line(&mut self, card: &Node, line: &Line, profile: &Profile) -> Result<(), UiError> {
      let mut field = |key: &str, around: &Node| {
         let mut field = Field::new(key)?;
         field.draw(profile)?;
         around.insert(&field.part.around, None);
         self.fields.push(field);
         Ok(())
      };
      match line {
         Line::Divider => {
            card.insert(&Node::create(TAG_PAGE, &Component::Divider)?, None);
            Ok(())
         },
         Line::One(key) => field(key, card),
         Line::Pair(left, right) => {
            let pair = boxed(&BoxStyle {
               row: true,
               align: Align::Start,
               ..PLAIN
            })?;
            card.insert(&pair, None);
            field(left, &pair)?;
            field(right, &pair)
         },
      }
   }
}

/// The two trees on the settings page.
fn open() -> Result<Page, UiError> {
   let top = boxed(&BoxStyle { gap: 0, ..PLAIN })?;
   let notes = Part::new(&BoxStyle { gap: 0, ..PLAIN })?;
   top.insert(&notes.around, None);
   top.insert(&about()?, None);

   let root = boxed(&PLAIN)?;
   let profile = Part::new(&PLAIN)?;
   root.insert(&profile.around, None);
   root.insert(&Node::create(TAG_PAGE, &Component::Divider)?, None);
   root.insert(&heading("Share presets")?, None);
   let share = row(Space::Sm)?;
   for (tag, label, style) in [
      (TAG_EXPORT, "Export this preset", ButtonStyle::Primary),
      (TAG_EXPORT_ALL, "Export all", ButtonStyle::Secondary),
      (TAG_DUPLICATE, "Duplicate", ButtonStyle::Secondary),
   ] {
      share.insert(&button(tag, label, style)?, None);
   }
   root.insert(&share, None);
   let text = input(
      TAG_IMPORT_TEXT,
      "",
      "Paste a preset code (RPC1.) or file text",
      true,
   )?;
   root.insert(&text, None);
   let import = row(Space::Sm)?;
   import.insert(&button(TAG_IMPORT, "Import", ButtonStyle::Primary)?, None);
   import.insert(
      &Node::create(
         TAG_REPLACE,
         &Component::Toggle(Toggle {
            label: "Replace presets with the same name".to_owned(),
            on:    false,
         }),
      )?,
      None,
   );
   root.insert(&import, None);
   let status = words("", 14, 400, "text-muted")?;
   root.insert(&status, None);
   Ok(Page {
      _mounted: [
         mount(&format!("{}:{ABOUT}", Slot::SettingsPage.name()), &top)?,
         mount(&format!("{}:{PROFILES}", Slot::SettingsPage.name()), &root)?,
      ],
      notes,
      profile,
      select: None,
      form: None,
      status,
      import: String::new(),
      replace: false,
      confirm: None,
   })
}

/// Says how sharing went, under it.
fn set_status(text: &str) {
   STATE.with_borrow(|state| {
      if let Some(page) = &state.page {
         let _ = page.status.update_label(&Label {
            text:    text.to_owned(),
            size:    14,
            weight:  400,
            color:   Some("text-muted".to_owned()),
            opacity: 1.0,
            clip:    false,
         });
      }
   });
}

fn redraw_preview() {
   STATE.with_borrow_mut(|state| {
      let activity = state.preview.as_deref().and_then(Value::parse);
      let Some(form) = state.page.as_mut().and_then(|page| page.form.as_mut()) else {
         return;
      };
      let shown = activity
         .as_ref()
         .and_then(|activity| drawn(preview(activity)));
      let (shown, time) = shown.unzip();
      form.preview.put(shown);
      form.time = time.flatten();
   });
}

/// How long the activity has been on or still is, `None` without a time.
fn time_text(activity: &Value) -> Option<String> {
   let stamps = activity.get("timestamps")?;
   let at = i64::try_from(now()).unwrap_or(i64::MAX);
   let stamp = |key: &str| stamps.get(key).and_then(|value| value.integer());
   match (stamp("start"), stamp("end")) {
      (_, Some(end)) if end > at => Some(format!("{} left", clock(end - at))),
      (Some(start), _) => Some(format!("{} elapsed", clock(at.saturating_sub(start)))),
      _ => None,
   }
}

fn time_label(text: String) -> Label {
   Label {
      text,
      size: 12,
      weight: 400,
      color: Some("text-feedback-positive".to_owned()),
      opacity: 1.0,
      clip: true,
   }
}

/// Moves the preview's time on, and draws it anew when it no longer has one.
fn tick() {
   let kept = STATE.with_borrow(|state| {
      let form = state.page.as_ref().and_then(|page| page.form.as_ref());
      let Some(line) = form.and_then(|form| form.time.as_ref()) else {
         return true;
      };
      let activity = state.preview.as_deref().and_then(Value::parse);
      match activity.as_ref().and_then(time_text) {
         Some(text) => line.update_label(&time_label(text)).is_ok(),
         None => false,
      }
   });
   if !kept {
      redraw_preview();
   }
}

/// Where the picture an activity's `image` names is.
fn picture(app: &str, image: &str) -> String {
   match image.strip_prefix("mp:") {
      Some(path) => format!("https://media.discordapp.net/{path}"),
      None => format!("https://cdn.discordapp.com/app-assets/{app}/{image}.png"),
   }
}

/// The activity as the profile card shows it, and its line that says how long.
fn preview(activity: &Value) -> Result<(Node, Option<Node>), UiError> {
   let field = |value: &Value, key: &str| {
      value
         .get(key)
         .and_then(|value| value.text())
         .filter(|text| !text.is_empty())
   };
   let name = field(activity, "name").unwrap_or_default();
   let title = match activity.get("type").and_then(|kind| kind.integer()) {
      Some(1) => {
         format!(
            "Live on {}",
            stream_site(&field(activity, "url").unwrap_or_default())
         )
      },
      Some(2) => format!("Listening to {name}"),
      Some(3) => format!("Watching {name}"),
      Some(5) => format!("Competing in {name}"),
      _ => "Playing".to_owned(),
   };
   let around = boxed(&BoxStyle {
      gap: 8,
      fill: false,
      width: Some(284),
      padding: (12, 12),
      background: Some("background-mod-muted".to_owned()),
      radius: 8,
      ..PLAIN
   })?;
   around.insert(&words(&title, 12, 600, "text-default")?, None);
   let body = boxed(&BoxStyle {
      row: true,
      gap: 12,
      align: Align::Center,
      ..PLAIN
   })?;
   let app = field(activity, "application_id").unwrap_or_default();
   let assets = activity.get("assets");
   let image = |key: &str| Some(picture(&app, &field(assets.as_ref()?, key)?));
   let pictures = [(image("large_image"), 60), (image("small_image"), 20)];
   if pictures.iter().any(|(url, _)| url.is_some()) {
      let side = boxed(&BoxStyle {
         row: true,
         gap: 4,
         align: Align::End,
         fill: false,
         ..PLAIN
      })?;
      let [large, small] = pictures.map(|(url, size)| {
         // A host without a grant for the picture draws the rest.
         drawn(Node::create(
            TAG_PAGE,
            &Component::Image(Image {
               url: url?,
               width: size,
               height: size,
            }),
         ))
      });
      if let Some(small) = &small
         && small.set_image_radius(10).is_ok()
         && large.is_some()
      {
         // Beside the large one where it can't lie over it.
         let _ = small.set_layer(Some(Layer {
            top:    None,
            right:  Some(-4),
            bottom: Some(-4),
            left:   None,
            floats: false,
         }));
      }
      for image in [large, small].iter().flatten() {
         side.insert(image, None);
      }
      body.insert(&side, None);
   }
   let lines = boxed(&BoxStyle { gap: 2, ..PLAIN })?;
   let line = |text: &str, size: u32, weight: u32, color: &str| {
      let label = Node::create_label(TAG_PAGE, &Label {
         text: text.to_owned(),
         size,
         weight,
         color: Some(color.to_owned()),
         opacity: 1.0,
         clip: true,
      })?;
      lines.insert(&label, None);
      Ok(())
   };
   line(&name, 14, 600, "text-strong")?;
   if let Some(details) = field(activity, "details") {
      line(&details, 12, 400, "text-default")?;
   }
   let party = activity
      .get("party")
      .and_then(|party| party.get("size"))
      .map(|size| size.items())
      .and_then(|size| Some((size.first()?.integer()?, size.get(1)?.integer()?)))
      .map(|(size, max)| format!("({size} of {max})"));
   let state = [field(activity, "state"), party]
      .into_iter()
      .flatten()
      .collect::<Vec<_>>()
      .join(" ");
   if !state.is_empty() {
      line(&state, 12, 400, "text-default")?;
   }
   let time = time_text(activity)
      .map(|text| Node::create_label(TAG_PAGE, &time_label(text)))
      .transpose()?;
   if let Some(time) = &time {
      lines.insert(time, None);
   }
   body.insert(&lines, None);
   around.insert(&body, None);
   let labels = activity
      .get("buttons")
      .map(|list| list.items())
      .unwrap_or_default();
   for (tag, label) in (TAG_LINK..).zip(labels.iter().filter_map(Value::text)) {
      around.insert(&button(tag, &label, ButtonStyle::Secondary)?, None);
   }
   Ok((around, time))
}

fn stream_site(url: &str) -> &'static str {
   if url.contains("youtube.com") {
      "YouTube"
   } else {
      "Twitch"
   }
}

/// Opens what the preview's button `index` leads to.
fn follow(index: usize) {
   let url = STATE.with_borrow(|state| {
      Value::parse(state.preview.as_deref()?)?
         .get("metadata")?
         .get("button_urls")?
         .items()
         .get(index)?
         .text()
   });
   if let Some(url) = url
      && let Err(err) = open_url(&url)
   {
      write(
         Level::Warn,
         &format!("opening a button's link: {}", err.name()),
      );
   }
}

/// `millis` as `h:mm:ss`, or `m:ss` under an hour.
fn clock(millis: i64) -> String {
   let seconds = millis.max(0) / 1000;
   let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
   if hours > 0 {
      format!("{hours}:{minutes:02}:{seconds:02}")
   } else {
      format!("{minutes}:{seconds:02}")
   }
}

/// Draws the profile picker and the selected profile's card anew.
fn refill() {
   let current = selected_profile();
   STATE.with_borrow_mut(|state| {
      let choices = profile_select(state);
      let Some(page) = &mut state.page else {
         return;
      };
      let draw = || {
         let all = boxed(&PLAIN)?;
         all.insert(&heading("Profile")?, None);
         let select = Node::create_select(TAG_PROFILE, &choices)?;
         all.insert(&select, None);
         let form = match &current {
            Some(profile) => {
               let (card, form) = Form::open(profile)?;
               all.insert(&card, None);
               Some(form)
            },
            None => None,
         };
         Ok((all, select, form))
      };
      if let Some((all, select, form)) = drawn(draw()) {
         page.profile.put(Some(all));
         page.select = Some(select);
         page.form = form;
      }
   });
   redraw_preview();
}

/// Draws the fields anew that the last choice turned on or off.
fn redraw_disabled() {
   let Some(profile) = selected_profile() else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      let Some(form) = state.page.as_mut().and_then(|page| page.form.as_mut()) else {
         return;
      };
      for field in &mut form.fields {
         if disabled(&profile, FIELDS[field.index].0) != field.off {
            drawn(field.draw(&profile));
         }
      }
   });
}

fn edit(change: impl FnOnce(&mut Profile)) {
   STATE.with_borrow_mut(|state| {
      if let Some(index) = selected_index(state) {
         change(&mut state.profiles[index]);
      }
   });
   store();
   apply_soon();
}

fn add_profile(mut profile: Profile) {
   profile.id = new_id();
   STATE.with_borrow_mut(|state| {
      state.selected.clone_from(&profile.id);
      state.profiles.push(profile);
   });
   changed();
}

/// Saves and shows the profiles after one was picked, added or taken out.
fn changed() {
   store();
   refill();
   // The loop of the times starts over, as with any pick.
   STATE.with_borrow_mut(|state| state.loop_from = None);
   REVISION.set(REVISION.get() + 1);
   defer(TAG_NOW, REVISION.get());
}

fn select(id: &str) {
   if id == ADD {
      return add_profile(Profile {
         label: "New profile".to_owned(),
         ..Profile::default()
      });
   }
   STATE.with_borrow_mut(|state| id.clone_into(&mut state.selected));
   changed();
}

/// Asks before the selected profile is deleted.
fn ask_delete() -> Result<(), UiError> {
   let Some(profile) = selected_profile() else {
      return Ok(());
   };
   let root = Node::create_box(TAG_CONFIRM, &PLAIN)?;
   let footer = row(Space::Sm)?;
   footer.insert(&button(TAG_CANCEL, "Cancel", ButtonStyle::Secondary)?, None);
   let delete = Component::Button(Button {
      label:    "Delete".to_owned(),
      icon:     None,
      style:    ButtonStyle::Primary,
      active:   false,
      disabled: false,
   });
   footer.insert(&Node::create(TAG_CONFIRMED, &delete)?, None);
   let dialog = open_dialog(
      &Dialog {
         title:    "Delete profile".to_owned(),
         subtitle: Some(format!("Delete \"{}\"?", profile.label)),
         size:     DialogSize::Small,
      },
      &root,
      Some(&footer),
   )?;
   STATE.with_borrow_mut(|state| {
      if let Some(page) = &mut state.page {
         page.confirm = Some(Confirm {
            _dialog: dialog,
            _root:   root,
            _footer: footer,
            profile: profile.id,
         });
      }
   });
   Ok(())
}

fn take_confirm() -> Option<Confirm> {
   STATE.with_borrow_mut(|state| state.page.as_mut()?.confirm.take())
}

fn delete(id: &str) {
   STATE.with_borrow_mut(|state| {
      state.profiles.retain(|profile| profile.id != id);
      state.selected = selected_index(state)
         .map(|index| state.profiles[index].id.clone())
         .unwrap_or_default();
   });
   changed();
}

/// The number JavaScript's `parseInt` reads at the start of `text`.
fn whole_number(text: &str) -> Option<i64> {
   let text = text.trim_start();
   let (sign, digits) = match text.strip_prefix('-') {
      Some(rest) => (-1, rest),
      None => (1, text.strip_prefix('+').unwrap_or(text)),
   };
   let end = digits
      .find(|letter: char| !letter.is_ascii_digit())
      .unwrap_or(digits.len());
   Some(sign * digits[..end].parse::<i64>().ok()?)
}

/// Takes what was typed into field `index`. As in the original, what a rule
/// refuses stays in the box with the reason under it and is not saved.
fn field_input(index: usize, text: String) {
   let Some((key, _, rule)) = FIELDS.get(index).copied() else {
      return;
   };
   let problem = editor_problem(rule, &text);
   let number = whole_number(&text).and_then(|number| u64::try_from(number).ok());
   STATE.with_borrow_mut(|state| {
      let form = state.page.as_mut().and_then(|page| page.form.as_mut());
      let field = form.and_then(|form| form.fields.iter_mut().find(|field| field.index == index));
      let Some(field) = field else {
         return;
      };
      if let Some(error) = &mut field.error
         && let Some(node) = drawn(problem_node(problem.as_deref()))
      {
         error.put(node);
      }
      if rule == Rule::Int
         && let (Some(number), Some(input)) = (number, &field.input)
         && number.to_string() != text
      {
         input.set_input(&number.to_string());
      }
   });
   if problem.is_some() {
      return;
   }
   edit(|profile| {
      if let Some(slot) = profile.number_mut(key) {
         *slot = number.unwrap_or(0);
      } else if let Some(value) = profile.text_mut(key) {
         *value = text;
      }
   });
}

// Sharing.

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn to_base64(bytes: &[u8]) -> String {
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let n = (u32::from(chunk[0]) << 16)
         | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
         | u32::from(*chunk.get(2).unwrap_or(&0));
      for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
         if i <= chunk.len() {
            out.push(char::from(BASE64[((n >> shift) & 63) as usize]));
         }
      }
   }
   out
}

fn from_base64(text: &str) -> Option<Vec<u8>> {
   let mut bits = 0u32;
   let mut count = 0;
   let mut out = Vec::with_capacity(text.len() * 3 / 4);
   for byte in text.bytes().filter(|byte| !byte.is_ascii_whitespace()) {
      let value = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'-' | b'+' => 62,
         b'_' | b'/' => 63,
         b'=' => break,
         _ => return None,
      };
      bits = (bits << 6) | u32::from(value);
      count += 6;
      if count >= 8 {
         count -= 8;
         out.push((bits >> count) as u8);
      }
   }
   Some(out)
}

fn hidden(c: char) -> bool {
   if matches!(c, '\u{200C}' | '\u{200D}' | '\u{E0020}'..='\u{E007F}') {
      return false;
   }
   c.is_control()
      || matches!(
         c,
         '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
      )
}

fn clean_name(raw: Option<String>) -> String {
   let cleaned = raw
      .unwrap_or_default()
      .chars()
      .filter(|&c| !hidden(c))
      .collect::<String>();
   let name = cleaned.trim().chars().take(NAME_MAX).collect::<String>();
   if name.is_empty() { DEFAULT_NAME.to_owned() } else { name }
}

fn privacy_problem(value: &str) -> Option<&'static str> {
   if matches(TOKEN, value) {
      return Some("looks like a Discord login token");
   }
   current_user()
      .is_some_and(|me| value.contains(&me.to_string()))
      .then_some("contains your user ID")
}

/// The share rule's check, which differs from the editor's in wording and in
/// requiring the right JSON type.
fn share_problem(key: &str, value: &Value, kind: u64) -> Option<String> {
   match key {
      "type" => {
         return (!value.unsigned().is_some_and(|v| [0, 1, 2, 3, 5].contains(&v)))
            .then(|| "isn't one of CustomRPC's choices".to_owned());
      },
      "timestampMode" => {
         return (!value.unsigned().is_some_and(|v| v <= 3))
            .then(|| "isn't one of CustomRPC's choices".to_owned());
      },
      _ => {},
   }
   let rule = FIELDS.iter().find(|(name, _, _)| *name == key)?.2;
   if rule == Rule::Int {
      return value
         .unsigned()
         .filter(|v| *v <= 9_007_199_254_740_991)
         .is_none()
         .then(|| "must be a whole number, 0 or more".to_owned());
   }
   let Some(text) = value.text() else {
      return Some("must be text".to_owned());
   };
   if text.is_empty() {
      return None;
   }
   match rule {
      Rule::Text(max) | Rule::Required(max) => {
         (length(&text) > max).then(|| format!("longer than {max} characters"))
      },
      Rule::AppId => {
         (!(16..=21).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| "isn't a valid application ID".to_owned())
      },
      Rule::Url if length(&text) > 2048 => Some("longer than 2048 characters".to_owned()),
      Rule::Url => (!is_url(&text)).then(|| "isn't a web link (http:// or https://)".to_owned()),
      Rule::Stream if length(&text) > 512 => Some("longer than 512 characters".to_owned()),
      Rule::Stream => {
         (kind == 1 && !matches(STREAM, &text)).then(|| "isn't a Twitch or YouTube link".to_owned())
      },
      Rule::Image if length(&text) > 2048 => Some("longer than 2048 characters".to_owned()),
      Rule::Image if matches(DISCORD_LINK, &text) => {
         Some("is a Discord link, which CustomRPC doesn't allow".to_owned())
      },
      Rule::Image if matches(IMGUR_PAGE, &text) => {
         Some("is an Imgur page, not a direct image link".to_owned())
      },
      Rule::Image if matches(TENOR_PAGE, &text) => {
         Some("is a Tenor page, not a direct image link".to_owned())
      },
      _ => None,
   }
}

const SWITCHES: &[&str] = &["enabled", "enablePresence", "config"];

/// Keeps a preset's CustomRPC fields that pass the checks, as a profile, and
/// counts the ones left out. Used both ways, so an export always imports.
fn check_preset(name: Option<String>, config: &Value, dropped: &mut Vec<String>) -> Result<Profile, String> {
   let clean = clean_name(name);
   let mut left = Vec::new();
   let name = if let Some(problem) = privacy_problem(&clean) {
      left.push(format!("name: {problem}, renamed"));
      DEFAULT_NAME.to_owned()
   } else {
      clean
   };
   let entries = config.entries();
   if entries.is_empty() && config.get("appName").is_none() {
      return Err(format!("\"{name}\" has no settings in it."));
   }
   let kind = config.get("type").and_then(|v| v.unsigned()).unwrap_or(0);
   let mut profile = Profile {
      label: name.clone(),
      ..Profile::default()
   };
   let mut used = 0;
   for (key, value) in &entries {
      if SWITCHES.contains(&key.as_str()) || value.to_text() == "null" {
         continue;
      }
      let known = key == "type"
         || key == "timestampMode"
         || FIELDS.iter().any(|(name, _, _)| name == key);
      if !known {
         left.push(format!("{}: not a CustomRPC field", key.chars().take(40).collect::<String>()));
         continue;
      }
      if let Some(problem) = share_problem(key, value, kind) {
         left.push(format!("{key}: {problem}"));
         continue;
      }
      if let Some(text) = value.text() {
         if let Some(problem) = privacy_problem(&text) {
            left.push(format!("{key}: {problem}"));
            continue;
         }
         if let Some(slot) = profile.text_mut(key) {
            *slot = text;
         }
      } else if let Some(slot) = profile.number_mut(key) {
         *slot = value.unsigned().unwrap_or(0);
      }
      used += 1;
   }
   if used == 0 {
      return Err(format!("\"{name}\" has no usable CustomRPC settings."));
   }
   if profile.app_name.is_empty() {
      return Err(format!("\"{name}\" has no application name, which CustomRPC needs."));
   }
   dropped.extend(left.into_iter().map(|line| format!("{name}: {line}")));
   Ok(profile)
}

fn unique_name(name: &str, taken: &[String]) -> String {
   let taken_has = |candidate: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(candidate));
   if !taken_has(name) {
      return name.to_owned();
   }
   (2..)
      .map(|n| {
         let suffix = format!(" ({n})");
         let keep = NAME_MAX.saturating_sub(suffix.chars().count());
         format!("{}{suffix}", name.chars().take(keep).collect::<String>())
      })
      .find(|candidate| !taken_has(candidate))
      .unwrap_or_else(|| name.to_owned())
}

fn shared_file(profiles: &[Profile]) -> (String, usize, usize) {
   let mut dropped = Vec::new();
   let mut skipped = 0;
   let mut presets = Vec::new();
   for profile in profiles {
      let Some(config) = Value::parse(&profile.config_json()) else {
         skipped += 1;
         continue;
      };
      match check_preset(Some(profile.label.clone()), &config, &mut dropped) {
         Ok(clean) => {
            presets.push(format!(
               "{{\"name\":{},\"config\":{}}}",
               clean.label.to_json(),
               clean.config_json()
            ));
         },
         Err(_) => skipped += 1,
      }
   }
   (
      format!(
         "{{\"format\":{},\"version\":{VERSION},\"presets\":[{}]}}",
         FORMAT.to_json(),
         presets.join(",")
      ),
      presets.len(),
      skipped,
   )
}

fn file_name(profiles: &[Profile]) -> String {
   let base = if profiles.len() == 1 {
      let kept = profiles[0]
         .label
         .chars()
         .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
         .collect::<String>();
      kept.split_whitespace().collect::<Vec<_>>().join("-").chars().take(40).collect()
   } else {
      String::new()
   };
   format!("{}.customrpc.json", if base.is_empty() { "presets" } else { &base })
}

async fn export(all: bool) {
   let profiles = STATE.with_borrow(|state| {
      if all {
         state.profiles.clone()
      } else {
         selected_index(state).map(|i| vec![state.profiles[i].clone()]).unwrap_or_default()
      }
   });
   let (data, count, skipped) = shared_file(&profiles);
   if count == 0 {
      set_status("Nothing to export: a preset needs an application name.");
      return;
   }
   copy(&format!("{CODE_PREFIX}{}", to_base64(data.as_bytes())));
   let pretty = Value::parse(&data).map_or(data, |value| value.to_pretty_text());
   let saved = save(file_name(&profiles), pretty.into_bytes()).await;
   let mut message = format!("Copied a code for {count} preset(s)");
   match saved {
      Ok(path) => message.push_str(&format!(" and saved {path}")),
      Err(err) => message.push_str(&format!("; the file wasn't saved: {err}")),
   }
   if skipped > 0 {
      message.push_str(&format!(". {skipped} preset(s) without an application name were left out"));
   }
   set_status(&message);
   toast("CustomRPC: preset code copied");
}

type Imported = (Vec<Profile>, Vec<String>, Vec<String>);

fn parse_import(text: &str) -> Result<Imported, String> {
   let trimmed = text.trim();
   if trimmed.is_empty() {
      return Err("Paste a preset code or choose a file first.".to_owned());
   }
   if trimmed.len() > MAX_TEXT {
      return Err("That's far too big to be a CustomRPC preset.".to_owned());
   }
   let coded = trimmed.starts_with(CODE_PREFIX);
   let json = if coded {
      from_base64(&trimmed[CODE_PREFIX.len()..]).and_then(|bytes| String::from_utf8(bytes).ok())
   } else {
      Some(trimmed.to_owned())
   };
   let raw = json.as_deref().and_then(Value::parse).ok_or_else(|| {
      if coded {
         "That code is cut off or broken. Copy the whole code again.".to_owned()
      } else {
         "That isn't a CustomRPC preset code. Codes start with RPC1. and files are .json.".to_owned()
      }
   })?;
   let is_field = |key: &str| key == "type" || key == "timestampMode" || FIELDS.iter().any(|f| f.0 == key);
   let list = if let Some(format) = raw.get("format") {
      if format.text().as_deref() != Some(FORMAT) {
         return Err("That's a share code for something else, not CustomRPC presets.".to_owned());
      }
      if raw.get("version").and_then(|v| v.number()).is_none_or(|v| v > VERSION as f64) {
         return Err("This was made by a newer CustomRPCShare. Update and try again.".to_owned());
      }
      raw.get("presets")
         .filter(|presets| presets.to_text().starts_with('['))
         .ok_or("The preset list in this file is broken.")?
         .items()
   } else if raw.to_text().starts_with('[') {
      raw.items()
   } else if raw.entries().iter().any(|(key, _)| is_field(key)) {
      let name = raw.get("appName").map_or_else(|| "null".to_owned(), |n| n.to_text());
      vec![
         Value::parse(&format!("{{\"name\":{name},\"config\":{}}}", raw.to_text()))
            .ok_or("That isn't a CustomRPC preset.")?,
      ]
   } else if raw.get("config").is_some_and(|c| c.to_text().starts_with('{')) {
      vec![raw]
   } else {
      return Err("That isn't a CustomRPC preset.".to_owned());
   };
   if list.is_empty() {
      return Err("There are no presets in that.".to_owned());
   }
   if list.len() > MAX_PRESETS {
      return Err(format!(
         "That has {} presets. The most you can import at once is {MAX_PRESETS}.",
         list.len()
      ));
   }
   let mut dropped = Vec::new();
   let mut rejected = Vec::new();
   let mut presets: Vec<Profile> = Vec::new();
   for (index, entry) in list.iter().enumerate() {
      let result = match entry.get("config").filter(|c| c.to_text().starts_with('{')) {
         Some(config) if entry.to_text().starts_with('{') => {
            check_preset(entry.get("name").and_then(|n| n.text()), &config, &mut dropped)
         },
         Some(_) | None if !entry.to_text().starts_with('{') => {
            Err(format!("Preset {} is broken.", index + 1))
         },
         _ => {
            Err(format!(
               "\"{}\" has no settings in it.",
               clean_name(entry.get("name").and_then(|n| n.text()))
            ))
         },
      };
      match result {
         Ok(mut profile) => {
            let taken = presets.iter().map(|p| p.label.clone()).collect::<Vec<_>>();
            profile.label = unique_name(&profile.label, &taken);
            presets.push(profile);
         },
         Err(err) => rejected.push(err),
      }
   }
   if presets.is_empty() {
      return Err(if rejected.len() == 1 {
         rejected.remove(0)
      } else {
         format!(
            "None of the {} presets could be used. {}",
            list.len(),
            rejected.first().cloned().unwrap_or_default()
         )
      });
   }
   Ok((presets, dropped, rejected))
}

fn import() {
   let (text, replace) = STATE.with_borrow(|state| {
      state
         .page
         .as_ref()
         .map(|page| (page.import.clone(), page.replace))
         .unwrap_or_default()
   });
   let (incoming, dropped, rejected) = match parse_import(&text) {
      Ok(parsed) => parsed,
      Err(err) => {
         set_status(&err);
         return;
      },
   };
   let (mut added, mut replaced, mut renamed) = (0, 0, 0);
   STATE.with_borrow_mut(|state| {
      for mut profile in incoming {
         let existing = state
            .profiles
            .iter()
            .position(|p| p.label.eq_ignore_ascii_case(&profile.label));
         match existing {
            Some(index) if replace => {
               profile.id = state.profiles[index].id.clone();
               profile.label = state.profiles[index].label.clone();
               state.profiles[index] = profile;
               replaced += 1;
            },
            _ => {
               if existing.is_some() {
                  let taken = state.profiles.iter().map(|p| p.label.clone()).collect::<Vec<_>>();
                  profile.label = unique_name(&profile.label, &taken);
                  renamed += 1;
               }
               profile.id = format!("{:x}-{}", now(), state.profiles.len());
               state.profiles.push(profile);
               added += 1;
            },
         }
      }
   });
   store();
   refill();
   apply_soon();
   let mut message = format!("Added {added}, replaced {replaced}, renamed {renamed}.");
   if !dropped.is_empty() {
      message.push_str(&format!(" Left out: {}.", dropped.join("; ")));
   }
   if !rejected.is_empty() {
      message.push_str(&format!(" Skipped: {}", rejected.join(" ")));
   }
   set_status(&message);
}

struct CustomRpc;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_write, gateway, gateway_send, surfaces, http, files],
   description: "Add a fully customisable Rich Presence (Game status) to your Discord profile",
   version: "1.1.0",
   min_sunbird: "2027.01.02.0130",
   author: "Captain, AutumnVN, nin0dev, c0nnorgg",
)]
impl Plugin for CustomRpc {
   async fn init() -> Result<(), String> {
      define_settings();
      load();
      offer();
      let presses = listen(
         TAG_TOOLBOX,
         Surface::PluginStore.name(),
         PluginStoreKind::ToolboxPress.name(),
         "null",
      )
      .ok();
      let seen = [
         (TAG_OPENED, SettingsPagesKind::OwnOpened),
         (TAG_CLOSED, SettingsPagesKind::OwnClosed),
      ]
      .into_iter()
      .filter_map(|(tag, kind)| listen(tag, Surface::SettingsPages.name(), kind.name(), "null").ok())
      .collect();
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't add to presence updates: {err:?}"))?;
      let sharing = subscribe(
         TAG_SHARING,
         GatewayEvent::UserSettingsProtoUpdate.name(),
         Filter {
            channel: None,
            guild:   None,
            author:  None,
         },
      )
      .map_err(|err| {
         write(
            Level::Info,
            &format!("activity sharing isn't followed: {err:?}"),
         )
      })
      .ok();
      let page = drawn(open());
      STATE.with_borrow_mut(|state| {
         state.frames = Some(frames);
         state.sharing = sharing;
         state.presses = presses;
         state.seen = seen;
         state.page = page;
      });
      refill();
      redraw_notes();
      read_sharing().await;
      apply(false).await;
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw_notes();
      offer();
      REVISION.set(REVISION.get() + 1);
      apply(true).await;
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if matches!(tag, TAG_OPENED | TAG_CLOSED) {
         SEEN.set(SEEN.get() + 1);
         if tag == TAG_OPENED {
            defer(TAG_TICK, SEEN.get());
         }
         return;
      }
      let id = Value::parse(&payload)
         .filter(|_| tag == TAG_TOOLBOX)
         .and_then(|payload| payload.get("id")?.text());
      let Some(id) = id else {
         return;
      };
      if id == SHOW_ROW {
         let on = Options::load().enable_presence;
         let _ = settings::set("enablePresence", &SettingValue::Switch(!on));
      } else if let Some(id) = id.strip_prefix(PROFILE_ROW) {
         select(id);
      }
   }

   /// The original clears its activity as it stops, where the client would
   /// keep showing it until its next presence update.
   async fn stopping() {
      STOPPED.set(true);
      SEEN.set(SEEN.get() + 1);
      REVISION.set(REVISION.get() + 1);
      LOOP.set(LOOP.get() + 1);
      let shown = STATE.with_borrow_mut(|state| {
         state.loop_from = None;
         state.activity.take()
      });
      if shown.is_some() {
         let asked = command("publish_presence".to_owned(), "{}".to_owned()).await;
         if let Err(err) = asked {
            write(Level::Info, &format!("goes with the next presence update: {err}"));
         }
      }
      STATE.with_borrow_mut(|state| state.frames = None);
   }

   async fn gateway_event(_tag: u32, _payload: &Payload) {
      read_sharing().await;
   }

   fn gateway_send(tag: u32, op: u32, data: String) -> FrameVerdict {
      if tag != TAG_FRAME || op != PRESENCE_OP {
         return FrameVerdict::Keep;
      }
      with_activity(&data).map_or(FrameVerdict::Keep, FrameVerdict::Replace)
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         TAG_APPLY => {
            sleep(300).await;
            if id == REVISION.get() {
               apply(true).await;
            }
         },
         TAG_NOW => {
            if id == REVISION.get() {
               apply(true).await;
            }
         },
         TAG_TICK => {
            while id == SEEN.get() {
               tick();
               sleep(1000).await;
            }
         },
         TAG_LOOP => {
            loop {
               let Some((anchor, start, end)) = STATE.with_borrow(|state| state.loop_from) else {
                  return;
               };
               let due = anchor + (end - start);
               let at = now();
               if id != LOOP.get() {
                  return;
               }
               if at >= due {
                  STATE.with_borrow_mut(|state| state.loop_from = Some((at, start, end)));
                  REVISION.set(REVISION.get() + 1);
                  apply(false).await;
                  continue;
               }
               sleep(u32::try_from((due - at).min(3_600_000)).unwrap_or(1000).max(1000)).await;
            }
         },
         _ => {},
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_PROFILE, Event::Input(id)) => select(&id),
         (TAG_DUPLICATE, Event::Press) => {
            if let Some(profile) = selected_profile() {
               add_profile(Profile {
                  label: format!("{} (copy)", profile.label),
                  ..profile
               });
            }
         },
         (TAG_DELETE, Event::Press) => {
            drawn(ask_delete());
         },
         (TAG_CONFIRM, Event::Dismissed) | (TAG_CANCEL, Event::Press) => drop(take_confirm()),
         (TAG_CONFIRMED, Event::Press) => {
            if let Some(confirm) = take_confirm() {
               delete(&confirm.profile);
            }
         },
         (TAG_ENABLE, Event::Press) => {
            let _ = settings::set("enablePresence", &SettingValue::Switch(true));
         },
         (TAG_SHARING, Event::Press) => {
            match set_account_switch(AccountSwitch::ShowCurrentGame.name().to_owned(), true).await {
               Ok(()) => {
                  SHARED.set(true);
                  redraw_notes();
               },
               Err(err) => write(Level::Warn, &format!("sharing activity: {err}")),
            }
         },
         (TAG_LINK, Event::Press) => follow(0),
         (TAG_SECOND_LINK, Event::Press) => follow(1),
         (TAG_LABEL, Event::Input(text) | Event::Submit(text)) => {
            edit(|profile| profile.label = text);
            STATE.with_borrow(|state| {
               if let Some(node) = state.page.as_ref().and_then(|page| page.select.as_ref()) {
                  let _ = node.update_select(&profile_select(state));
               }
            });
         },
         (TAG_TYPE, Event::Input(value)) => {
            edit(|p| p.kind = value.parse().unwrap_or(0));
            redraw_disabled();
         },
         (TAG_TIMESTAMP, Event::Input(value)) => {
            edit(|p| p.timestamp_mode = value.parse().unwrap_or(0));
            redraw_disabled();
         },
         (TAG_EXPORT, Event::Press) => export(false).await,
         (TAG_EXPORT_ALL, Event::Press) => export(true).await,
         (TAG_IMPORT_TEXT, Event::Input(text)) => {
            STATE.with_borrow_mut(|state| {
               if let Some(page) = &mut state.page {
                  page.import = text;
               }
            });
         },
         (TAG_IMPORT_TEXT, Event::Submit(text)) => {
            STATE.with_borrow_mut(|state| {
               if let Some(page) = &mut state.page {
                  page.import = text;
               }
            });
            import();
         },
         (TAG_IMPORT, Event::Press) => import(),
         (TAG_REPLACE, Event::Toggled(on)) => {
            STATE.with_borrow_mut(|state| {
               if let Some(page) = &mut state.page {
                  page.replace = on;
               }
            });
         },
         (tag, Event::Input(text) | Event::Submit(text)) if tag >= TAG_FIELD => {
            field_input((tag - TAG_FIELD) as usize, text);
         },
         _ => {},
      }
   }
}
