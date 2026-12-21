//! Equicord's CustomRPC with CustomRPCShare folded in: profiles of a fully custom
//! rich presence, edited on a page with the original's fields and checks, and
//! shared as `RPC1.` codes or `.customrpc.json` files.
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
   },
   files::save,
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
      Kind,
      Spec,
      SwitchSpec,
      define,
   },
   storage,
   surfaces::call,
   types::Place,
   ui::{
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Input,
      InputStyle,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Space,
      Stack,
      Text,
      TextStyle,
      Toggle,
      UiError,
      add_menu_action,
      copy,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   PresenceOp,
   Surface,
};

const PRESENCE_OP: u32 = 3;
/// The details of the status Phoenix sets for a moment to send its presence
/// again, which nobody is to see.
const REFRESH: &str = "presence-refresh";
const PROFILES_KEY: &str = "profiles";
const SELECTED_KEY: &str = "selectedProfileId";
const EDIT_KEY: &str = "config";

const TAG_PAGE: u32 = 0;
const TAG_PROFILE: u32 = 1;
const TAG_NEW: u32 = 2;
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
const TAG_MENU: u32 = 13;
const TAG_LABEL: u32 = 14;
const TAG_APPLY: u32 = 15;
const TAG_LOOP: u32 = 16;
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
      title = "Enable presence",
      description = "Whether to show the presence",
      default = true
   )]
   enable_presence: bool,
}

