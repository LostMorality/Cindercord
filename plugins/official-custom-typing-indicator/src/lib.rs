//! Equicord's OfficialCustomTypingIndicator: set Discord's own Nitro typing
//! style (three emoji, an animation and a word) from desktop.
//!
//! Discord only keeps the style when the save says it comes from the phone
//! app, so the save swaps the request headers for the Android app's through
//! the `presence` surface's `set-super-properties`, and puts them back after.
//! Discord's typing bar draws other people's styles itself; with `showOthers`
//! off the plugin holds the host's `plain-typing-dots` tweak, which makes the
//! bar draw the plain dots and "is typing" for everyone.

mod editor;
mod emojis;

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Pattern,
      Request,
      Route,
      get,
      observe,
   },
   discord_write::{
      Write,
      WriteMethod,
      send,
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
   plugins::all,
   settings::{
      Field,
      FieldKind,
      Kind,
      SwitchSpec,
      define_page,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   types::Place,
   ui::{
      UiError,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   PresenceOp,
   SettingsPagesKind,
   Surface,
   Tweak,
};

const EDIT_KEY: &str = "editor";
/// Discord writes the servers it loads to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;
/// The account's settings that hold its favorite and most used emoji.
const FRECENCY_PATH: &str = "/users/@me/settings-proto/2";
const FRECENCY: u64 = 2;
/// The settings that hold its skin tone.
const PRELOADED: u64 = 1;

pub const ANIMATIONS: [&str; 4] = ["None", "Pulse", "Ring", "Wave"];
pub const WORDS: [&str; 13] = [
   "typing",
   "yapping",
   "venting",
   "oversharing",
   "barking",
   "babbling",
   "daydreaming",
   "meowing",
   "purring",
   "chirping",
   "keysmashing",
   "thinking",
   "squeaking",
];
/// The Equicord build of this plugin, which edits the same style.
const TWIN: &str = "eq-officialCustomTypingIndicator";
const MOBILE_VERSION: &str = "353.11";
const MOBILE_BUILD: u64 = 353_011;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Ready,
   User,
   Emojis,
   Frecency,
   Account,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showOthers",
      title = "Show Others",
      description = "Show other people's custom typing styles. Off shows the plain dots \
                     everywhere, also where Discord draws styles itself.",
      default = true
   )]
   show_others: bool,
}

thread_local! {
   static PLAIN: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// Holds the plain dots tweak while `show_others` is off, logging why when it
/// is missing.
fn sync_plain(show_others: bool) {
   let held = if show_others {
      None
   } else {
      take(Tweak::PlainTypingDots.name())
         .inspect_err(|err| {
            write(
               Level::Warn,
               &format!("Typing styles still show here: {}", err.name()),
            );
         })
         .ok()
   };
   // The new hold is counted before the old one is dropped, so the patch
   // stays in while `show_others` stays off.
   PLAIN.with_borrow_mut(|plain| *plain = held);
}

thread_local! {
   static PAGE: RefCell<Option<Listener>> = const { RefCell::new(None) };
   static HELD: RefCell<(Vec<Subscription>, Option<Interceptor>)> =
      const { RefCell::new((Vec::new(), None)) };
}

fn define_settings(embedded: bool) {
   define_page(&[
      Field {
         key:         EDIT_KEY.to_owned(),
         title:       "Edit your typing style".to_owned(),
         description: None,
         kind:        if embedded {
            FieldKind::Notice(false)
         } else {
            FieldKind::Basic(Kind::Button(None))
         },
      },
      Field {
         key:         "showOthers".to_owned(),
         title:       "Show Others".to_owned(),
         description: Some(
            "Show other people's custom typing styles. Off shows the plain dots everywhere, also \
             where Discord draws styles itself."
               .to_owned(),
         ),
         kind:        FieldKind::Basic(Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         })),
      },
   ]);
}

#[derive(Clone)]
pub enum Emoji {
   Custom(String, bool),
   Unicode(String),
}

