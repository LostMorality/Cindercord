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
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::toast,
};
use sunbird_sdk::{
   Event,
   ComposerKind,
   MenusKind,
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
   Menu,
   Dialog,
   Text,
   ClearAfter,
   Cancel,
   Keep,
   Save,
   /// Keep in Discord's own dialog.
   KeepOwn,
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

   /// Its row and the Delete Preset in that one's submenu. A menu has no row
   /// without a text, so an emoji alone shows its name too.
   fn row(&self, lacks_nitro: bool) -> Child {
      let label = match &self.emoji {
         Some(emoji) if self.text.trim().is_empty() => format!(":{}:", emoji.name),
         _ => self.text.clone(),
      };
      Child {
         id: self.id(),
         label,
         icon: self.emoji.as_ref().map(RowIcon::from),
         disabled: lacks_nitro && self.emoji.as_ref().is_some_and(|emoji| emoji.id.is_some()),
         children: vec![Leaf {
            id:    DELETE.to_owned(),
            label: "Delete Preset".to_owned(),
         }],
      }
   }

   /// The row's id: presets are told apart by their text, as they are kept.
   fn id(&self) -> String {
      format!("preset {}", self.text)
   }
}

/// The id of a preset's Delete Preset.
const DELETE: &str = "delete";

/// An icon of a menu row: a custom emoji's picture or a Unicode emoji.
enum RowIcon {
   Url(String),
   Emoji(String),
}

impl From<&Emoji> for RowIcon {
   fn from(emoji: &Emoji) -> Self {
      match &emoji.id {
         Some(id) => Self::Url(emoji_url(id)),
         None => Self::Emoji(emoji.name.clone()),
      }
   }
}

impl ToJson for RowIcon {
   fn write_json(&self, out: &mut String) {
      match self {
         Self::Url(url) => url.write_json(out),
         Self::Emoji(emoji) => {
            out.push_str("{\"emoji\":");
            emoji.write_json(out);
            out.push('}');
         },
      }
   }
}

#[derive(sunbird_sdk::ToJson)]
struct Row {
   id:       String,
   label:    String,
   icon:     Option<RowIcon>,
   children: Vec<Child>,
}

#[derive(sunbird_sdk::ToJson)]
struct Child {
   id:       String,
   label:    String,
   icon:     Option<RowIcon>,
   disabled: bool,
   children: Vec<Leaf>,
}

#[derive(sunbird_sdk::ToJson)]
struct Leaf {
   id:    String,
   label: String,
}

thread_local! {
   static MENU: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static KEEP: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// Whether the account is known to have no Nitro.
   static LACKS_NITRO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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

/// Puts Keep beside Save in Discord's own dialog, on builds that take it.
fn add_keep() {
   match listen(
      Hook::KeepOwn.into(),
      Surface::Composer.name(),
      ComposerKind::CustomStatus.name(),
      r#"{"label":"Keep","margin":20}"#,
   ) {
      Ok(keep) => KEEP.set(Some(keep)),
      Err(err) => {
         write(
            Level::Info,
            &format!("no Keep in Discord's own dialog: {}", err.name()),
         );
      },
   }
}

/// The preset Discord's own dialog holds, as its press tells.
fn held(payload: &str) -> Option<Preset> {
   let held = Value::parse(payload)?;
   let emoji = held.get("emoji").and_then(|emoji| {
      Some(Emoji {
         animated: false,
         id:       emoji.get("id").and_then(|id| id.text()),
         name:     emoji.get("name")?.text()?,
      })
   });
   Some(Preset {
      emoji,
      text: held.get("text")?.text()?,
      clear_after: ClearAfter::from_json(held.get("clearAfter")?)?,
   })
}

fn store() {
   let json = SAVED.with_borrow(ToJson::to_json);
   if let Err(err) = storage::set(PRESETS, &json) {
      write(Level::Error, &format!("saving the presets: {}", err.name()));
   }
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

fn delete(id: &str) {
   let known = SAVED.with_borrow_mut(|presets| {
      let before = presets.len();
      presets.retain(|preset| preset.id() != id);
      presets.len() < before
   });
   if known {
      store();
   }
}

/// The still picture of custom emoji `id`.
fn emoji_url(id: &str) -> String {
   format!("https://cdn.discordapp.com/emojis/{id}.webp?size=48")
}

/// The row in the status menu and the presets in its submenu.
fn rows() -> String {
   let (label, icon) = CURRENT.with_borrow(|current| {
      match current {
         Some(custom) => {
            let icon = if custom.emoji_id != 0 {
               Some(RowIcon::Url(emoji_url(&custom.emoji_id.to_string())))
            } else {
               (!custom.emoji_name.is_empty()).then(|| RowIcon::Emoji(custom.emoji_name.clone()))
            };
            ("Edit Custom Status", icon)
         },
         None => ("Set Custom Status", None),
      }
   });
   let row = Row {
      id: "custom-status".to_owned(),
      label: label.to_owned(),
      icon,
      children: SAVED.with_borrow(|presets| {
         presets
            .iter()
            .map(|preset| preset.row(LACKS_NITRO.get()))
            .collect()
      }),
   };
   vec![row].to_json()
}

fn add_row() {
   let menu = [MenusKind::Rows, MenusKind::Pressed]
      .into_iter()
      .map(|kind| {
         listen(
            Hook::Menu.into(),
            Surface::Menus.name(),
            kind.name(),
            r#"{"target":"status"}"#,
         )
      })
      .collect::<Result<Vec<_>, _>>();
   match menu {
      Ok(menu) => MENU.set(menu),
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
   CURRENT.set(current);
}

async fn read_current() {
   let turn = READS.get() + 1;
   READS.set(turn);
   LACKS_NITRO.set(lacks_nitro().await);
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

/// Sets the preset whose row has `id`.
async fn pick(id: &str) {
   let picked = |preset: &&Preset| preset.id() == id;
   let Some(preset) = SAVED.with_borrow(|presets| presets.iter().find(picked).cloned()) else {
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

struct StatusPresets;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_write, surfaces],
   description: "Allows you to remember your statuses and set them later",
   version: "1.1.0",
   author: "i am me",
   min_sunbird: "2027.01.02.0130",
)]
impl Plugin for StatusPresets {
   async fn init() -> Result<(), String> {
      SAVED.set(stored());
      add_row();
      add_keep();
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

   fn surface_filter(_tag: u32, _area: String, _kind: String, _payload: String) -> Option<String> {
      Some(rows())
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if tag == u32::from(Hook::KeepOwn) {
         if let Some(preset) = held(&payload) {
            remember(preset);
         }
         return;
      }
      let Some(press) = Value::parse(&payload) else {
         return;
      };
      let child = press.get("child").and_then(|child| child.text());
      let preset = press
         .get("path")
         .and_then(|path| path.items().first()?.text());
      match (child.as_deref(), preset) {
         (Some(DELETE), Some(preset)) => delete(&preset),
         (Some(preset), _) => pick(preset).await,
         (None, _) => dialog::open(CURRENT.with_borrow(Clone::clone)),
      }
   }

   async fn ui_event(tag: u32, event: UiEvent, _place: Place) {
      let Ok(tag) = Hook::try_from(tag) else {
         return;
      };
      match (tag, event) {
         (Hook::Text, UiEvent::Input(text)) => dialog::type_text(text),
         (Hook::ClearAfter, UiEvent::Input(after)) => dialog::pick_clear_after(&after),
         (Hook::Keep, UiEvent::Press) => {
            if let Some(preset) = dialog::preset() {
               remember(preset);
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
