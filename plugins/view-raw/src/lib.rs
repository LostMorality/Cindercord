use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   entities::Message,
   host::running_on,
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::{
      Icon,
      Platform,
   },
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      HoverAction,
      HoverButton,
      MenuAction,
      MenuSide,
      MenuTarget,
      MessageAction,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_hover_button,
      add_menu_action,
      add_message_action,
      copy,
      current_place,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   ProfileKind,
   Surface,
};

const LABEL: &str = "View Raw";
const ROW_ICON: &str = "AngleBrackets";
const HOVER_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path d="M12.9297 3.25007C12.7343 3.05261 12.4154 3.05226 12.2196 3.24928L11.5746 3.89824C11.3811 4.09297 11.3808 4.40733 11.5739 4.60245L16.5685 9.64824C16.7614 9.84309 16.7614 10.1569 16.5685 10.3517L11.5739 15.3975C11.3808 15.5927 11.3811 15.907 11.5746 16.1017L12.2196 16.7507C12.4154 16.9477 12.7343 16.9474 12.9297 16.7499L19.2604 10.3517C19.4532 10.1568 19.4532 9.84314 19.2604 9.64832L12.9297 3.25007Z"/><path d="M8.42616 4.60245C8.6193 4.40733 8.61898 4.09297 8.42545 3.89824L7.78047 3.24928C7.58466 3.05226 7.26578 3.05261 7.07041 3.25007L0.739669 9.64832C0.5469 9.84314 0.546901 10.1568 0.739669 10.3517L7.07041 16.7499C7.26578 16.9474 7.58465 16.9477 7.78047 16.7507L8.42545 16.1017C8.61898 15.907 8.6193 15.5927 8.42616 15.3975L3.43155 10.3517C3.23869 10.1569 3.23869 9.84309 3.43155 9.64824L8.42616 4.60245Z"/></svg>"#;
/// The host's name for whichever Copy ID row a menu has.
const COPY_ID: &str = "copy-id";
const GUILD_ROW: &str = "vc-view-guild-raw";
const PROFILE_ROW: &str = "vc-view-profile-raw";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Root,
   CopyRaw,
   CopyJson,
   CopyId,
   /// The rows on people, channels and servers.
   Menu,
   GuildRows,
   GuildPressed,
   ProfileRows,
   ProfilePressed,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "messageContextMenu",
      title = "Message Context Menu",
      description = "Show in message context menu",
      default = false
   )]
   message_menu: bool,
}

struct Page {
   _mounted: Mounted,
   raw:      Option<String>,
   json:     String,
   id:       String,
   /// What the page is about, as its texts name it: `Message`, `User`.
   what:     &'static str,
}

#[derive(Default)]
struct Held {
   hover:     Option<HoverAction>,
   message:   Option<Action>,
   rows:      Vec<Action>,
   listeners: Vec<Listener>,
}

