//! Port of Equicord's Timezones by Syncxv and creations.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/timezones

mod clock;
mod database;
mod dialog;
mod seen;
mod zones;

use std::{
   cell::{
      Cell as Flag,
      RefCell,
   },
   collections::HashMap,
};

use dialog::Picked;
use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use seen::{
   Drawn,
   sent_at,
};
use sunbird::plugin::{
   entities::Message,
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
   settings::{
      Field,
      FieldKind,
      Kind,
      define_page as show_page,
   },
   storage,
   stores::{
      Cell,
      drawn_message,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Choice,
      ClickSpot,
      Decorator,
      MenuAction,
      MenuTarget,
      Mounted,
      Piece,
      Rendered,
      add_menu_action,
      add_message_click,
      clicked_on,
      decorate,
      toast,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   NoticesKind,
   NoticesOp,
   PieceDetail,
   ProfileKind,
   ProfileOp,
   Surface,
   ToastKind,
   json_text,
   toast_args,
};

/// Where the time zones the user set are kept, by person.
const LOCAL: &str = "vencord-timezones";
const SET_DATABASE: &str = "setDatabaseTimezone";
const RESET_DATABASE: &str = "resetDatabaseTimezone";
/// The settings button that stands in for the toolbox's row.
const REFRESH_DATABASE: &str = "refreshDatabaseTimezones";
/// Kept once the user was asked to set their own time zone.
const ASKED: &str = "askedTimezone";
const ASK_TITLE: &str = "Timezones";
const ASK_BODY: &str = "Want to save your timezone to the database? Click here to set it.";
const DM: u64 = 1;
/// The kinds of messages with a header: a message, a reply and the ones of
/// commands.
const WITH_HEADER: [u64; 4] = [0, 19, 20, 23];
const REPLY: u64 = 19;
const MINUTE_MS: u64 = 60_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Message,
   Click,
   Menu,
   Profile,
   Channels,
   Deleted,
   Database,
   Tick,
   Notice,
   Dialog,
   Zone,
   Delete,
   Save,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showOwnTimezone",
      title = "Show Own Timezone",
      description = "Show your own timezone in profiles and message headers",
      default = true
   )]
   show_own_timezone:         bool,
   #[setting(
      key = "twentyFourHourFormat",
      title = "24h Time",
      description = "Show time in 24h format",
      default = false
   )]
   twenty_four_hour_format:   bool,
   #[setting(
      key = "showTimezoneInfo",
      title = "Show Timezone Info",
      description = "Show timezone info next to time",
      default = true
   )]
   show_timezone_info:        bool,
   #[setting(
      key = "showMessageHeaderTime",
      title = "Show Message Header Time",
      description = "Show time in message headers",
      default = true
   )]
   show_message_header_time:  bool,
   #[setting(
      key = "recipientTimezoneInDms",
      title = "Recipient Timezone In Dms",
      description = "In DMs, show the recipient's timezone on your messages",
      default = false
   )]
   recipient_timezone_in_dms: bool,
   #[setting(
      key = "showProfileTime",
      title = "Show Profile Time",
      description = "Show time in profiles",
      default = true
   )]
   show_profile_time:         bool,
   #[setting(
      key = "useDatabase",
      title = "Use Database",
      description = "Enable database for getting user timezones",
      default = true
   )]
   use_database:              bool,
   #[setting(
      key = "preferDatabaseOverLocal",
      title = "Prefer Database Over Local",
      description = "Prefer database over local storage for timezones",
      default = true
   )]
   prefer_database:           bool,
   #[setting(
      key = "showLocalTimezone",
      title = "Show Local Timezone",
      description = "Show Local Timezone instead of just local",
      default = false
   )]
   show_local_timezone:       bool,
   #[setting(
      key = "databaseUrl",
      title = "Database Url",
      description = "Database URL for timezone storage",
      default = database::URL
   )]
   database_url:              String,
}

thread_local! {
   static LOCAL_ZONES: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
   static SYSTEM: Flag<Option<&'static str>> = const { Flag::new(None) };
   /// Who each DM is with.
   static DMS: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
   static DRAWN: RefCell<Drawn> = RefCell::new(Drawn::default());
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static CLICKS: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// Whether a profile showed a time since the last minute began, and whether
   /// the next minute is waited for.
   static SHOWN: Flag<bool> = const { Flag::new(false) };
   static TICKING: Flag<bool> = const { Flag::new(false) };
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn resolve(user: u64, options: &Options) -> Option<String> {
   let local = LOCAL_ZONES.with_borrow(|zones| zones.get(&user).cloned());
   if options.use_database && (options.prefer_database || local.is_none()) {
      return database::zone(user).or(local);
   }
   local
}

fn system_zone() -> &'static str {
   SYSTEM.get().unwrap_or("UTC")
}