impl PartialEq for Emoji {
   /// An id says it all: Discord works out by itself whether one is animated.
   fn eq(&self, other: &Self) -> bool {
      match (self, other) {
         (Self::Custom(one, _), Self::Custom(two, _)) | (Self::Unicode(one), Self::Unicode(two)) => {
            one == two
         },
         _ => false,
      }
   }
}

impl Eq for Emoji {}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Style {
   pub emojis:    Vec<Emoji>,
   pub animation: usize,
   pub word:      usize,
}

impl Style {
   /// None for the plain dots and word, which is no style at all.
   pub fn kept(&self) -> Option<Self> {
      (!self.emojis.is_empty() || self.animation != 0 || self.word != 0).then(|| self.clone())
   }

   pub fn from_server(value: Option<Value>) -> Option<Self> {
      let value = value.filter(|value| value.to_text() != "null")?;
      let emojis = value
         .get("emojis")
         .map(|list| list.items())
         .unwrap_or_default()
         .into_iter()
         .filter_map(|emoji| {
            if let Some(id) = emoji.get("custom_emoji_id").and_then(|id| id.text()) {
               let animated = emoji.get("animated").and_then(|a| a.boolean()).unwrap_or(false);
               Some(Emoji::Custom(id, animated))
            } else {
               emoji.get("unicode_emoji").and_then(|name| name.text()).map(Emoji::Unicode)
            }
         })
         .collect::<Vec<_>>();
      let index = |key: &str, len: usize| {
         value
            .get(key)
            .and_then(|v| v.unsigned())
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v < len)
            .unwrap_or(0)
      };
      let style = Self {
         emojis,
         animation: index("animation", ANIMATIONS.len()),
         word: index("typing_suggestion", WORDS.len()),
      };
      style.kept()
   }

   fn to_server(&self) -> String {
      let emojis = self
         .emojis
         .iter()
         .map(|emoji| {
            match emoji {
               Emoji::Custom(id, _) => format!("{{\"custom_emoji_id\":{}}}", id.to_json()),
               Emoji::Unicode(name) => format!("{{\"unicode_emoji\":{}}}", name.to_json()),
            }
         })
         .collect::<Vec<_>>();
      format!(
         "{{\"emojis\":[{}],\"animation\":{},\"typing_suggestion\":{}}}",
         emojis.join(","),
         self.animation,
         self.word
      )
   }
}

fn uuid(seed: u64) -> String {
   let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
   let mut next = || {
      x ^= x << 13;
      x ^= x >> 7;
      x ^= x << 17;
      x
   };
   let (a, b) = (next(), next());
   format!(
      "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
      (a >> 32) as u32,
      (a >> 16) as u16,
      a as u16 & 0x0FFF,
      ((b >> 48) as u16 & 0x3FFF) | 0x8000,
      b & 0xFFFF_FFFF_FFFF
   )
}

fn mobile_properties() -> String {
   let seed = now();
   format!(
      "{{\"os\":\"Android\",\"browser\":\"Discord Android\",\"device\":\"panther\",\
       \"system_locale\":\"en-US\",\"has_client_mods\":false,\"client_version\":\"{MOBILE_VERSION} \
       - rn\",\"release_channel\":\"googleRelease\",\"device_vendor_id\":\"{}\",\"design_id\":2,\
       \"browser_user_agent\":\"\",\"browser_version\":\"\",\"os_version\":\"34\",\
       \"os_sdk_version\":\"34\",\"client_build_number\":{MOBILE_BUILD},\
       \"client_event_source\":null,\"client_launch_id\":\"{}\",\
       \"client_heartbeat_session_id\":\"{}\"}}",
      uuid(seed),
      uuid(seed.rotate_left(17)),
      uuid(seed.rotate_left(41)),
   )
}