thread_local! {
   static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
   static HELD: RefCell<Held> = RefCell::default();
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text_node(value: &str, style: TextStyle, tag: u32) -> Result<Node, String> {
   Node::create(
      tag,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
   .map_err(|err| err.name().to_owned())
}

fn button(label: &str, tag: Hook) -> Result<Node, String> {
   Node::create(
      u32::from(tag),
      &Component::Button(Button {
         label:    label.to_owned(),
         icon:     None,
         style:    ButtonStyle::Secondary,
         active:   false,
         disabled: false,
      }),
   )
   .map_err(|err| err.name().to_owned())
}

fn show(message: &sunbird::plugin::json::Value) -> Result<(), String> {
   let json = message.to_pretty_text();
   let raw = message
      .get("content")
      .and_then(|value| value.text())
      .unwrap_or_default()
      .to_owned();
   let author = message
      .get("author")
      .and_then(|author| author.get("global_name"))
      .and_then(|name| name.text())
      .filter(|name| !name.is_empty())
      .or_else(|| {
         message
            .get("author")
            .and_then(|author| author.get("username"))
            .and_then(|name| name.text())
            .filter(|name| !name.is_empty())
      });
   let title = match author {
      Some(author) => format!("View Raw · {author}"),
      None => "View Raw".to_owned(),
   };
   let raw_id = message
      .get("id")
      .and_then(|id| id.text())
      .unwrap_or_default()
      .to_owned();

   let root = Node::create(
      u32::from(Hook::Root),
      &Component::Column(stack(Space::Md, Align::Stretch)),
   )
   .map_err(|err| err.name())?;

   let actions = Node::create(
      100,
      &Component::Row(Stack {
         wrap: true,
         ..stack(Space::Sm, Align::Center)
      }),
   )
   .map_err(|err| err.name())?;
   if !raw.is_empty() {
      actions.insert(&button("Copy raw message", Hook::CopyRaw)?, None);
   }
   actions.insert(&button("Copy raw JSON", Hook::CopyJson)?, None);
   actions.insert(&button("Copy message ID", Hook::CopyId)?, None);

   root.insert(&text_node("Actions", TextStyle::Heading, 200)?, None);
   root.insert(&actions, None);

   if !raw.is_empty() {
      root.insert(&text_node("Raw message", TextStyle::Heading, 201)?, None);
      root.insert(&text_node(&raw, TextStyle::Code, 202)?, None);
   }
   root.insert(&text_node("Raw JSON", TextStyle::Heading, 203)?, None);
   let code = text_node(&json, TextStyle::Code, 204)?;
   code.set_code_highlight(true).map_err(|err| err.name())?;
   root.insert(&code, None);

   let mounted = open_page(&title, &root).map_err(|err| err.name())?;
   PAGE.set(Some(Page {
      _mounted: mounted,
      raw: if raw.is_empty() { None } else { Some(raw) },
      json,
      id: raw_id,
      what: "Message",
   }));
   Ok(())
}

/// Opens the JSON of something other than a message.
fn show_data(what: &'static str, data: &Value) -> Result<(), String> {
   let json = data.to_pretty_text();
   let root = Node::create(
      u32::from(Hook::Root),
      &Component::Column(stack(Space::Md, Align::Stretch)),
   )
   .map_err(|err| err.name())?;
   let actions = Node::create(
      100,
      &Component::Row(Stack {
         wrap: true,
         ..stack(Space::Sm, Align::Center)
      }),
   )
   .map_err(|err| err.name())?;
   actions.insert(&button(&format!("Copy {what} Data"), Hook::CopyJson)?, None);
   root.insert(&actions, None);
   let code = text_node(&json, TextStyle::Code, 204)?;
   code.set_code_highlight(true).map_err(|err| err.name())?;
   root.insert(&code, None);
   let mounted = open_page(&format!("Raw {what} Data"), &root).map_err(|err| err.name())?;
   PAGE.set(Some(Page {
      _mounted: mounted,
      raw: None,
      json,
      id: String::new(),
      what,
   }));
   Ok(())
}

/// The first row `query` finds in Discord's cache.
async fn cached(query: &str, args: Vec<String>) -> Option<Value> {
   let found = sql(query.to_owned(), args)
      .await
      .inspect_err(|err| write(Level::Warn, &format!("view-raw: reading the cache: {err}")))
      .ok()?;
   match found.rows.first()?.first()? {
      Cell::Text(text) => Value::parse(text),
      Cell::Blob(bytes) => Value::parse(std::str::from_utf8(bytes).ok()?),
      _ => None,
   }
}

fn tell(what: &'static str, data: Option<&Value>) {
   let Some(data) = data.filter(|data| data.kind() == Kind::Object) else {
      toast(&format!("{what} is not cached, nothing to show"));
      return;
   };
   if let Err(err) = show_data(what, data) {
      write(Level::Warn, &format!("view-raw: open page failed: {err}"));
   }
}

async fn show_user(user: u64) {
   let data = cached(
      "SELECT CAST(v AS TEXT) FROM users WHERE k = ? LIMIT 1",
      vec![format!("{user:020}")],
   )
   .await;
   if let Some(data) = &data {
      strip(data);
   }
   tell("User", data.as_ref());
}

/// Takes out what the original's Strip Sensitive Data does.
fn strip(user: &Value) {
   for key in ["email", "phone"] {
      user.remove(key);
   }
}

async fn show_channel(channel: u64) {
   // A channel's key is `<server>:<channel>`, with server 0 for a DM.
   let id = format!("{channel:020}");
   let data = cached(
      "SELECT CAST(v AS TEXT) FROM channels WHERE k IN (SELECT k || ':' || ? FROM guilds UNION \
       ALL SELECT '00000000000000000000:' || ?) LIMIT 1",
      vec![id.clone(), id],
   )
   .await;
   tell("Channel", data.as_ref());
}

async fn show_guild(guild: u64) {
   let data = cached(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      vec![format!("{guild:020}")],
   )
   .await;
   tell("Guild", data.as_ref());
}

async fn show_profile(user: u64, guild: Option<u64>) {
   let path = guild.map_or_else(
      || format!("/users/{user}/profile?with_mutual_guilds=false"),
      |guild| format!("/users/{user}/profile?with_mutual_guilds=false&guild_id={guild}"),
   );
   let failed = match get(path).await {
      Ok(response) if response.status == 200 => {
         tell("Profile", Value::parse(&response.body).as_ref());
         return;
      },
      Ok(response) => format!("HTTP {}", response.status),
      Err(err) => err.name().to_owned(),
   };
   toast(&format!("Couldn't load the profile: {failed}"));
}

fn row() -> Choice {
   Choice {
      label:  LABEL.to_owned(),
      icon:   Some(Icon::Mana(ROW_ICON.to_owned())),
      danger: false,
   }
}

/// Puts up or takes down the message menu's row. It stays where the hover bar
/// has no button.
fn sync_message_row(wanted: bool) -> Result<(), UiError> {
   HELD.with_borrow_mut(|held| {
      if !wanted && held.hover.is_some() {
         held.message = None;
      } else if held.message.is_none() {
         let action = add_message_action(Hook::Root.into(), &MessageAction {
            row:         row(),
            priority:    0,
            conditional: false,
            children:    vec![],
         })?;
         let _ = action.place(MenuSide::Before, COPY_ID);
         held.message = Some(action);
      }
      Ok(())
   })
}

/// Listens for a surface's rows and presses, `None` where the host lacks them.
fn listen_pair(area: Surface, options: &str, kinds: [(Hook, &str); 2]) -> Option<Vec<Listener>> {
   kinds
      .into_iter()
      .map(|(hook, kind)| {
         listen(hook.into(), area.name(), kind, options)
            .inspect_err(|err| {
               write(
                  Level::Info,
                  &format!("view-raw: no {} {kind}: {}", area.name(), err.name()),
               );
            })
            .ok()
      })
      .collect()
}

/// The rows on people, channels, servers and profiles.
fn add_rows() {
   // The server's row goes on its right-click menu alone, not under its name.
   let guild = listen_pair(Surface::Menus, r#"{"target":"guild"}"#, [
      (Hook::GuildRows, MenusKind::Rows.name()),
      (Hook::GuildPressed, MenusKind::Pressed.name()),
   ]);
   let profile = listen_pair(Surface::Profile, "null", [
      (Hook::ProfileRows, ProfileKind::OverflowRows.name()),
      (Hook::ProfilePressed, ProfileKind::Pressed.name()),
   ]);
   let mut targets = vec![MenuTarget::User, MenuTarget::Channel];
   if guild.is_none() {
      targets.push(MenuTarget::Guild);
   }
   let mut rows = Vec::new();
   for target in targets {
      match add_menu_action(Hook::Menu.into(), target, &MenuAction {
         row:         row(),
         priority:    0,
         conditional: false,
         children:    vec![],
      }) {
         Ok(action) => {
            let _ = action.place(MenuSide::Before, COPY_ID);
            rows.push(action);
         },
         Err(err) => {
            write(
               Level::Info,
               &format!("view-raw: no menu row: {}", err.name()),
            )
         },
      }
   }
   HELD.with_borrow_mut(|held| {
      held.rows = rows;
      held.listeners = guild.into_iter().chain(profile).flatten().collect();
   });
}

struct ViewRaw;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, discord_read, surfaces],
   tags: Hook,
   description: "Copy and view the raw content/data of any message, channel or guild",
   version: "1.2.4",
   min_sunbird: "2026.12.24.0100",
   author: "cmdr-chara",
)]
impl Plugin for ViewRaw {
   async fn init() -> Result<(), String> {
      match add_hover_button(Hook::Root.into(), &HoverButton {
         row:         Choice {
            icon: Some(Icon::Svg(HOVER_ICON.to_owned())),
            ..row()
         },
         priority:    0,
         conditional: false,
      }) {
         Ok(button) => HELD.with_borrow_mut(|held| held.hover = Some(button)),
         Err(err) => {
            write(
               Level::Info,
               &format!("view-raw: no hover bar button: {}", err.name()),
            )
         },
      }
      sync_message_row(Options::load().message_menu).map_err(|err| err.name())?;
      if !matches!(running_on(), Platform::Android | Platform::Ios) {
         add_rows();
      }
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = sync_message_row(options.message_menu) {
         write(
            Level::Warn,
            &format!("view-raw: no message menu row: {}", err.name()),
         );
      }
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, target: MenuTarget, id: u64) {
      match target {
         MenuTarget::User => show_user(id).await,
         MenuTarget::Channel => show_channel(id).await,
         MenuTarget::Guild => show_guild(id).await,
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, _payload: String) -> Option<String> {
      match tag {
         Hook::GuildRows => {
            Some(format!(
               r#"[{{"id":"{GUILD_ROW}","label":"{LABEL}","icon":"{ROW_ICON}","group":["{COPY_ID}","above-last"]}}]"#
            ))
         },
         Hook::ProfileRows => Some(format!(r#"[{{"id":"{PROFILE_ROW}","label":"{LABEL}"}}]"#)),
         _ => None,
      }
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      let id = pressed.get("id").and_then(|id| id.text());
      match tag {
         Hook::GuildPressed if id.as_deref() == Some(GUILD_ROW) => {
            if let Some(guild) = pressed
               .get("context")
               .and_then(|context| context.get("guild_id")?.unsigned())
            {
               show_guild(guild).await;
            }
         },
         Hook::ProfilePressed if id.as_deref() == Some(PROFILE_ROW) => {
            if let Some(user) = pressed.get("user").and_then(|user| user.unsigned()) {
               let guild = pressed
                  .get("guild")
                  .and_then(|guild| guild.unsigned())
                  .or_else(|| current_place().guild);
               show_profile(user, guild).await;
            }
         },
         _ => {},
      }
   }

   async fn ui_event(tag: Hook, event: Event, _place: sunbird::plugin::types::Place) {
      if matches!(event, Event::Dismissed) && tag == Hook::Root {
         PAGE.set(None);
         return;
      }
      if !matches!(event, Event::Press) {
         return;
      }
      PAGE.with_borrow(|page| {
         let Some(page) = page.as_ref() else {
            return;
         };
         match tag {
            Hook::CopyRaw => {
               if let Some(raw) = &page.raw {
                  copy(raw);
                  toast("Copied raw message");
               }
            },
            Hook::CopyJson => {
               copy(&page.json);
               if page.what == "Message" {
                  toast("Copied raw JSON");
               } else {
                  toast(&format!("{} data copied to clipboard!", page.what));
               }
            },
            Hook::CopyId => {
               copy(&page.id);
               toast("Copied message ID");
            },
            _ => {},
         }
      });
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      let found = message.json();
      if found.kind() != sunbird::plugin::json::Kind::Object {
         toast("Message is not cached, nothing to show");
         return;
      }
      if let Err(err) = show(&found) {
         write(Level::Warn, &format!("view-raw: open page failed: {err}"));
      }
   }
}