/// What a time says, and its long form.
struct Words {
   text: String,
   long: String,
   /// It only says that the time is the user's own, slanted and dimmed.
   own:  bool,
}

/// How opaque a [`Words::own`] is, in percent.
const OWN_OPACITY: u8 = 70;

/// The time at `at` for `user`, none without a time zone.
fn words(user: u64, at: u64, options: &Options) -> Option<Words> {
   let zone = zones::find(&resolve(user, options)?)?;
   let (offset, name) = zone.at(at);
   let short = clock::short(at, offset, options.twenty_four_hour_format);
   let long = clock::long(at, offset, options.twenty_four_hour_format);
   let local = options.show_timezone_info
      && !options.show_local_timezone
      && zones::find(system_zone()).is_some_and(|system| system.same(zone));
   Some(if local {
      Words {
         text: "local".to_owned(),
         long: format!("{long} (Your local timezone)"),
         own:  true,
      }
   } else if options.show_timezone_info {
      Words {
         text: format!("{short} {name}"),
         long,
         own: false,
      }
   } else {
      Words {
         text: short,
         long,
         own: false,
      }
   })
}

/// The time beside a message of `author` in `channel`.
fn message_words(message: u64, author: u64, channel: u64) -> Option<Words> {
   let options = Options::load();
   if !options.show_message_header_time {
      return None;
   }
   let mut user = author;
   if current_user() == Some(author) {
      let recipient = DMS
         .with_borrow(|dms| dms.get(&channel).copied())
         .filter(|_| options.recipient_timezone_in_dms);
      match recipient {
         Some(recipient) => user = recipient,
         None if !options.show_own_timezone => return None,
         None => {},
      }
   }
   words(user, sent_at(message), &options)
}

fn refresh_profiles() {
   let _ = call(Surface::Profile.name(), ProfileOp::Refresh.name(), "{}");
}

fn redraw(message: Option<u64>) {
   DECORATOR.with_borrow(|decorator| {
      if let Some(decorator) = decorator {
         decorator.invalidate(message);
      }
   });
   if message.is_none() {
      refresh_profiles();
   }
}

/// The time over the banner of `user`'s profile.
fn profile_time(user: u64) -> Option<String> {
   let options = Options::load();
   if !options.show_profile_time || (current_user() == Some(user) && !options.show_own_timezone) {
      return None;
   }
   let words = words(user, now(), &options)?;
   SHOWN.set(true);
   if !TICKING.replace(true) {
      defer(Hook::Tick.into(), 0);
   }
   let look = if words.own {
      format!(r#","italic":true,"opacity":{OWN_OPACITY}"#)
   } else {
      String::new()
   };
   Some(format!(
      r#"[{{"id":"time","label":{},"place":"banner","corner":"bottom-right","tooltip":{}{look}}}]"#,
      words.text.to_json(),
      words.long.to_json()
   ))
}

/// Draws the times on profiles again each minute, while any shows.
async fn tick() {
   while SHOWN.replace(false) {
      let left = MINUTE_MS - now() % MINUTE_MS + 1000;
      sleep(left as u32).await;
      refresh_profiles();
      // The host asks for what still shows.
      sleep(1000).await;
   }
   TICKING.set(false);
   if SHOWN.get() && !TICKING.replace(true) {
      defer(Hook::Tick.into(), 0);
   }
}

fn load_local() {
   let zones = storage::get(LOCAL)
      .and_then(|json| Value::parse(&json))
      .map(|zones| zones.entries())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|(user, zone)| Some((user.parse().ok()?, zone.text()?)))
      .collect();
   LOCAL_ZONES.set(zones);
}

fn set_local(user: u64, zone: Option<String>) {
   let json = LOCAL_ZONES.with_borrow_mut(|zones| {
      match zone {
         Some(zone) => zones.insert(user, zone),
         None => zones.remove(&user),
      };
      zones
         .iter()
         .map(|(user, zone)| format!("\"{user}\":{}", zone.to_json()))
         .collect::<Vec<_>>()
         .join(",")
   });
   if let Err(err) = storage::set(LOCAL, &format!("{{{json}}}")) {
      write(
         Level::Error,
         &format!("saving the timezones: {}", err.name()),
      );
   }
   redraw(None);
}

fn learn_dm(channel: &Value) {
   if unsigned(channel, "type") != Some(DM) {
      return;
   }
   let recipient = channel
      .get("recipient_ids")
      .and_then(|ids| ids.items().first()?.unsigned())
      .or_else(|| unsigned(channel.get("recipients")?.items().first()?, "id"));
   if let (Some(id), Some(recipient)) = (unsigned(channel, "id"), recipient) {
      DMS.with_borrow_mut(|dms| dms.insert(id, recipient));
   }
}

