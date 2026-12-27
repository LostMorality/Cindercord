//! Port of Equicord's StatusPresets by i am me.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/statusPresets

mod dialog;
mod proto;

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use proto::Custom;
use sunbird::plugin::{
   discord::{
      Response,
      get,
   },
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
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
   storage,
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
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      add_status_action,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   NoticesOp,
   Surface,
   ToastKind,
   USER_SETTINGS,
   UserSettings,
   toast_args,
};

/// Where the presets are kept.
const PRESETS: &str = "StatusPresets";
const SETTINGS_PATH: &str = "/users/@me/settings-proto/1";
/// `settings.type` of the settings that hold the custom status.
const PRELOADED: u64 = 1;
/// Discord writes a change to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;
const DAY_MS: u64 = 86_400_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Row,
   Dialog,
   Text,
   ClearAfter,
   Cancel,
   Keep,
   Save,
   /// Presses on a preset's Delete Preset carry its place past this.
   Delete,
}

#[derive(Clone, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Emoji {
   #[json(default)]
   animated: bool,
   id:       Option<String>,
   name:     String,
}

/// When a status is cleared: at the end of the day, or milliseconds after it
/// was set.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClearAfter {
   Today,
   Never,
   After(u64),
}

impl FromJson for ClearAfter {
   fn from_json(value: Value) -> Option<Self> {
      if value.text().as_deref() == Some("TODAY") {
         return Some(Self::Today);
      }
      Some(value.unsigned().map_or(Self::Never, Self::After))
   }
}

impl ToJson for ClearAfter {
   fn write_json(&self, out: &mut String) {
      match self {
         Self::Today => out.push_str("\"TODAY\""),
         Self::Never => out.push_str("null"),
         Self::After(ms) => out.push_str(&ms.to_string()),
      }
   }
}

impl ClearAfter {
   /// When a status set now is cleared, 0 for never.
   fn expires(self) -> u64 {
      let now = now();
      match self {
         Self::Never => 0,
         Self::After(ms) => now + ms,
         Self::Today => {
            let offset = |at| i64::from(local_offset(at).unwrap_or(0)) * 1000;
            let local = now.saturating_add_signed(offset(now));
            let midnight = (local / DAY_MS + 1) * DAY_MS;
            let near = midnight.saturating_add_signed(-offset(now));
            // The clocks may change during the day.
            midnight.saturating_add_signed(-offset(near))
         },
      }
   }
}

#[derive(Clone, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Preset {
   #[json(rename = "emojiInfo")]
   emoji:       Option<Emoji>,
   text:        String,
   #[json(rename = "clearAfter")]
   clear_after: ClearAfter,
}

impl Preset {
   fn custom(&self) -> Custom {
      let emoji = self.emoji.as_ref();
      Custom {
         text:       self.text.trim().to_owned(),
         emoji_id:   emoji
            .and_then(|emoji| emoji.id.as_deref()?.parse().ok())
            .unwrap_or(0),
         emoji_name: emoji.map(|emoji| emoji.name.clone()).unwrap_or_default(),
      }
   }

   /// A menu row draws only a custom emoji, as its icon, so one that is text
   /// goes before the text, and a custom one alone shows its name too.
   fn label(&self) -> String {
      match &self.emoji {
         Some(emoji) if emoji.id.is_none() => {
            format!("{} {}", emoji.name, self.text)
               .trim_end()
               .to_owned()
         },
         Some(emoji) if self.text.trim().is_empty() => format!(":{}:", emoji.name),
         _ => self.text.clone(),
      }
   }
}

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static SAVED: RefCell<Vec<Preset>> = const { RefCell::new(Vec::new()) };
   /// The custom status the account has.
   static CURRENT: RefCell<Option<Custom>> = const { RefCell::new(None) };
   /// Counts the reads of the custom status, so only the newest is taken.
   static READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn stored() -> Vec<Preset> {
   storage::get(PRESETS)
      .and_then(|json| Value::parse(&json))
      .and_then(Vec::from_json)
      .unwrap_or_default()
}