fn set_headers(properties: &str) -> Result<(), String> {
   match call(
      Surface::Presence.name(),
      PresenceOp::SetSuperProperties.name(),
      &format!("{{\"properties\":{properties},\"replace\":true}}"),
   ) {
      Ok(_) => Ok(()),
      Err(UiError::NotFoundInThisBuild | UiError::Refused) => {
         Err("This Cindercord build can't send the phone app's headers yet, which Discord needs \
              to save a typing style."
            .to_owned())
      },
      Err(err) => Err(format!("Couldn't switch the request headers: {}", err.name())),
   }
}

fn first_field_error(errors: &Value) -> Option<String> {
   if let Some(message) = errors
      .get("_errors")
      .and_then(|list| list.items().into_iter().next())
      .and_then(|first| first.get("message"))
      .and_then(|message| message.text())
   {
      return Some(message);
   }
   errors
      .entries()
      .into_iter()
      .filter(|(key, _)| key != "_errors")
      .find_map(|(_, value)| first_field_error(&value))
}

fn error_text(body: &str) -> String {
   let Some(value) = Value::parse(body) else {
      return "Discord refused the change.".to_owned();
   };
   if value.get("captcha_key").is_some() {
      return "Discord asked for a captcha and it wasn't finished. Try again and solve it."
         .to_owned();
   }
   value
      .get("errors")
      .and_then(|errors| first_field_error(&errors))
      .or_else(|| value.get("message").and_then(|m| m.text()))
      .unwrap_or_else(|| "Discord refused the change.".to_owned())
}