async fn load_dms() {
   let query = format!(
      "SELECT CAST(v AS TEXT) FROM channels WHERE json_extract(CAST(v AS TEXT), '$.type') = {DM}"
   );
   match sql(query, Vec::new()).await {
      Ok(found) => {
         for row in &found.rows {
            if let Some(Cell::Text(text)) = row.first()
               && let Some(channel) = Value::parse(text)
            {
               learn_dm(&channel);
            }
         }
      },
      Err(err) => write(Level::Warn, &format!("reading the DMs: {err}")),
   }
}

fn define_page() {
   let mut page = Options::specs()
      .into_iter()
      .map(|spec| {
         Field {
            key:         spec.key,
            title:       spec.title,
            description: spec.description,
            kind:        FieldKind::Basic(spec.kind),
         }
      })
      .collect::<Vec<_>>();
   // A button after a `row` notice shows alone, looking like its description
   // says.
   for (key, title, look) in [
      (SET_DATABASE, "Set Timezone on Database", "primary medium"),
      (RESET_DATABASE, "Reset Database Timezone", "critical medium"),
      (REFRESH_DATABASE, "Refresh Database Timezones", "medium"),
   ] {
      page.push(Field {
         key:         format!("row:{key}"),
         title:       String::new(),
         description: None,
         kind:        FieldKind::Notice(false),
      });
      page.push(Field {
         key:         key.to_owned(),
         title:       title.to_owned(),
         description: Some(look.to_owned()),
         kind:        FieldKind::Basic(Kind::Button(None)),
      });
   }
   show_page(&page);
}

/// A toast that looks like `kind`, or a plain one where the client has no
/// others.
fn say(kind: ToastKind, text: &str) {
   let args = toast_args(text, kind);
   if call(Surface::Notices.name(), NoticesOp::Toast.name(), &args).is_err() {
      toast(text);
   }
}

/// Asks the user, once ever, to put their own time zone on the database. Where
/// nothing tells of a click on the question, it waits for a client that does.
fn ask() {
   if storage::get(ASKED).is_some() {
      return;
   }
   let (area, pressed) = (Surface::Notices.name(), NoticesKind::Pressed.name());
   let listener = match listen(Hook::Notice.into(), area, pressed, "null") {
      Ok(listener) => listener,
      Err(err) => {
         write(Level::Warn, &format!("no {area} {pressed}: {}", err.name()));
         return;
      },
   };
   let args = format!(
      r#"{{"title":{},"body":{}}}"#,
      json_text(ASK_TITLE),
      json_text(ASK_BODY)
   );
   if let Err(err) = call(area, NoticesOp::Notify.name(), &args) {
      write(
         Level::Warn,
         &format!("asking for a time zone: {}", err.name()),
      );
      return;
   }
   LISTENERS.with_borrow_mut(|held| held.push(listener));
   if let Err(err) = storage::set(ASKED, "true") {
      write(Level::Warn, &format!("saving the question: {}", err.name()));
   }
}

fn open_dialog(user: u64, database: bool) {
   dialog::open(Picked {
      user,
      database,
      zone: Some(
         resolve(user, &Options::load())
            .or_else(|| SYSTEM.get().map(str::to_owned))
            .unwrap_or_else(|| "UTC".to_owned()),
      ),
   });
}

async fn save() {
   let Some(picked) = dialog::close() else {
      return;
   };
   let Some(zone) = picked.zone else {
      return;
   };
   if !picked.database {
      set_local(picked.user, Some(zone));
   } else if database::set(picked.user, &zone).await {
      database::keep(picked.user, Some(zone));
      redraw(None);
   }
}