fn define_settings() {
   define(&[
      Spec {
         key:         "enablePresence".to_owned(),
         title:       "Enable presence".to_owned(),
         description: Some("Whether to show the presence".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         EDIT_KEY.to_owned(),
         title:       "Edit profiles".to_owned(),
         description: Some("Profiles, their fields, a preview, and sharing them".to_owned()),
         kind:        Kind::Button(None),
      },
   ]);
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

/// The fields the page edits as text, in the original's order. `type` and
/// `timestampMode` are dropdowns and not listed.
const FIELDS: &[(&str, &str, Rule)] = &[
   ("appName", "Application name", Rule::Required(128)),
   ("appID", "Application ID", Rule::AppId),
   ("details", "Detail (line 1)", Rule::Text(128)),
   ("detailsURL", "Detail URL", Rule::Url),
   ("state", "State (line 2)", Rule::Text(128)),
   ("stateURL", "State URL", Rule::Url),
   ("streamLink", "Twitch.tv or Youtube.com link (Streaming only)", Rule::Stream),
   ("partySize", "Party size", Rule::Int),
   ("partyMaxSize", "Maximum party size", Rule::Int),
   ("startTime", "Start timestamp (ms, Custom only)", Rule::Int),
   ("endTime", "End timestamp (ms, Custom only)", Rule::Int),
   ("imageBig", "Large image URL/Key", Rule::Image),
   ("imageBigURL", "Large image clickable URL", Rule::Url),
   ("imageBigTooltip", "Large image text", Rule::Text(128)),
   ("imageSmall", "Small image URL/Key", Rule::Image),
   ("imageSmallURL", "Small image clickable URL", Rule::Url),
   ("imageSmallTooltip", "Small image text", Rule::Text(128)),
   ("buttonOneText", "Button 1 text", Rule::Text(31)),
   ("buttonOneURL", "Button 1 URL", Rule::Url),
   ("buttonTwoText", "Button 2 text", Rule::Text(31)),
   ("buttonTwoURL", "Button 2 URL", Rule::Url),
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
      .any(|scheme| text.len() > scheme.len() && text[..scheme.len()].eq_ignore_ascii_case(scheme))
}

/// What is wrong with `value` for a field with `rule`, in the editor's words,
/// or None.
fn editor_problem(rule: Rule, value: &str, kind: u64) -> Option<String> {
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
      Rule::Stream if kind == 1 && !matches(STREAM, value) => {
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
      Rule::Int if !value.is_empty() && value.parse::<u64>().is_err() => Some(
         if value.starts_with('-') {
            "Must be a positive number."
         } else {
            "Must be a number."
         }
         .to_owned(),
      ),
      _ => None,
   }
}

fn first_problem(profile: &Profile) -> Option<String> {
   FIELDS.iter().find_map(|(key, title, rule)| {
      editor_problem(*rule, &profile.text(key), profile.kind).map(|problem| format!("{title}: {problem}"))
   })
}

#[derive(Default)]
struct Page {
   _mounted: Option<Mounted>,
   profile:  Option<Node>,
   label:    Option<Node>,
   kind:     Option<Node>,
   stamp:    Option<Node>,
   fields:   Vec<Node>,
   status:   Option<Node>,
   preview:  Option<Node>,
   import:   String,
   replace:  bool,
}

#[derive(Default)]
struct State {
   profiles:  Vec<Profile>,
   selected:  String,
   frames:    Option<SendHook>,
   menu:      Option<sunbird::plugin::ui::Action>,
   page:      Option<Page>,
   /// The activity put into presence updates, as JSON.
   activity:  Option<String>,
   /// Resolved image keys by `appID` and key.
   assets:    Vec<(String, String, String)>,
   /// The looping custom timestamps' start, and the times it loops over.
   loop_from: Option<(u64, u64, u64)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static REVISION: Cell<u64> = const { Cell::new(0) };
   static LOOP: Cell<u64> = const { Cell::new(0) };
   static WARNED: Cell<bool> = const { Cell::new(false) };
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

async fn asset(app_id: &str, key: &str) -> Option<String> {
   if let Some(found) = STATE.with_borrow(|state| {
      state
         .assets
         .iter()
         .find(|(app, name, _)| app == app_id && name == key)
         .map(|(_, _, id)| id.clone())
   }) {
      return Some(found);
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

async fn build(profile: &Profile) -> Option<String> {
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
      match asset(app_id, key).await {
         Some(id) => assets.push(format!("\"{prefix}_image\":{}", id.to_json())),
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
async fn apply() {
   let revision = REVISION.get();
   let activity = match selected_profile() {
      Some(profile) if Options::load().enable_presence => {
         if let Some(problem) = first_problem(&profile) {
            set_status(&problem);
            None
         } else {
            build(&profile).await
         }
      },
      _ => None,
   };
   if revision != REVISION.get() {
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
   let old = STATE.with_borrow_mut(|state| std::mem::replace(&mut state.activity, activity));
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
   if let Err(err) = command("publish_presence".to_owned(), args).await {
      if !WARNED.replace(true) {
         write(Level::Warn, &format!("publish_presence: {err}"));
         toast("CustomRPC: shows with your next presence update");
      }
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

fn stack(gap: Space) -> Stack {
   Stack {
      gap,
      align: Align::Stretch,
      wrap: false,
   }
}

fn text_node(value: &str, style: TextStyle) -> Result<Node, UiError> {
   Node::create(TAG_PAGE, &Component::Text(Text {
      value: value.to_owned(),
      style,
      color: None,
   }))
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, UiError> {
   Node::create(tag, &Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled: false,
   }))
}

fn input(tag: u32, initial: &str, placeholder: &str, multiline: bool) -> Result<Node, UiError> {
   Node::create(tag, &Component::Input(Input {
      initial: initial.to_owned(),
      placeholder: placeholder.to_owned(),
      style: InputStyle::Plain,
      multiline,
   }))
}

fn profile_select(state: &State) -> Select {
   Select {
      entries:  state
         .profiles
         .iter()
         .map(|profile| {
            SelectEntry {
               value: profile.id.clone(),
               label: if profile.label.is_empty() {
                  "Unnamed profile".to_owned()
               } else {
                  profile.label.clone()
               },
            }
         })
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

fn open() -> Result<(), UiError> {
   if STATE.with_borrow(|state| state.profiles.is_empty()) {
      add_profile(None);
   }
   let root = Node::create(TAG_PAGE, &Component::Column(stack(Space::Md)))?;
   let top = Node::create(TAG_PAGE, &Component::Row(Stack {
      gap:   Space::Sm,
      align: Align::Center,
      wrap:  true,
   }))?;
   let profile = Node::create_select(TAG_PROFILE, &STATE.with_borrow(profile_select))?;
   top.insert(&profile, None);
   top.insert(&button(TAG_NEW, "New", ButtonStyle::Secondary)?, None);
   top.insert(&button(TAG_DUPLICATE, "Duplicate", ButtonStyle::Secondary)?, None);
   top.insert(&button(TAG_DELETE, "Delete", ButtonStyle::Danger)?, None);
   root.insert(&top, None);
   let current = selected_profile().unwrap_or_default();
   root.insert(&text_node("Profile name", TextStyle::Label)?, None);
   let label = input(TAG_LABEL, &current.label, "Profile name", false)?;
   root.insert(&label, None);
   root.insert(&text_node("Activity type", TextStyle::Label)?, None);
   let kind = Node::create_select(TAG_TYPE, &choice_select(TYPES, current.kind))?;
   root.insert(&kind, None);
   let mut fields = Vec::with_capacity(FIELDS.len());
   for (index, (key, title, _)) in FIELDS.iter().enumerate() {
      root.insert(&text_node(title, TextStyle::Label)?, None);
      let tag = TAG_FIELD + u32::try_from(index).unwrap_or(0);
      let node = input(tag, &current.text(key), "", false)?;
      root.insert(&node, None);
      fields.push(node);
   }
   root.insert(&text_node("Timestamp", TextStyle::Label)?, None);
   let stamp = Node::create_select(TAG_TIMESTAMP, &choice_select(TIMESTAMPS, current.timestamp_mode))?;
   root.insert(&stamp, None);
   let status = text_node("", TextStyle::Muted)?;
   root.insert(&status, None);
   root.insert(&text_node("Preview", TextStyle::Heading)?, None);
   let preview = text_node("", TextStyle::Code)?;
   root.insert(&preview, None);
   root.insert(&Node::create(TAG_PAGE, &Component::Divider)?, None);
   root.insert(&text_node("Share presets", TextStyle::Heading)?, None);
   let share = Node::create(TAG_PAGE, &Component::Row(Stack {
      gap:   Space::Sm,
      align: Align::Center,
      wrap:  true,
   }))?;
   share.insert(&button(TAG_EXPORT, "Export this preset", ButtonStyle::Primary)?, None);
   share.insert(&button(TAG_EXPORT_ALL, "Export all", ButtonStyle::Secondary)?, None);
   root.insert(&share, None);
   root.insert(&input(TAG_IMPORT_TEXT, "", "Paste a preset code (RPC1.) or file text", true)?, None);
   let import = Node::create(TAG_PAGE, &Component::Row(Stack {
      gap:   Space::Sm,
      align: Align::Center,
      wrap:  true,
   }))?;
   import.insert(&button(TAG_IMPORT, "Import", ButtonStyle::Primary)?, None);
   import.insert(
      &Node::create(TAG_REPLACE, &Component::Toggle(Toggle {
         label: "Replace presets with the same name".to_owned(),
         on:    false,
      }))?,
      None,
   );
   root.insert(&import, None);
   let mounted = open_page("Custom RPC", &root)?;
   STATE.with_borrow_mut(|state| {
      state.page = Some(Page {
         _mounted: Some(mounted),
         profile: Some(profile),
         label: Some(label),
         kind: Some(kind),
         stamp: Some(stamp),
         fields,
         status: Some(status),
         preview: Some(preview),
         import: String::new(),
         replace: false,
      });
   });
   redraw_preview();
   Ok(())
}

fn set_status(text: &str) {
   STATE.with_borrow(|state| {
      if let Some(status) = state.page.as_ref().and_then(|page| page.status.as_ref()) {
         let _ = status.update(&Component::Text(Text {
            value: text.to_owned(),
            style: TextStyle::Muted,
            color: None,
         }));
      }
   });
}

fn redraw_preview() {
   STATE.with_borrow(|state| {
      let Some(preview) = state.page.as_ref().and_then(|page| page.preview.as_ref()) else {
         return;
      };
      let (value, style) = match &state.activity {
         Some(activity) => {
            (
               Value::parse(activity).map_or_else(|| activity.clone(), |value| card_text(&value)),
               TextStyle::Body,
            )
         },
         None if !Options::load().enable_presence => {
            ("Presence is turned off.".to_owned(), TextStyle::Muted)
         },
         None => {
            (
               "Nothing to show: the profile needs an application name.".to_owned(),
               TextStyle::Muted,
            )
         },
      };
      let _ = preview.update(&Component::Text(Text {
         value,
         style,
         color: None,
      }));
   });
}

/// The activity as the profile card shows it, one line per part.
fn card_text(activity: &Value) -> String {
   let field = |value: &Value, key: &str| {
      value
         .get(key)
         .and_then(|value| value.text())
         .filter(|text| !text.is_empty())
   };
   let verb = match activity.get("type").and_then(|kind| kind.integer()) {
      Some(1) => "Streaming",
      Some(2) => "Listening to",
      Some(3) => "Watching",
      Some(5) => "Competing in",
      _ => "Playing",
   };
   let mut lines = vec![format!("{verb} {}", field(activity, "name").unwrap_or_default())];
   lines.extend(field(activity, "details"));
   let party = activity
      .get("party")
      .and_then(|party| party.get("size"))
      .map(|size| size.items())
      .and_then(|size| Some((size.first()?.integer()?, size.get(1)?.integer()?)));
   match (field(activity, "state"), party) {
      (Some(state), Some((size, max))) => lines.push(format!("{state} ({size} of {max})")),
      (Some(state), None) => lines.push(state),
      (None, Some((size, max))) => lines.push(format!("{size} of {max}")),
      (None, None) => {},
   }
   if let Some(assets) = activity.get("assets") {
      lines.extend(field(&assets, "large_text"));
   }
   if let Some(stamps) = activity.get("timestamps") {
      let at = i64::try_from(now()).unwrap_or(i64::MAX);
      let stamp = |key: &str| stamps.get(key).and_then(|value| value.integer());
      match (stamp("start"), stamp("end")) {
         (_, Some(end)) if end > at => lines.push(format!("{} left", clock(end - at))),
         (Some(start), _) => lines.push(format!("{} elapsed", clock(at.saturating_sub(start)))),
         _ => {},
      }
   }
   let buttons = activity
      .get("buttons")
      .map(|list| list.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|label| label.text())
      .map(|label| format!("[{label}]"))
      .collect::<Vec<_>>();
   if !buttons.is_empty() {
      lines.push(buttons.join("  "));
   }
   lines.join("\n")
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

/// Puts the selected profile's values back into every box on the page.
fn refill() {
   let current = selected_profile().unwrap_or_default();
   STATE.with_borrow(|state| {
      let Some(page) = &state.page else {
         return;
      };
      if let Some(node) = &page.profile {
         let _ = node.update_select(&profile_select(state));
      }
      if let Some(node) = &page.label {
         node.set_input(&current.label);
      }
      if let Some(node) = &page.kind {
         let _ = node.update_select(&choice_select(TYPES, current.kind));
      }
      if let Some(node) = &page.stamp {
         let _ = node.update_select(&choice_select(TIMESTAMPS, current.timestamp_mode));
      }
      for (node, (key, _, _)) in page.fields.iter().zip(FIELDS) {
         node.set_input(&current.text(key));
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

fn add_profile(from: Option<Profile>) {
   let id = new_id();
   STATE.with_borrow_mut(|state| {
      let mut profile = from.unwrap_or_default();
      profile.label = if profile.label.is_empty() {
         format!("Profile {}", state.profiles.len() + 1)
      } else {
         format!("{} (copy)", profile.label)
      };
      profile.id = id.clone();
      state.profiles.push(profile);
      state.selected = id;
   });
   store();
}

fn select(id: &str) {
   STATE.with_borrow_mut(|state| state.selected = id.to_owned());
   store();
   refill();
   apply_soon();
}

async fn field_input(index: usize, text: String) {
   let Some((key, title, rule)) = FIELDS.get(index).copied() else {
      return;
   };
   let kind = selected_profile().map_or(0, |profile| profile.kind);
   if let Some(problem) = editor_problem(rule, &text, kind) {
      set_status(&format!("{title}: {problem}"));
      if rule == Rule::Int {
         return;
      }
   } else {
      set_status("");
   }
   edit(|profile| {
      if let Some(number) = profile.number_mut(key) {
         *number = text.parse().unwrap_or(0);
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

fn parse_import(text: &str) -> Result<(Vec<Profile>, Vec<String>, Vec<String>), String> {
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

fn menu_rows() -> Vec<Choice> {
   let mut rows = vec![Choice {
      label:  "Edit profiles".to_owned(),
      icon:   None,
      danger: false,
   }];
   STATE.with_borrow(|state| {
      let selected = selected_index(state);
      rows.extend(state.profiles.iter().enumerate().map(|(index, profile)| {
         let name = if profile.label.is_empty() { "Unnamed profile" } else { &profile.label };
         Choice {
            label:  if Some(index) == selected { format!("● {name}") } else { format!("○ {name}") },
            icon:   None,
            danger: false,
         }
      }));
   });
   rows
}

struct CustomRpc;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_write, gateway_send, surfaces, http, files],
   description: "Add a fully customisable Rich Presence (Game status) to your Discord profile",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for CustomRpc {
   async fn init() -> Result<(), String> {
      define_settings();
      load();
      let frames = intercept(TAG_FRAME, PRESENCE_OP)
         .map_err(|err| format!("can't add to presence updates: {err:?}"))?;
      let menu = add_menu_action(TAG_MENU, MenuTarget::User, &MenuAction {
         row:         Choice {
            label:  "Custom RPC".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    menu_rows(),
      })
      .map_err(|err| write(Level::Info, &format!("no user menu row: {}", err.name())))
      .ok();
      STATE.with_borrow_mut(|state| {
         state.frames = Some(frames);
         state.menu = menu;
      });
      apply().await;
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      REVISION.set(REVISION.get() + 1);
      apply().await;
   }

   async fn setting_pressed(key: String) {
      if key == EDIT_KEY
         && let Err(err) = open()
      {
         toast(&format!("CustomRPC: {}", err.name()));
      }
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
            sleep(800).await;
            if id == REVISION.get() {
               apply().await;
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
                  apply().await;
                  continue;
               }
               sleep(u32::try_from((due - at).min(3_600_000)).unwrap_or(1000).max(1000)).await;
            }
         },
         _ => {},
      }
   }

   fn menu_action_visible(_tag: u32, target: MenuTarget, id: u64) -> bool {
      target == MenuTarget::User && current_user() == Some(id)
   }

   fn menu_children(_tag: u32, target: MenuTarget, _id: u64) -> Vec<Choice> {
      if target == MenuTarget::User { menu_rows() } else { Vec::new() }
   }

   async fn menu_action(_tag: u32, child: Option<u32>, target: MenuTarget, id: u64) {
      if target != MenuTarget::User || current_user() != Some(id) {
         return;
      }
      match child {
         None | Some(0) => {
            if let Err(err) = open() {
               toast(&format!("CustomRPC: {}", err.name()));
            }
         },
         Some(index) => {
            let id = STATE.with_borrow(|state| {
               state
                  .profiles
                  .get(index as usize - 1)
                  .map(|profile| profile.id.clone())
            });
            if let Some(id) = id {
               select(&id);
            }
         },
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_PAGE, Event::Dismissed) => STATE.with_borrow_mut(|state| state.page = None),
         (TAG_PROFILE, Event::Input(id)) => select(&id),
         (TAG_NEW, Event::Press) => {
            add_profile(None);
            refill();
            apply_soon();
         },
         (TAG_DUPLICATE, Event::Press) => {
            add_profile(selected_profile());
            refill();
            apply_soon();
         },
         (TAG_DELETE, Event::Press) => {
            STATE.with_borrow_mut(|state| {
               if let Some(index) = selected_index(state) {
                  state.profiles.remove(index);
               }
               state.selected = state.profiles.first().map(|p| p.id.clone()).unwrap_or_default();
            });
            store();
            refill();
            apply_soon();
         },
         (TAG_LABEL, Event::Input(text) | Event::Submit(text)) => {
            edit(|profile| profile.label = text);
            STATE.with_borrow(|state| {
               if let Some(node) = state.page.as_ref().and_then(|page| page.profile.as_ref()) {
                  let _ = node.update_select(&profile_select(state));
               }
            });
         },
         (TAG_TYPE, Event::Input(value)) => edit(|p| p.kind = value.parse().unwrap_or(0)),
         (TAG_TIMESTAMP, Event::Input(value)) => {
            edit(|p| p.timestamp_mode = value.parse().unwrap_or(0));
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
            field_input((tag - TAG_FIELD) as usize, text).await;
         },
         _ => {},
      }
   }
}