/// Saves `style` (None removes it) and says whether Discord kept it.
pub async fn save(style: Option<&Style>) -> Result<bool, String> {
   let user = current_user();
   set_headers(&mobile_properties())?;
   let body = format!(
      "{{\"typing_indicator_style\":{}}}",
      style.map_or_else(|| "null".to_owned(), Style::to_server)
   );
   let response = send(Write {
      method: WriteMethod::Patch,
      path:   "/users/@me".to_owned(),
      body:   Some(body),
   })
   .await;
   let _ = set_headers("null");
   let response = response.map_err(|err| format!("Couldn't reach Discord: {err:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(error_text(&response.body));
   }
   let replied = Value::parse(&response.body);
   if Style::from_server(replied.as_ref().and_then(|me| me.get("typing_indicator_style"))).as_ref()
      == style
   {
      return Ok(true);
   }
   let me = get("/users/@me".to_owned())
      .await
      .ok()
      .filter(|response| response.status == 200)
      .and_then(|response| Value::parse(&response.body))
      .filter(|me| {
         me.get("id")
            .and_then(|id| id.unsigned())
            .is_some_and(|id| user.is_none_or(|user| user == id))
      })
      .ok_or(
         "Couldn't check with Discord whether it worked. Reopen settings to see your current \
          style.",
      )?;
   Ok(Style::from_server(me.get("typing_indicator_style")).as_ref() == style)
}

/// The account as Discord tells of it.
fn account(user: &Value) -> Option<editor::Me> {
   Some(editor::Me {
      id:    user.get("id")?.unsigned()?,
      name:  user
         .get("global_name")
         .and_then(|name| name.text())
         .filter(|name| !name.is_empty())
         .or_else(|| user.get("username")?.text())
         .unwrap_or_else(|| "You".to_owned()),
      nitro: user.get("premium_type").and_then(|kind| kind.unsigned()) == Some(2),
      saved: Style::from_server(user.get("typing_indicator_style")),
   })
}

/// Asks for the account in front when its READY came before this plugin.
async fn ask_account() {
   if editor::knows(current_user()) {
      return;
   }
   let answer = get("/users/@me".to_owned()).await;
   if let Some(me) = answer
      .ok()
      .filter(|response| response.status == 200)
      .and_then(|response| account(&Value::parse(&response.body)?))
   {
      editor::signed_in(me);
   }
}

struct OfficialCustomTypingIndicator;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_write, gateway, surfaces, plugins],
   description: "Discord's own Nitro Custom Typing Indicator, now on desktop. Anyone on Discord's phone app sees yours, no plugin needed.",
   version: "1.2.0",
   author: "Cindercord",
   min_sunbird: "2026.12.26.0600",
)]
impl Plugin for OfficialCustomTypingIndicator {
   async fn init() -> Result<(), String> {
      define_settings(editor::embed(EDIT_KEY).is_ok());
      // The presence surface takes full access, which the `plugins` import
      // asks for.
      if all()
         .iter()
         .any(|plugin| plugin.enabled && plugin.name == TWIN)
      {
         toast("Two typing indicator plugins are on. Turn one off so they don't mix");
      }
      sync_plain(Options::load().show_others);
      let every = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      for (hook, event) in [
         (Hook::Ready, Event::Ready),
         (Hook::User, Event::UserUpdate),
         (Hook::Emojis, Event::GuildEmojisUpdate),
         (Hook::Frecency, Event::UserSettingsProtoUpdate),
      ] {
         match subscribe(hook.into(), event.name(), every) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{}: {}", event.name(), err.name())),
         }
      }
      // Discord's own requests for them, none of this plugin's.
      let settings = observe(Hook::Frecency.into(), &Route {
         method:   None,
         endpoint: Endpoint::Path(Pattern {
            prefix: FRECENCY_PATH.to_owned(),
            suffix: None,
         }),
      });
      HELD.set((hooks, Some(settings)));
      let opened = listen(
         0,
         Surface::SettingsPages.name(),
         SettingsPagesKind::OwnOpened.name(),
         "null",
      );
      PAGE.set(opened.ok());
      emojis::load().await;
      editor::draw_all();
      if current_user().is_some() {
         defer(Hook::Account.into(), 0);
      }
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      match Hook::try_from(tag) {
         Ok(Hook::Account) => ask_account().await,
         Ok(Hook::Emojis) => {
            sleep(CACHE_LAG_MS).await;
            emojis::load().await;
            editor::draw_all();
         },
         _ => {},
      }
   }

   async fn gateway_event(tag: u32, payload: &Payload) {
      let Ok(tag) = Hook::try_from(tag) else {
         return;
      };
      let json = payload.json();
      match tag {
         Hook::Ready => {
            if let Some(me) = json.get("user").and_then(|user| account(&user)) {
               editor::signed_in(me);
            }
            defer(Hook::Emojis.into(), 0);
         },
         Hook::User => {
            // Not every update says what the style is.
            if json.get("typing_indicator_style").is_some()
               && let Some(me) = account(&json)
            {
               editor::signed_in(me);
            }
         },
         Hook::Emojis => defer(Hook::Emojis.into(), 0),
         Hook::Frecency => {
            let Some(settings) = json.get("settings") else {
               return;
            };
            let Some(proto) = settings.get("proto").and_then(|proto| proto.text()) else {
               return;
            };
            match settings.get("type").and_then(|kind| kind.unsigned()) {
               Some(FRECENCY) if emojis::learn(&proto) => editor::draw_emojis(),
               Some(PRELOADED) if emojis::learn_settings(&proto) => editor::draw_all(),
               _ => {},
            }
         },
         Hook::Account => {},
      }
   }

   async fn discord_response(_tag: u32, _request: Request, status: u16, body: &Body) {
      if (200..300).contains(&status)
         && let Some(proto) = body.json().and_then(|body| body.get("settings")?.text())
         && emojis::learn(&proto)
      {
         editor::draw_emojis();
      }
   }

   async fn account_switched(_user: u64) {
      ask_account().await;
      emojis::load().await;
      editor::start_over();
      editor::draw_emojis();
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      sync_plain(options.show_others);
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, _payload: String) {
      editor::look_at_motion();
   }

   async fn setting_pressed(key: String) {
      if key == EDIT_KEY {
         editor::open();
      }
   }

   async fn ui_event(tag: u32, event: UiEvent, _place: Place) {
      editor::event(tag, event).await;
   }
}