struct Timezones;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_write, http, surfaces],
   description: "Shows the local time of users in profiles and message headers",
   version: "1.0.1",
   author: "Syncxv, creations",
   min_sunbird: "2026.12.25.1200",
   tags: Hook,
)]
impl Plugin for Timezones {
   async fn init() -> Result<(), String> {
      define_page();
      load_local();
      SYSTEM.set(zones::of_clock(now(), |at| {
         Some(i64::from(local_offset(at)?) / 60)
      }));
      DECORATOR.set(Some(decorate(
         Hook::Message.into(),
         Decoration::MessageMark.name(),
         0,
      )?));
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      if !parts.has(DecorationPart::Tooltip) {
         match add_message_click(Hook::Click.into()) {
            Ok(clicks) => CLICKS.set(Some(clicks)),
            Err(err) => write(Level::Info, &format!("no clicks on times: {}", err.name())),
         }
      }
      ACTION.set(Some(
         add_menu_action(Hook::Menu.into(), MenuTarget::User, &MenuAction {
            row:         Choice {
               label:  "Set Local Timezone".to_owned(),
               icon:   None,
               danger: false,
            },
            priority:    0,
            conditional: false,
            children:    Vec::new(),
         })
         .map_err(|err| format!("no menu row on people: {}", err.name()))?,
      ));
      LISTENERS.set(
         listen(
            Hook::Profile.into(),
            Surface::Profile.name(),
            ProfileKind::Buttons.name(),
            "null",
         )
         .inspect_err(|err| write(Level::Warn, &format!("no profile buttons: {}", err.name())))
         .into_iter()
         .collect(),
      );
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      HOOKS.set(vec![
         subscribe(Hook::Channels.into(), Event::ChannelCreate.name(), all)?,
         subscribe(Hook::Deleted.into(), Event::MessageDelete.name(), all)?,
      ]);
      load_dms().await;
      // The times people set here show without waiting for the database.
      if Options::load().use_database {
         defer(Hook::Database.into(), 0);
      }
      Ok(())
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Tick => tick().await,
         Hook::Message => redraw(Some(id)),
         Hook::Database => {
            if database::load().await {
               redraw(None);
            }
            ask();
         },
         _ => {},
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Channels {
         learn_dm(&payload.json());
      } else if let (Some(channel), Some(message)) = (payload.channel(), payload.id())
         && let Some(next) = DRAWN.with_borrow_mut(|drawn| drawn.remove(channel, message))
      {
         redraw(Some(next));
      }
   }

   async fn account_switched(_user: u64) {
      dialog::close();
      DMS.take();
      load_dms().await;
      redraw(None);
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      redraw(None);
   }

   async fn setting_pressed(key: String) {
      if key == REFRESH_DATABASE {
         if database::load().await {
            say(ToastKind::Success, "Timezones refreshed successfully!");
         } else {
            say(ToastKind::Critical, "Timezones Failed to refresh!");
         }
         redraw(None);
         return;
      }
      let Some(me) = current_user() else {
         return;
      };
      if key == SET_DATABASE {
         open_dialog(me, true);
      } else if key == RESET_DATABASE {
         database::keep(me, None);
         redraw(None);
         database::delete(me).await;
      }
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      if tag != Hook::Message || !Options::load().show_message_header_time {
         return None;
      }
      let message = drawn_message(id)?;
      let (channel, author) = (message.channel()?, message.author()?.id()?);
      let kind = unsigned(&message.json(), "type").unwrap_or(0);
      if !WITH_HEADER.contains(&kind) {
         return None;
      }
      let (next, grouped) = DRAWN.with_borrow_mut(|drawn| {
         (
            drawn.add(channel, id, author, kind == REPLY),
            drawn.grouped(channel, id),
         )
      });
      if let Some(next) = next {
         defer(Hook::Message.into(), next);
      }
      if grouped {
         return None;
      }
      let words = message_words(id, author, channel)?;
      let detail = Detail {
         pieces: &[PieceDetail {
            tooltip: Some(&words.long),
            italic: words.own,
            opacity: words.own.then_some(OWN_OPACITY),
            ..PieceDetail::default()
         }],
         after_time: true,
         ..Detail::default()
      };
      // Older hosts draw it after the name.
      let _ = call(
         Surface::Decorations.name(),
         DecorationsOp::Detail.name(),
         &detail.json(),
      );
      Some(Rendered {
         pieces: vec![Piece {
            text:  format!("({})", words.text),
            color: None,
            icons: Vec::new(),
         }],
         tint:   None,
      })
   }

   fn message_clicked(_tag: Hook, message: &Message) -> bool {
      if clicked_on() != ClickSpot::Decoration {
         return false;
      }
      let words = || message_words(message.id()?, message.author()?.id()?, message.channel()?);
      let Some(words) = words() else {
         return false;
      };
      toast(&words.long);
      true
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::Profile {
         return None;
      }
      profile_time(unsigned(&Value::parse(&payload)?, "user")?)
   }

   /// The only notification with a click is the one that asks.
   async fn surface_event(tag: Hook, _area: String, _kind: String, _payload: String) {
      if tag == Hook::Notice
         && let Some(me) = current_user()
      {
         open_dialog(me, true);
      }
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      open_dialog(id, false);
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      match (tag, event) {
         (Hook::Zone, UiEvent::Input(zone)) => dialog::pick(zone),
         (Hook::Save, UiEvent::Press) => save().await,
         (Hook::Delete, UiEvent::Press) => {
            if let Some(picked) = dialog::close() {
               set_local(picked.user, None);
            }
         },
         (Hook::Dialog, UiEvent::Dismissed) => {
            dialog::close();
         },
         _ => {},
      }
   }
}