fn store() {
   let json = SAVED.with_borrow(ToJson::to_json);
   if let Err(err) = storage::set(PRESETS, &json) {
      write(Level::Error, &format!("saving the presets: {}", err.name()));
   }
   draw_row();
}

fn remember(preset: Preset) {
   SAVED.with_borrow_mut(|presets| {
      match presets.iter_mut().find(|known| known.text == preset.text) {
         Some(known) => *known = preset,
         None => presets.push(preset),
      }
   });
   store();
   let text = "Successfully Saved Status";
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, ToastKind::Success),
   )
   .is_err()
   {
      toast(text);
   }
}

fn delete(at: usize) {
   let known = SAVED.with_borrow_mut(|presets| {
      let known = at < presets.len();
      if known {
         presets.remove(at);
      }
      known
   });
   if known {
      store();
   }
}

/// The still picture of custom emoji `id`.
fn emoji_url(id: &str) -> String {
   format!("https://cdn.discordapp.com/emojis/{id}.webp?size=48")
}

fn draw_row() {
   let choice = |label: String, emoji: Option<&str>| {
      Choice {
         label,
         icon: emoji.map(|id| Icon::Url(emoji_url(id))),
         danger: false,
      }
   };
   let row = CURRENT.with_borrow(|current| {
      match current {
         Some(custom) if custom.emoji_id != 0 => {
            choice(
               "Edit Custom Status".to_owned(),
               Some(&custom.emoji_id.to_string()),
            )
         },
         Some(custom) => {
            choice(
               format!("{} Edit Custom Status", custom.emoji_name)
                  .trim_start()
                  .to_owned(),
               None,
            )
         },
         None => choice("Set Custom Status".to_owned(), None),
      }
   });
   let children = SAVED.with_borrow(|presets| {
      presets
         .iter()
         .map(|preset| {
            let emoji = preset.emoji.as_ref();
            choice(
               preset.label(),
               emoji.and_then(|emoji| emoji.id.as_deref()),
            )
         })
         .collect()
   });
   ACTION.take();
   match add_status_action(Hook::Row.into(), &MenuAction {
      row,
      priority: 0,
      conditional: false,
      children,
   }) {
      Ok(action) => ACTION.set(Some(action)),
      Err(err) => {
         write(
            Level::Warn,
            &format!("no row in the status menu: {}", err.name()),
         );
      },
   }
}

fn set_current(current: Option<Custom>) {
   READS.set(READS.get() + 1);
   let before = CURRENT.replace(current);
   let emoji = |custom: &Custom| (custom.emoji_id, custom.emoji_name.clone());
   if before.as_ref().map(emoji) != CURRENT.with_borrow(|current| current.as_ref().map(emoji)) {
      draw_row();
   }
}

async fn read_current() {
   let turn = READS.get() + 1;
   READS.set(turn);
   let found = match sql(USER_SETTINGS.to_owned(), Vec::new()).await {
      Ok(found) => found.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading the custom status: {err}"));
         return;
      },
   };
   if READS.get() == turn
      && let Some(Cell::Blob(settings)) = found.first().and_then(|row| row.first())
      && let Some(current) = proto::custom(settings)
   {
      set_current(current);
   }
}

/// Whether the account has no Nitro, `false` while that is unknown.
async fn lacks_nitro() -> bool {
   let Ok(found) = sql(
      "SELECT CAST(v AS TEXT) FROM meta WHERE k = 'me'".to_owned(),
      Vec::new(),
   )
   .await
   else {
      return false;
   };
   match found.rows.first().and_then(|row| row.first()) {
      Some(Cell::Text(me)) => {
         Value::parse(me).is_some_and(|me| {
            me.get("premium_type")
               .and_then(|kind| kind.unsigned())
               .unwrap_or(0)
               == 0
         })
      },
      _ => false,
   }
}

fn body(answer: &Response) -> Result<Vec<u8>, String> {
   if !(200..300).contains(&answer.status) {
      return Err(format!("HTTP {}", answer.status));
   }
   Value::parse(&answer.body)
      .and_then(|answer| answer.get("settings")?.text())
      .and_then(|settings| UserSettings::decode(&settings))
      .ok_or_else(|| "the settings can't be read".to_owned())
}

/// Sets the custom status. Discord replaces the whole status part of the
/// settings, so it is read right before.
async fn apply(preset: &Preset) -> Result<(), String> {
   let account = current_user();
   let settings = body(
      &get(SETTINGS_PATH.to_owned())
         .await
         .map_err(|err| err.name().to_owned())?,
   )?;
   let custom = preset.custom();
   let settings = proto::with_custom(&settings, &custom, preset.clear_after.expires(), now())
      .ok_or_else(|| "the settings can't be read".to_owned())?;
   if current_user() != account {
      return Err("another account came to the front".to_owned());
   }
   let answer = send(Write {
      method: WriteMethod::Patch,
      path:   SETTINGS_PATH.to_owned(),
      body:   Some(format!("{{\"settings\":\"{}\"}}", proto::encode(&settings))),
   })
   .await
   .map_err(|err| err.name().to_owned())?;
   if !(200..300).contains(&answer.status) {
      return Err(format!("HTTP {}", answer.status));
   }
   if current_user() == account {
      set_current((custom != Custom::default()).then_some(custom));
   }
   Ok(())
}

async fn set(preset: &Preset) {
   if let Err(err) = apply(preset).await {
      write(Level::Error, &format!("setting the custom status: {err}"));
   }
}

struct StatusPresets;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_write, surfaces],
   description: "Allows you to remember your statuses and set them later",
   version: "1.0.1",
   author: "i am me",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for StatusPresets {
   async fn init() -> Result<(), String> {
      SAVED.set(stored());
      draw_row();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      HOOKS.set(vec![
         subscribe(0, Event::Ready.name(), all)?,
         subscribe(0, Event::UserSettingsProtoUpdate.name(), all)?,
      ]);
      read_current().await;
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      sleep(CACHE_LAG_MS).await;
      read_current().await;
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let other = payload.event() == Event::UserSettingsProtoUpdate.name()
         && payload
            .json()
            .get("settings")
            .and_then(|settings| settings.get("type")?.unsigned())
            != Some(PRELOADED);
      if !other {
         defer(0, 0);
      }
   }

   async fn account_switched(_user: u64) {
      dialog::close();
      set_current(None);
      read_current().await;
   }

   async fn menu_action(_tag: u32, child: Option<u32>, _target: MenuTarget, _id: u64) {
      let Some(child) = child else {
         dialog::open(CURRENT.with_borrow(Clone::clone));
         return;
      };
      let Some(preset) = SAVED.with_borrow(|presets| presets.get(child as usize).cloned()) else {
         return;
      };
      let custom = preset
         .emoji
         .as_ref()
         .is_some_and(|emoji| emoji.id.is_some());
      if !custom || !lacks_nitro().await {
         set(&preset).await;
      }
   }

   async fn ui_event(tag: u32, event: UiEvent, _place: Place) {
      if let Some(at) = tag.checked_sub(Hook::Delete.into()) {
         if matches!(event, UiEvent::Press) {
            delete(at as usize);
            dialog::draw_presets();
         }
         return;
      }
      let Ok(tag) = Hook::try_from(tag) else {
         return;
      };
      match (tag, event) {
         (Hook::Text, UiEvent::Input(text)) => dialog::type_text(text),
         (Hook::ClearAfter, UiEvent::Input(after)) => dialog::pick_clear_after(&after),
         (Hook::Keep, UiEvent::Press) => {
            if let Some(preset) = dialog::preset() {
               remember(preset);
               dialog::draw_presets();
            }
         },
         (Hook::Save, UiEvent::Press) | (Hook::Text, UiEvent::Submit(_)) => {
            if let Some(preset) = dialog::preset() {
               dialog::close();
               set(&preset).await;
            }
         },
         (Hook::Cancel, UiEvent::Press) | (Hook::Dialog, UiEvent::Dismissed) => dialog::close(),
         _ => {},
      }
   }
}
